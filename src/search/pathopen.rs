//! Recognises typed file and folder paths (drive letters, UNC shares, `%VAR%`
//! and `~`) and builds local directory completion entries on a worker thread.

use std::path::Path;

use super::{Target, fold};

/// Maximum completion suggestions shown under a typed path.
pub const MAX_SUGGESTIONS: usize = 8;

/// A parsed path query.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathQuery {
    pub path: String,
    pub is_network: bool,
}

/// One completion entry from a local directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathEntry {
    pub path: String,
    pub name: String,
    pub is_dir: bool,
}

/// Background lookup result for a local path query.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PathListing {
    /// Whether the typed path itself exists, and whether it is a directory.
    pub direct: Option<bool>,
    pub entries: Vec<PathEntry>,
}

/// Parses `q` as a local or network path, trimming surrounding quotes and
/// expanding `%VAR%` and `~`.
pub fn parse(q: &str) -> Option<PathQuery> {
    let s = strip_quotes(q.trim()).trim();
    if s.is_empty() {
        return None;
    }

    let expanded = if s.starts_with('%') { expand_env_vars(s)? } else { s.to_string() };

    let mut normalized = expanded.replace('/', "\\");
    if normalized.is_empty() {
        return None;
    }

    if normalized == "~" || normalized.starts_with("~\\") {
        let profile = user_profile_dir()?;
        let base = profile.trim_end_matches('\\');
        normalized = format!("{base}{}", &normalized[1..]);
    }

    // Extended-length local path: \\?\C:\...
    if let Some(local) = normalized.strip_prefix("\\\\?\\") {
        let b = local.as_bytes();
        if b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\' {
            return Some(PathQuery { path: local.to_string(), is_network: false });
        }
        return None;
    }

    // UNC network share: \\server\share... (reject device namespace \\.\ and bare \\server)
    if let Some(rest) = normalized.strip_prefix("\\\\") {
        if rest.is_empty() || rest.starts_with(['\\', '.']) {
            return None;
        }
        let Some((server, share_rest)) = rest.split_once('\\') else {
            return None;
        };
        let share = share_rest.split('\\').next().unwrap_or("");
        if server.is_empty() || share.is_empty() {
            return None;
        }
        return Some(PathQuery { path: normalized, is_network: true });
    }

    // Local drive path: C:, C:\, c:/...
    let bytes = normalized.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        if bytes.len() == 2 {
            normalized.push('\\');
            return Some(PathQuery { path: normalized, is_network: false });
        }
        if bytes[2] == b'\\' {
            return Some(PathQuery { path: normalized, is_network: false });
        }
    }

    None
}

/// Splits a local path into `(directory_with_trailing_slash, name_prefix)`.
pub fn dir_of(pq: &PathQuery) -> Option<(&str, &str)> {
    if pq.is_network {
        return None;
    }
    if pq.path.ends_with('\\') {
        Some((pq.path.as_str(), ""))
    } else {
        let idx = pq.path.rfind('\\')?;
        Some((&pq.path[..=idx], &pq.path[idx + 1..]))
    }
}

/// Reads metadata and completion entries for a local path (run on a worker
/// thread). Network paths skip disk access altogether.
pub fn list(pq: &PathQuery, limit: usize) -> PathListing {
    if pq.is_network {
        return PathListing::default();
    }
    let direct = std::fs::metadata(&pq.path).ok().map(|m| m.is_dir());
    let mut entries = suggestions(pq, limit.saturating_add(1));
    if direct.is_some() {
        entries.retain(|e| !e.path.eq_ignore_ascii_case(&pq.path));
    }
    entries.truncate(limit);
    PathListing { direct, entries }
}

/// Completion entries from the local directory named by `pq`, excluding hidden
/// and system items.
pub fn suggestions(pq: &PathQuery, limit: usize) -> Vec<PathEntry> {
    if pq.is_network || limit == 0 {
        return Vec::new();
    }
    let Some((dir_str, prefix)) = dir_of(pq) else { return Vec::new() };
    let Ok(read_dir) = std::fs::read_dir(Path::new(dir_str)) else { return Vec::new() };

    let mut raw = Vec::new();
    for item in read_dir.flatten() {
        let Ok(meta) = item.metadata() else { continue };
        if is_hidden_or_system(&meta) {
            continue;
        }
        let name = item.file_name().to_string_lossy().into_owned();
        raw.push((name, meta.is_dir()));
    }

    filter_sort(&raw, prefix, limit)
        .into_iter()
        .map(|(name, is_dir)| PathEntry { path: format!("{dir_str}{name}"), name, is_dir })
        .collect()
}

