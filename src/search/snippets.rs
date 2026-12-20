//! Text snippets in Search: `;` queries list matching snippets (with built-in
//! dynamic date/time keys) and `;key = text` saves one into `data\snippets.json`.
//! No background watcher: the file is reloaded only when its metadata changes.

use std::io;
use std::path::Path;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use windows::Win32::System::SystemInformation::GetLocalTime;

use super::{Found, Target, fold};
use crate::i18n::trf;
use crate::kept;

/// Maximum snippet rows shown in Search.
pub const MAX_RESULTS: usize = 8;
/// Maximum characters in a snippet key name (excluding the leading `;`).
pub const MAX_KEY_CHARS: usize = 32;
/// Maximum characters in a snippet's expanded text.
pub const MAX_TEXT_CHARS: usize = 4000;
/// Maximum characters in a one-line preview.
pub const PREVIEW_MAX_CHARS: usize = 70;

/// Local date and time for dynamic built-in snippets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalDateTime {
    pub year: u16,
    pub month: u16,
    pub day: u16,
    pub hour: u16,
    pub minute: u16,
}

/// Reads the current Windows local date and time.
pub fn local_now() -> LocalDateTime {
    let t = unsafe { GetLocalTime() };
    LocalDateTime {
        year: t.wYear,
        month: t.wMonth,
        day: t.wDay,
        hour: t.wHour,
        minute: t.wMinute,
    }
}

/// One saved snippet in `data\snippets.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snippet {
    /// Key including its leading `;`, e.g. `";imza"`.
    pub key: String,
    pub text: String,
}

/// Action attached to a snippet Search row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SnippetAction {
    /// Copy the text to the clipboard and paste into the previous window.
    Paste { key: String, text: String },
    /// Save or replace a snippet in `data\snippets.json`.
    Save { key: String, text: String },
}

/// Parsed intent of a `;`-prefixed Search query.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SnippetQuery {
    Search(String),
    Save { key: String, text: String },
    /// Query contains `=` after `;` but the key or text is not valid yet.
    InvalidSave,
}

/// Metadata fingerprint so the file is re-read only when changed on disk.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct FileStamp {
    modified: Option<SystemTime>,
    len: u64,
}

fn file_stamp(path: &Path) -> Option<FileStamp> {
    let meta = std::fs::metadata(path).ok()?;
    Some(FileStamp { modified: meta.modified().ok(), len: meta.len() })
}

/// In-memory cache of `data\snippets.json` that reloads only when mtime/size changes.
#[derive(Default)]
pub struct SnippetCache {
    pub list: Vec<Snippet>,
    stamp: Option<FileStamp>,
    loaded: bool,
}

impl SnippetCache {
    /// Reloads from `path` only if never loaded or the file's stamp changed.
    pub fn reload_if_changed(&mut self, path: &Path) {
        let now = file_stamp(path);
        if self.loaded && self.stamp == now {
            return;
        }
        self.list = if now.is_some() { load(path) } else { Vec::new() };
        self.stamp = now;
        self.loaded = true;
    }

    /// Updates the cache directly after a background save completes.
    pub fn set(&mut self, list: Vec<Snippet>, path: Option<&Path>) {
        self.list = list;
        self.stamp = path.and_then(file_stamp);
        self.loaded = true;
    }
}

/// Validates and normalises a snippet key (with or without leading `;`).
pub fn normalize_key(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let body = trimmed.strip_prefix(';').unwrap_or(trimmed);
    if body.is_empty() || body.chars().count() > MAX_KEY_CHARS {
        return None;
    }
    if body.chars().any(|c| c.is_whitespace() || c.is_control() || c == ';' || c == '=') {
        return None;
    }
    Some(format!(";{body}"))
}