/// Filters `entries` by `prefix` (case-insensitive with Turkish folding) and
/// sorts folders before files alphabetically, capped at `limit`.
pub fn filter_sort(entries: &[(String, bool)], prefix: &str, limit: usize) -> Vec<(String, bool)> {
    if limit == 0 {
        return Vec::new();
    }
    let folded_prefix = fold(prefix);
    let mut matched: Vec<(String, bool, String)> = entries
        .iter()
        .filter_map(|(name, is_dir)| {
            let folded = fold(name);
            folded.starts_with(&folded_prefix).then(|| (name.clone(), *is_dir, folded))
        })
        .collect();

    matched.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.2.cmp(&b.2)).then_with(|| a.0.cmp(&b.0)));
    matched.truncate(limit);
    matched.into_iter().map(|(name, is_dir, _)| (name, is_dir)).collect()
}

/// Narrows a cached listing from the same directory to `pq` while a fresh
/// background read is in flight. Drops `direct` unless `exact_query` is true,
/// and keeps only entries whose name starts with `pq`'s prefix.
pub fn narrow(listing: &PathListing, pq: &PathQuery, exact_query: bool) -> PathListing {
    let Some((_, prefix)) = dir_of(pq) else { return PathListing::default() };
    let folded_prefix = fold(prefix);
    let entries = listing
        .entries
        .iter()
        .filter(|e| fold(&e.name).starts_with(&folded_prefix))
        .cloned()
        .collect();
    PathListing { direct: exact_query.then_some(listing.direct).flatten(), entries }
}

/// What pressing Tab puts in the search field for `selected`, or `None` when
/// the current query/selection is not a completable local path entry.
pub fn tab_complete(query: &str, selected: &Target, listing: &PathListing) -> Option<String> {
    let pq = parse(query).filter(|p| !p.is_network)?;
    let Target::File(path) = selected else { return None };
    if let Some(entry) = listing.entries.iter().find(|e| e.path.eq_ignore_ascii_case(path)) {
        return Some(if entry.is_dir {
            format!("{}\\", entry.path.trim_end_matches('\\'))
        } else {
            entry.path.clone()
        });
    }
    // Pressing Tab on an existing folder without a trailing backslash steps inside it;
    // with a trailing backslash, complete the first child suggestion if any.
    if listing.direct == Some(true) && path.eq_ignore_ascii_case(&pq.path) {
        if !pq.path.ends_with('\\') {
            return Some(format!("{}\\", pq.path));
        }
        if let Some(first) = listing.entries.first() {
            return Some(if first.is_dir {
                format!("{}\\", first.path.trim_end_matches('\\'))
            } else {
                first.path.clone()
            });
        }
    }
    None
}

fn strip_quotes(s: &str) -> &str {
    if s.len() >= 2 && ((s.starts_with('"') && s.ends_with('"')) || (s.starts_with('\'') && s.ends_with('\''))) {
        &s[1..s.len() - 1]
    } else {
        s
    }
}

fn expand_env_vars(s: &str) -> Option<String> {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after_start = &rest[start + 1..];
        let end = after_start.find('%')?;
        let var_name = &after_start[..end];
        if var_name.is_empty() {
            return None;
        }
        let val = std::env::var(var_name).ok()?;
        out.push_str(&val);
        rest = &after_start[end + 1..];
    }
    out.push_str(rest);
    Some(out)
}

fn user_profile_dir() -> Option<String> {
    std::env::var("USERPROFILE")
        .ok()
        .filter(|v| !v.is_empty())
        .or_else(|| std::env::var("HOME").ok().filter(|v| !v.is_empty()))
}

#[cfg(windows)]
fn is_hidden_or_system(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
    const FILE_ATTRIBUTE_SYSTEM: u32 = 0x4;
    (meta.file_attributes() & (FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM)) != 0
}