/// Replaces `\n`, `\t`, and `\\` escape sequences; leaves other escapes as typed.
pub fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('\\') => out.push('\\'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Parses a `;`-prefixed Search query into either a search or a save request.
/// Returns `None` when `q` does not start with `;`.
pub fn parse_query(q: &str) -> Option<SnippetQuery> {
    let trimmed = q.trim();
    if !trimmed.starts_with(';') {
        return None;
    }
    if let Some((left, right)) = trimmed.split_once('=') {
        let key_part = left.trim();
        let Some(body) = key_part.strip_prefix(';') else {
            return Some(SnippetQuery::InvalidSave);
        };
        if body.is_empty()
            || body.chars().count() > MAX_KEY_CHARS
            || body.chars().any(|c| c.is_whitespace() || c.is_control() || c == ';' || c == '=')
        {
            return Some(SnippetQuery::InvalidSave);
        }
        let val_raw = right.trim();
        if val_raw.is_empty() {
            return Some(SnippetQuery::InvalidSave);
        }
        let text = unescape(val_raw);
        if text.is_empty() || text.chars().count() > MAX_TEXT_CHARS {
            return Some(SnippetQuery::InvalidSave);
        }
        return Some(SnippetQuery::Save { key: format!(";{body}"), text });
    }
    Some(SnippetQuery::Search(trimmed.to_string()))
}

/// Returns the live expanded value for a built-in dynamic snippet key at `dt`,
/// unless a user snippet overrides that key.
pub fn live_value(key: &str, user: &[Snippet], dt: LocalDateTime) -> Option<String> {
    let fk = fold(key);
    if user.iter().any(|s| normalize_key(&s.key).is_some_and(|k| fold(&k) == fk)) {
        return None;
    }
    dynamic_snippets(dt).into_iter().find(|(k, _)| fold(k) == fk).map(|(_, v)| v)
}

/// Built-in dynamic date and time snippets in Turkish and English.
pub fn dynamic_snippets(dt: LocalDateTime) -> [(&'static str, String); 6] {
    let tr_date = format!("{:02}.{:02}.{:04}", dt.day, dt.month, dt.year);
    let en_date = format!("{:04}-{:02}-{:02}", dt.year, dt.month, dt.day);
    let time = format!("{:02}:{:02}", dt.hour, dt.minute);
    [
        (";tarih", tr_date.clone()),
        (";saat", time.clone()),
        (";tarihsaat", format!("{tr_date} {time}")),
        (";date", en_date.clone()),
        (";time", time.clone()),
        (";now", format!("{en_date} {time}")),
    ]
}

/// Combines user snippets (keeping insertion order) with built-in dynamic keys.
/// A user snippet with the same folded key overrides the built-in one.
pub fn resolve_all(user: &[Snippet], dt: LocalDateTime) -> Vec<Snippet> {
    let mut out: Vec<Snippet> = Vec::with_capacity(user.len() + 6);
    for s in user {
        let Some(key) = normalize_key(&s.key) else { continue };
        if s.text.is_empty() || s.text.chars().count() > MAX_TEXT_CHARS {
            continue;
        }
        let fk = fold(&key);
        if let Some(existing) = out.iter_mut().find(|e| fold(&e.key) == fk) {
            existing.key = key;
            existing.text = s.text.clone();
        } else {
            out.push(Snippet { key, text: s.text.clone() });
        }
    }
    for (k, v) in dynamic_snippets(dt) {
        let fk = fold(k);
        if !out.iter().any(|s| fold(&s.key) == fk) {
            out.push(Snippet { key: k.to_string(), text: v });
        }
    }
    out
}

/// Turns snippet text into a single-line preview capped at `max_chars`.
pub fn preview(text: &str, max_chars: usize) -> String {
    let clean: String = text
        .trim()
        .replace("\r\n", "\n")
        .replace('\n', " ⏎ ")
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let one_line = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    if one_line.chars().count() > max_chars {
        if max_chars == 0 {
            String::new()
        } else {
            format!("{}…", one_line.chars().take(max_chars - 1).collect::<String>())
        }
    } else {
        one_line
    }
}

/// Matches a `;`-prefixed query against `entries` using Turkish character folding:
/// exact match first, then prefix, then substring; keeps insertion order within a tier.
pub fn search_entries(entries: &[Snippet], query: &str, limit: usize) -> Vec<Snippet> {
    let fq = fold(query);
    if !fq.starts_with(';') || limit == 0 {
        return Vec::new();
    }
    let body = &fq[1..];
    let mut scored: Vec<(u8, usize)> = entries
        .iter()
        .enumerate()
        .filter_map(|(i, e)| {
            let fk = fold(&e.key);
            let tier = if body.is_empty() {
                2
            } else if fk == fq {
                3
            } else if fk.starts_with(&fq) {
                2
            } else if fk.len() > 1 && fk[1..].contains(body) {
                1
            } else {
                0
            };
            (tier > 0).then_some((tier, i))
        })
        .collect();

    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored.truncate(limit);
    scored.into_iter().map(|(_, i)| entries[i].clone()).collect()
}

/// Builds Search rows when `q` starts with `;`; returns `None` for other queries.
pub fn rows(q: &str, user: &[Snippet], dt: LocalDateTime) -> Option<Vec<Found>> {
    match parse_query(q)? {
        SnippetQuery::InvalidSave => Some(Vec::new()),
        SnippetQuery::Save { key, text } => Some(vec![Found {
            name: trf("Save snippet: {}", &[&key]),
            detail: preview(&text, PREVIEW_MAX_CHARS),
            target: Target::Snippet(SnippetAction::Save { key, text }),
        }]),
        SnippetQuery::Search(ref query) => {
            let all = resolve_all(user, dt);
            let out = search_entries(&all, query, MAX_RESULTS)
                .into_iter()
                .map(|s| Found {
                    name: s.key.clone(),
                    detail: preview(&s.text, PREVIEW_MAX_CHARS),
                    target: Target::Snippet(SnippetAction::Paste { key: s.key, text: s.text }),
                })
                .collect();
            Some(out)
        }
    }
}

/// Inserts or replaces a snippet in `list` by folded key, preserving insertion order.
pub fn upsert_in(list: &mut Vec<Snippet>, key: &str, text: &str) -> bool {
    let Some(key) = normalize_key(key) else {
        return false;
    };
    if text.is_empty() || text.chars().count() > MAX_TEXT_CHARS {
        return false;
    }
    let fk = fold(&key);
    if let Some(existing) = list.iter_mut().find(|s| fold(&s.key) == fk) {
        existing.key = key;
        existing.text = text.to_string();
    } else {
        list.push(Snippet { key, text: text.to_string() });
    }
    true
}

/// Loads snippets from `file`, cleaning any malformed entries.
pub fn load(file: &Path) -> Vec<Snippet> {
    let raw: Vec<Snippet> = kept::load(file);
    let mut out = Vec::with_capacity(raw.len());
    for s in raw {
        upsert_in(&mut out, &s.key, &s.text);
    }
    out
}

/// Writes `list` to `file` atomically via `kept::save`.
pub fn save(file: &Path, list: &[Snippet]) -> io::Result<()> {
    kept::save(file, list)
}

/// Inserts or replaces a snippet in `file` and returns the updated list.
pub fn upsert(file: &Path, key: &str, text: &str) -> io::Result<Option<Vec<Snippet>>> {
    let mut list = load(file);
    if !upsert_in(&mut list, key, text) {
        return Ok(None);
    }
    save(file, &list)?;
    Ok(Some(list))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dt() -> LocalDateTime {
        LocalDateTime { year: 2026, month: 12, day: 7, hour: 5, minute: 9 }
    }

    fn snip(key: &str, text: &str) -> Snippet {
        Snippet { key: key.into(), text: text.into() }
    }

    #[test]
    fn bare_semicolon_lists_user_snippets_first_then_builtins_up_to_eight() {
        let user = vec![snip(";imza", "Saygılarımla,\nAli"), snip(";mail", "ali@example.com")];
        let found = rows(";", &user, dt()).expect("snippet query");
        assert_eq!(found.len(), MAX_RESULTS);
        assert_eq!(found[0].name, ";imza");
        assert_eq!(found[0].detail, "Saygılarımla, ⏎ Ali");
        assert_eq!(found[1].name, ";mail");
        assert_eq!(found[2].name, ";tarih");
        assert_eq!(found[2].detail, "07.12.2026");
        assert_eq!(found[7].name, ";now");
    }

    #[test]
    fn prefix_and_substring_queries_match_with_turkish_folding() {
        let user = vec![
            snip(";imza", "Saygılarımla"),
            snip(";şirket", "Örnek A.Ş."),
            snip(";Işık", "Parlak"),
            snip(";benimimzam", "Uzun imza"),
        ];
        let r = rows(";ims", &user, dt()).unwrap();
        assert!(r.is_empty());

        let r = rows(";imz", &user, dt()).unwrap();
        let names: Vec<&str> = r.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, [";imza", ";benimimzam"]);

        // Turkish dotted/dotless I and diacritics match ASCII queries.
        let r = rows(";SIRKET", &user, dt()).unwrap();
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].name, ";şirket");

        let r = rows(";isik", &user, dt()).unwrap();
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].name, ";Işık");

        let r = rows(";İMZA", &user, dt()).unwrap();
        assert_eq!(r[0].name, ";imza");
    }

    #[test]
    fn save_syntax_unescapes_newlines_and_tabs() {
        assert_eq!(
            parse_query(";imza = a\\nb\\tc\\\\d"),
            Some(SnippetQuery::Save { key: ";imza".into(), text: "a\nb\tc\\d".into() })
        );
        let r = rows(";imza = a\\nb", &[], dt()).unwrap();
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].name, "Save snippet: ;imza");
        assert_eq!(r[0].detail, "a ⏎ b");
        assert_eq!(
            r[0].target,
            Target::Snippet(SnippetAction::Save { key: ";imza".into(), text: "a\nb".into() })
        );
    }

    #[test]
    fn invalid_snippet_keys_and_oversized_values_are_rejected() {
        let key_32 = "a".repeat(MAX_KEY_CHARS);
        let key_33 = "a".repeat(MAX_KEY_CHARS + 1);
        assert!(matches!(parse_query(&format!(";{key_32} = ok")), Some(SnippetQuery::Save { .. })));
        assert_eq!(parse_query(&format!(";{key_33} = bad")), Some(SnippetQuery::InvalidSave));

        let text_4000 = "x".repeat(MAX_TEXT_CHARS);
        let text_4001 = "x".repeat(MAX_TEXT_CHARS + 1);
        assert!(matches!(parse_query(&format!(";k = {text_4000}")), Some(SnippetQuery::Save { .. })));
        assert_eq!(parse_query(&format!(";k = {text_4001}")), Some(SnippetQuery::InvalidSave));

        for bad in ["; = text", ";two words = text", ";empty =   ", ";;extra = text"] {
            assert_eq!(parse_query(bad), Some(SnippetQuery::InvalidSave), "{bad:?}");
            assert!(rows(bad, &[], dt()).unwrap().is_empty());
        }
        assert_eq!(parse_query("not a snippet"), None);
    }

    #[test]
    fn a_user_snippet_overrides_a_builtin_dynamic_key() {
        let user = vec![snip(";TARİH", "özel tarih"), snip(";now", "right now")];
        let r_tr = rows(";tarih", &user, dt()).unwrap();
        assert_eq!(
            r_tr[0].target,
            Target::Snippet(SnippetAction::Paste { key: ";TARİH".into(), text: "özel tarih".into() })
        );

        let r_en = rows(";now", &user, dt()).unwrap();
        assert_eq!(
            r_en[0].target,
            Target::Snippet(SnippetAction::Paste { key: ";now".into(), text: "right now".into() })
        );

        // Other built-ins remain available in both languages.
        assert_eq!(
            rows(";saat", &user, dt()).unwrap()[0].target,
            Target::Snippet(SnippetAction::Paste { key: ";saat".into(), text: "05:09".into() })
        );
        assert_eq!(
            rows(";date", &user, dt()).unwrap()[0].target,
            Target::Snippet(SnippetAction::Paste { key: ";date".into(), text: "2026-12-07".into() })
        );
        assert_eq!(
            rows(";time", &user, dt()).unwrap()[0].target,
            Target::Snippet(SnippetAction::Paste { key: ";time".into(), text: "05:09".into() })
        );
    }

    #[test]
    fn a_snippet_with_the_same_key_replaces_the_old_one_in_place() {
        let mut list = vec![snip(";bir", "1"), snip(";Şirket", "eski"), snip(";iki", "2")];
        assert!(upsert_in(&mut list, ";sirket", "yeni"));
        assert_eq!(list, vec![snip(";bir", "1"), snip(";sirket", "yeni"), snip(";iki", "2")]);
    }

    #[test]
    fn snippets_save_and_reload_via_kept_and_detect_external_changes() {
        let file = kept::test_file("snippets");
        let _ = std::fs::remove_file(&file);

        let mut cache = SnippetCache::default();
        cache.reload_if_changed(&file);
        assert!(cache.list.is_empty());

        let saved = upsert(&file, ";imza", "Merhaba,\nAli").unwrap().unwrap();
        assert_eq!(saved, vec![snip(";imza", "Merhaba,\nAli")]);

        // Reload detects the newly created file.
        cache.reload_if_changed(&file);
        assert_eq!(cache.list, saved);

        // Saving a second snippet preserves insertion order.
        upsert(&file, ";mail", "ali@example.com").unwrap().unwrap();
        cache.reload_if_changed(&file);
        assert_eq!(cache.list, vec![snip(";imza", "Merhaba,\nAli"), snip(";mail", "ali@example.com")]);

        std::fs::remove_file(&file).unwrap();
    }

    #[test]
    fn an_equals_sign_inside_the_text_stays_in_the_text() {
        assert_eq!(
            parse_query(";sum = 1+1=2"),
            Some(SnippetQuery::Save { key: ";sum".into(), text: "1+1=2".into() })
        );
        assert_eq!(
            parse_query(";x==="),
            Some(SnippetQuery::Save { key: ";x".into(), text: "==".into() })
        );
        // A key with '=' can't exist: the first '=' always ends the key.
        assert_eq!(normalize_key("a=b"), None);
    }

    #[test]
    fn trailing_spaces_and_a_lone_semicolon_do_not_break_the_query() {
        assert_eq!(parse_query("  ;imza   "), Some(SnippetQuery::Search(";imza".into())));
        assert_eq!(parse_query(";"), Some(SnippetQuery::Search(";".into())));
        assert_eq!(parse_query(" ;imza =  hi  "), Some(SnippetQuery::Save { key: ";imza".into(), text: "hi".into() }));
        // Text before the ';' is not a snippet query.
        assert_eq!(parse_query("x;imza"), None);
        assert_eq!(parse_query(""), None);
        let r = rows(";imza   ", &[snip(";imza", "a")], dt()).unwrap();
        assert_eq!(r.len(), 1);
    }

    #[test]
    fn exact_matches_come_before_prefix_and_substring_matches() {
        let all = vec![snip(";bimza", "3"), snip(";imzaci", "2"), snip(";imza", "1")];
        let names: Vec<String> = search_entries(&all, ";imza", 8).into_iter().map(|s| s.key).collect();
        assert_eq!(names, [";imza", ";imzaci", ";bimza"]);
        assert!(search_entries(&all, ";imza", 0).is_empty());
        assert_eq!(search_entries(&all, ";", 2).len(), 2);
    }

    #[test]
    fn a_trailing_backslash_and_unknown_escapes_are_kept_as_typed() {
        assert_eq!(unescape(r"C:\Users\x"), "C:\\Users\\x");
        assert_eq!(unescape(r"end\"), "end\\");
        assert_eq!(unescape(r"a\\nb"), "a\\nb");
    }

    #[test]
    fn loading_drops_oversized_or_invalid_snippets_and_merges_duplicate_keys() {
        let file = kept::test_file("snippets-clean");
        let _ = std::fs::remove_file(&file);
        let raw = vec![
            snip(";ok", "1"),
            snip(";big", &"x".repeat(MAX_TEXT_CHARS + 1)),
            snip(";empty", ""),
            snip(";two words", "x"),
            snip(&format!(";{}", "k".repeat(MAX_KEY_CHARS + 1)), "x"),
            snip(";OK", "2"),
        ];
        save(&file, &raw).unwrap();
        assert_eq!(load(&file), vec![snip(";OK", "2")]);
        std::fs::remove_file(&file).unwrap();
    }

    #[test]
    fn the_cache_forgets_snippets_when_the_file_is_deleted() {
        let file = kept::test_file("snippets-gone");
        let _ = std::fs::remove_file(&file);
        upsert(&file, ";a", "1").unwrap();
        let mut cache = SnippetCache::default();
        cache.reload_if_changed(&file);
        assert_eq!(cache.list.len(), 1);
        std::fs::remove_file(&file).unwrap();
        cache.reload_if_changed(&file);
        assert!(cache.list.is_empty());
    }

    #[test]
    fn upsert_refuses_an_invalid_key_or_text_without_writing() {
        let file = kept::test_file("snippets-refuse");
        let _ = std::fs::remove_file(&file);
        assert!(upsert(&file, "two words", "x").unwrap().is_none());
        assert!(upsert(&file, ";a", "").unwrap().is_none());
        assert!(upsert(&file, ";a", &"x".repeat(MAX_TEXT_CHARS + 1)).unwrap().is_none());
        assert!(!file.exists());
    }

    #[test]
    fn previews_are_one_line_and_cut_with_an_ellipsis() {
        assert_eq!(preview("a\r\nb\tc", 70), "a ⏎ b c");
        assert_eq!(preview(&"ş".repeat(100), 10).chars().count(), 10);
        assert!(preview(&"ş".repeat(100), 10).ends_with('…'));
        assert_eq!(preview("abc", 0), "");
    }
}