#[cfg(not(windows))]
fn is_hidden_or_system(_meta: &std::fs::Metadata) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_and_quoted_paths_are_parsed_and_normalised() {
        assert_eq!(parse(r"C:\Users\Public\Desktop"), Some(PathQuery { path: r"C:\Users\Public\Desktop".into(), is_network: false }));
        assert_eq!(parse("c:/users"), Some(PathQuery { path: r"c:\users".into(), is_network: false }));
        assert_eq!(parse("C:"), Some(PathQuery { path: r"C:\".into(), is_network: false }));
        assert_eq!(parse(r#"  "C:\Users\Public\Desktop"  "#), Some(PathQuery { path: r"C:\Users\Public\Desktop".into(), is_network: false }));
        assert_eq!(parse(r"  'C:\Users\Public'  "), Some(PathQuery { path: r"C:\Users\Public".into(), is_network: false }));
    }

    #[test]
    fn network_env_and_tilde_paths_are_expanded() {
        assert_eq!(parse(r"\\server\share"), Some(PathQuery { path: r"\\server\share".into(), is_network: true }));

        let profile = std::env::var("USERPROFILE").expect("USERPROFILE should be set");
        let base = profile.trim_end_matches('\\');
        assert_eq!(parse(r"%USERPROFILE%\Desktop"), Some(PathQuery { path: format!(r"{base}\Desktop"), is_network: false }));
        assert_eq!(parse(r"~\Documents"), Some(PathQuery { path: format!(r"{base}\Documents"), is_network: false }));
    }

    #[test]
    fn non_paths_and_unknown_env_vars_are_not_paths() {
        for input in ["github.com", "notes", "1.5", "", r"\\", r"\\\a", r"\\server", r"\\server\", r"\\.\PhysicalDrive0", r"%MISSING_TURANIUM_ENV_XYZ%\test"] {
            assert_eq!(parse(input), None, "{input:?}");
        }
        assert_eq!(parse(r"\\?\C:\Users\Public"), Some(PathQuery { path: r"C:\Users\Public".into(), is_network: false }));
    }

    #[test]
    fn suggestions_put_folders_first_fold_turkish_and_respect_limit() {
        let items = vec![
            ("notlar.txt".to_string(), false),
            ("Şablonlar".to_string(), true),
            ("Belgeler".to_string(), true),
            ("sablon.md".to_string(), false),
            ("Diğer".to_string(), true),
        ];

        assert_eq!(
            filter_sort(&items, "", 10),
            vec![
                ("Belgeler".to_string(), true),
                ("Diğer".to_string(), true),
                ("Şablonlar".to_string(), true),
                ("notlar.txt".to_string(), false),
                ("sablon.md".to_string(), false),
            ]
        );
        assert_eq!(
            filter_sort(&items, "sa", 10),
            vec![("Şablonlar".to_string(), true), ("sablon.md".to_string(), false)]
        );
        assert_eq!(
            filter_sort(&items, "", 2),
            vec![("Belgeler".to_string(), true), ("Diğer".to_string(), true)]
        );
    }

    #[test]
    fn tab_completes_folder_suggestions_with_a_backslash_and_files_without() {
        let listing = PathListing {
            direct: None,
            entries: vec![
                PathEntry { path: r"C:\Users\Public".into(), name: "Public".into(), is_dir: true },
                PathEntry { path: r"C:\Users\plan.txt".into(), name: "plan.txt".into(), is_dir: false },
            ],
        };
        assert_eq!(tab_complete(r"C:\Users\P", &Target::File(r"C:\Users\Public".into()), &listing).as_deref(), Some(r"C:\Users\Public\"));
        assert_eq!(tab_complete(r"C:\Users\p", &Target::File(r"C:\Users\plan.txt".into()), &listing).as_deref(), Some(r"C:\Users\plan.txt"));
        assert_eq!(tab_complete(r"C:\Users\P", &Target::App("id".into()), &listing), None);
        assert_eq!(tab_complete("notes", &Target::File(r"C:\Users\Public".into()), &listing), None);
        assert_eq!(tab_complete(r"\\server\share", &Target::File(r"\\server\share".into()), &listing), None);

        let direct_dir = PathListing { direct: Some(true), entries: Vec::new() };
        assert_eq!(tab_complete(r"C:\Users\Public", &Target::File(r"C:\Users\Public".into()), &direct_dir).as_deref(), Some(r"C:\Users\Public\"));
        assert_eq!(tab_complete(r"C:\Users\Public\", &Target::File(r"C:\Users\Public\".into()), &direct_dir), None);
    }

    fn scratch_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("turanium-pathopen-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn listing_skips_hidden_files_puts_folders_first_and_keeps_to_the_limit() {
        let dir = scratch_dir("list");
        for d in ["beta", "alpha"] {
            std::fs::create_dir(dir.join(d)).unwrap();
        }
        for f in ["a.txt", "b.txt", "secret.txt"] {
            std::fs::write(dir.join(f), "x").unwrap();
        }
        let hidden = dir.join("secret.txt");
        assert!(std::process::Command::new("attrib").arg("+h").arg(&hidden).status().unwrap().success());

        let base = format!("{}\\", dir.display());
        let pq = parse(&base).unwrap();
        let listing = list(&pq, 8);
        let names: Vec<&str> = listing.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["alpha", "beta", "a.txt", "b.txt"]);
        assert_eq!(listing.direct, Some(true));

        assert_eq!(list(&pq, 3).entries.len(), 3);

        // A prefix narrows the list and the typed directory is not listed in itself.
        let pq_a = parse(&format!("{base}a")).unwrap();
        let listing_a = list(&pq_a, 8);
        assert_eq!(listing_a.entries.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["alpha", "a.txt"]);
        assert_eq!(listing_a.direct, None);

        // A file that exists is reported as such; a folder path without a slash is not listed in itself.
        let file_pq = parse(&format!("{base}a.txt")).unwrap();
        assert_eq!(list(&file_pq, 8).direct, Some(false));
        let dir_pq = parse(&format!("{base}alpha")).unwrap();
        let listing_dir = list(&dir_pq, 8);
        assert_eq!(listing_dir.direct, Some(true));
        assert!(listing_dir.entries.iter().all(|e| !e.path.eq_ignore_ascii_case(&dir_pq.path)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_network_path_is_never_listed_and_a_missing_folder_gives_nothing() {
        let net = parse(r"\\server\share\x").unwrap();
        assert_eq!(list(&net, 8), PathListing::default());
        assert_eq!(dir_of(&net), None);
        let missing = parse(r"Z:\turanium-no-such-folder-xyz\a").unwrap();
        assert_eq!(list(&missing, 8), PathListing::default());
    }

    #[test]
    fn dir_of_splits_the_typed_path_at_the_last_backslash() {
        let pq = parse(r"C:\Users\Pu").unwrap();
        assert_eq!(dir_of(&pq), Some((r"C:\Users\", "Pu")));
        let pq = parse(r"C:\Users\").unwrap();
        assert_eq!(dir_of(&pq), Some((r"C:\Users\", "")));
        let pq = parse("C:").unwrap();
        assert_eq!(dir_of(&pq), Some((r"C:\", "")));
    }

    #[test]
    fn odd_path_input_never_panics() {
        for input in ["~", "~x", "~\\", "%", "%%", "%A", "\"", "\"\"", "''", "C", "C:x", "ü:\\", "😀:\\", "\\\\\\\\", "1:\\", "%USERPROFILE%", "~/dir"] {
            let _ = parse(input);
        }
        assert!(parse("~/dir").is_some());
        assert_eq!(parse("C:x"), None);
    }

    #[test]
    fn narrowing_a_cached_listing_refilters_entries_and_drops_stale_direct() {
        let listing = PathListing {
            direct: Some(true),
            entries: vec![
                PathEntry { path: r"C:\Users\Photos".into(), name: "Photos".into(), is_dir: true },
                PathEntry { path: r"C:\Users\Public".into(), name: "Public".into(), is_dir: true },
                PathEntry { path: r"C:\Users\plan.txt".into(), name: "plan.txt".into(), is_dir: false },
            ],
        };
        let next = parse(r"C:\Users\Pu").unwrap();
        let narrowed = narrow(&listing, &next, false);
        assert_eq!(narrowed.direct, None);
        assert_eq!(narrowed.entries.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["Public"]);

        // An exact match keeps `direct` intact.
        let same = parse(r"C:\Users\Pu").unwrap();
        let kept = narrow(&listing, &same, true);
        assert_eq!(kept.direct, Some(true));
    }
}
