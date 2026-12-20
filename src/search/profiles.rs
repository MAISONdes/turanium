//! Workspace profiles in Search: groups of apps, files, folders and URLs saved
//! in `data\profiles.json` and launched sequentially via `ShellExecuteExW`.
//! No background watcher: the file is reloaded only when its metadata changes.

use std::collections::HashSet;
use std::io;
use std::path::Path;
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use super::{AppItem, Found, Target, fold, pathopen, score, shell, url};
use crate::i18n::{tr, trf};
use crate::kept;
use crate::log;
use crate::taskbar::pins::{program_of_app, valid_app_id};
use crate::window::arrange;

/// Maximum number of saved profiles.
pub const MAX_PROFILES: usize = 20;
/// Maximum number of items in a single profile.
pub const MAX_ITEMS: usize = 20;
/// Maximum characters in a profile name.
pub const MAX_NAME_CHARS: usize = 40;

const APPS_FOLDER_PREFIX: &str = "shell:AppsFolder\\";

/// One launchable item inside a workspace profile.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileItem {
    /// File path, folder path, program, URL, or `shell:AppsFolder\<id>`.
    pub target: String,
    /// Optional human-readable name (e.g. an app's display name).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
    /// Optional window layout applied after launch (canonical action id, e.g. `"left-half"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout: Option<String>,
}

impl ProfileItem {
    /// Display name for Search and Settings rows.
    pub fn display_name(&self) -> String {
        if !self.label.is_empty() {
            return self.label.clone();
        }
        short_target(&self.target)
    }
}

/// A named workspace profile in `data\profiles.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    pub name: String,
    #[serde(default)]
    pub items: Vec<ProfileItem>,
}

/// Action attached to a profile Search row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProfileAction {
    /// Launch all items in the named profile.
    Launch(String),
    /// Create a new empty profile.
    Create(String),
    /// Append an item to an existing profile.
    AddItem { profile: String, item: ProfileItem },
}

/// Parsed intent of a `profil` / `profile` Search query.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProfileQuery {
    ListAll,
    Filter(String),
    Create(String),
    AddItem { profile: String, target: String, layout: Option<String> },
}

/// Outcome of trying to append an item to a profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AddResult {
    Added,
    AlreadyPresent,
    Full,
    NotFound,
    Invalid,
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

/// In-memory cache of `data\profiles.json` that reloads only when mtime/size changes.
#[derive(Default)]
pub struct ProfileCache {
    pub list: Vec<Profile>,
    stamp: Option<FileStamp>,
    loaded: bool,
}

impl ProfileCache {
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
    pub fn set(&mut self, list: Vec<Profile>, path: Option<&Path>) {
        self.list = list;
        self.stamp = path.and_then(file_stamp);
        self.loaded = true;
    }
}

/// Whether `name` is acceptable as a profile name.
pub fn valid_name(name: &str) -> bool {
    let name = name.trim();
    !name.is_empty()
        && name.chars().count() <= MAX_NAME_CHARS
        && !name.chars().any(char::is_control)
        && !name.contains('+')
}

/// Whether `target` is a valid path, URL, or `shell:AppsFolder\<id>`.
pub fn valid_target(target: &str) -> bool {
    let t = target.trim();
    if t.is_empty() || t.chars().any(char::is_control) {
        return false;
    }
    if let Some(head) = t.get(..APPS_FOLDER_PREFIX.len())
        && head.eq_ignore_ascii_case(APPS_FOLDER_PREFIX)
    {
        return valid_app_id(&t[APPS_FOLDER_PREFIX.len()..]);
    }
    if url::detect(t).is_some() {
        return true;
    }
    pathopen::parse(t).is_some()
}

/// Short readable label for a target without an explicit label.
pub fn short_target(target: &str) -> String {
    if let Some(head) = target.get(..APPS_FOLDER_PREFIX.len())
        && head.eq_ignore_ascii_case(APPS_FOLDER_PREFIX)
    {
        return target[APPS_FOLDER_PREFIX.len()..].to_string();
    }
    if target.starts_with("https://") || target.starts_with("http://") {
        let rest = target.split_once("://").map_or(target, |(_, r)| r);
        return rest.trim_end_matches('/').to_string();
    }
    let clean = target.trim_end_matches('\\');
    clean.rsplit_once('\\').map_or_else(|| target.to_string(), |(_, name)| if name.is_empty() { target.to_string() } else { name.to_string() })
}

/// Parses a profile layout name in Turkish, English, or canonical action id.
pub fn parse_layout(s: &str) -> Option<arrange::Action> {
    let folded = fold(s);
    let norm = folded.split_whitespace().collect::<Vec<_>>().join(" ");
    match norm.as_str() {
        "left-half" | "sol yari" | "left half" | "left" => Some(arrange::Action::LeftHalf),
        "right-half" | "sag yari" | "right half" | "right" => Some(arrange::Action::RightHalf),
        "top-half" | "ust yari" | "top half" | "top" => Some(arrange::Action::TopHalf),
        "bottom-half" | "alt yari" | "bottom half" | "bottom" => Some(arrange::Action::BottomHalf),
        "top-left" | "sol ust" | "ust sol" | "top left" => Some(arrange::Action::TopLeft),
        "top-right" | "sag ust" | "ust sag" | "top right" => Some(arrange::Action::TopRight),
        "bottom-left" | "sol alt" | "alt sol" | "bottom left" => Some(arrange::Action::BottomLeft),
        "bottom-right" | "sag alt" | "alt sag" | "bottom right" => Some(arrange::Action::BottomRight),
        "maximize" | "maximise" | "buyut" => Some(arrange::Action::Maximize),
        "center" | "centre" | "ortala" => Some(arrange::Action::Center),
        _ => None,
    }
}

/// Short localised name for a profile item's layout.
pub fn layout_label(action: arrange::Action) -> &'static str {
    match action {
        arrange::Action::LeftHalf => tr("Left half"),
        arrange::Action::RightHalf => tr("Right half"),
        arrange::Action::TopHalf => tr("Top half"),
        arrange::Action::BottomHalf => tr("Bottom half"),
        arrange::Action::TopLeft => tr("Top left"),
        arrange::Action::TopRight => tr("Top right"),
        arrange::Action::BottomLeft => tr("Bottom left"),
        arrange::Action::BottomRight => tr("Bottom right"),
        arrange::Action::Maximize => tr("Maximise"),
        arrange::Action::Center => tr("Centre"),
        arrange::Action::NextMonitor | arrange::Action::ToggleTopmost => "",
    }
}

/// Localised layout name for `item`, if it has a valid layout.
pub fn item_layout_label(item: &ProfileItem) -> Option<&'static str> {
    item.layout.as_deref().and_then(parse_layout).map(layout_label).filter(|s| !s.is_empty())
}

/// Lowercase exe stem for direct `.exe` paths or file names; `None` for URLs,
/// folders, non-exe files, and `shell:AppsFolder\` entries.
pub fn exe_stem(target: &str) -> Option<String> {
    let s = target.trim().trim_matches('"').trim();
    if s.is_empty() {
        return None;
    }
    if let Some(colon) = s.find(':') {
        let is_drive = colon == 1 && s.as_bytes()[0].is_ascii_alphabetic();
        if !is_drive {
            return None;
        }
    }
    let file_name = s.rsplit(['\\', '/']).next()?;
    let (stem, ext) = file_name.rsplit_once('.')?;
    if stem.is_empty() || !ext.eq_ignore_ascii_case("exe") {
        return None;
    }
    Some(stem.to_ascii_lowercase())
}

fn clean_layout(raw: Option<String>) -> Option<String> {
    let s = raw?;
    let t = s.trim();
    if t.is_empty() {
        return None;
    }
    match parse_layout(t) {
        Some(action) => Some(action.id().to_string()),
        None => {
            log::debug(&format!("unknown profile layout ignored: {t}"));
            None
        }
    }
}

/// Parses `q` as a profile command in Turkish or English.
pub fn parse_query(q: &str) -> Option<ProfileQuery> {
    let trimmed = q.trim();
    if trimmed.is_empty() {
        return None;
    }
    let Some(pos) = trimmed.find(char::is_whitespace) else {
        let fq = fold(trimmed);
        return matches!(fq.as_str(), "profil" | "profiller" | "profile" | "profiles").then_some(ProfileQuery::ListAll);
    };
    let head = fold(&trimmed[..pos]);
    if !matches!(head.as_str(), "profil" | "profiller" | "profile" | "profiles") {
        return None;
    }
    let rest = trimmed[pos..].trim();
    if rest.is_empty() {
        return Some(ProfileQuery::ListAll);
    }
    // `profil <name> + <target>` or `profil <name> + <target> | <layout>`
    if let Some((left, right)) = rest.split_once('+') {
        let profile = left.trim();
        let right = right.trim();
        if profile.is_empty() || right.is_empty() {
            return None;
        }
        // Split at the last `|` only when what follows is a valid layout name; otherwise
        // keep `|` as part of the target (e.g. URL query strings).
        let (target, layout) = match right.rsplit_once('|') {
            Some((t, l)) => match parse_layout(l) {
                Some(action) => {
                    let t = t.trim();
                    if t.is_empty() {
                        return None;
                    }
                    (t, Some(action.id().to_string()))
                }
                None => (right, None),
            },
            None => (right, None),
        };
        return Some(ProfileQuery::AddItem { profile: profile.to_string(), target: target.to_string(), layout });
    }
    // `profil yeni <name>` / `profile new <name>`
    if let Some(sp) = rest.find(char::is_whitespace) {
        let kw = fold(&rest[..sp]);
        let name = rest[sp..].trim();
        if matches!(kw.as_str(), "yeni" | "new") && valid_name(name) {
            return Some(ProfileQuery::Create(name.to_string()));
        }
    }
    Some(ProfileQuery::Filter(rest.to_string()))
}

/// Resolves a typed target string into a `ProfileItem`: accepts a `shell:AppsFolder\`
/// target, a local/UNC path, a URL, or the best-matching app from `apps`.
pub fn resolve_target(raw: &str, apps: &[AppItem]) -> Option<ProfileItem> {
    let t = raw.trim();
    if t.is_empty() || t.chars().any(char::is_control) {
        return None;
    }
    if let Some(head) = t.get(..APPS_FOLDER_PREFIX.len())
        && head.eq_ignore_ascii_case(APPS_FOLDER_PREFIX)
    {
        let id = &t[APPS_FOLDER_PREFIX.len()..];
        if !valid_app_id(id) {
            return None;
        }
        let label = apps.iter().find(|a| a.id.eq_ignore_ascii_case(id)).map(|a| a.name.clone()).unwrap_or_default();
        return Some(ProfileItem { target: format!("{APPS_FOLDER_PREFIX}{id}"), label, layout: None });
    }
    if let Some(pq) = pathopen::parse(t) {
        return Some(ProfileItem { target: pq.path, label: String::new(), layout: None });
    }
    if let Some(addr) = url::detect(t) {
        return Some(ProfileItem { target: addr, label: String::new(), layout: None });
    }
    let folded_query = fold(t);
    let best = apps
        .iter()
        .enumerate()
        .filter_map(|(i, a)| {
            if !valid_app_id(&a.id) {
                return None;
            }
            let s = score(&a.name, t).or_else(|| score(&fold(&a.name), &folded_query))?;
            Some((s, a.name.len(), i, a))
        })
        .min_by_key(|(s, len, i, _)| (*s, *len, *i))?;
    Some(ProfileItem { target: format!("{APPS_FOLDER_PREFIX}{}", best.3.id), label: best.3.name.clone(), layout: None })
}

/// Parses clipboard text from Settings' "Paste link" into a `ProfileItem`.
pub fn item_from_paste(text: &str) -> Option<ProfileItem> {
    let t = text.trim();
    if t.is_empty() || t.contains(['\r', '\n']) {
        return None;
    }
    let stripped = t.trim_matches('"').trim_matches('\'').trim();
    resolve_target(stripped, &[])
}

/// Filters profiles by Turkish-folded exact, prefix, and substring match.
pub fn filter_profiles(profiles: &[Profile], term: &str) -> Vec<Profile> {
    let ft = fold(term);
    if ft.is_empty() {
        return profiles.to_vec();
    }
    let mut scored: Vec<(u8, usize)> = profiles
        .iter()
        .enumerate()
        .filter_map(|(i, p)| {
            let fn_name = fold(&p.name);
            let tier = if fn_name == ft {
                3
            } else if fn_name.starts_with(&ft) {
                2
            } else if fn_name.contains(&ft) {
                1
            } else {
                0
            };
            (tier > 0).then_some((tier, i))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, i)| profiles[i].clone()).collect()
}

/// Human-readable item count for a profile row.
pub fn item_count_label(count: usize) -> String {
    match count {
        0 => tr("Empty").into(),
        1 => tr("1 item").into(),
        n => trf("{} items", &[&n]),
    }
}

/// Builds Search rows for a profile query; empty when `q` is not a profile query.
pub fn rows(q: &str, profiles: &[Profile], apps: &[AppItem]) -> Vec<Found> {
    let Some(query) = parse_query(q) else {
        return Vec::new();
    };
    let to_row = |p: &Profile| Found {
        name: p.name.clone(),
        detail: item_count_label(p.items.len()),
        target: Target::Profile(ProfileAction::Launch(p.name.clone())),
    };
    match query {
        ProfileQuery::ListAll => profiles.iter().map(to_row).collect(),
        ProfileQuery::Filter(term) => filter_profiles(profiles, &term).iter().map(to_row).collect(),
        ProfileQuery::Create(name) => {
            let folded = fold(&name);
            if profiles.len() >= MAX_PROFILES || profiles.iter().any(|p| fold(&p.name) == folded) {
                return Vec::new();
            }
            vec![Found {
                name: trf("Create profile: {}", &[&name]),
                detail: tr("Profile").into(),
                target: Target::Profile(ProfileAction::Create(name)),
            }]
        }
        ProfileQuery::AddItem { profile, target, layout } => {
            let folded = fold(&profile);
            let Some(existing) = profiles.iter().find(|p| fold(&p.name) == folded) else {
                return Vec::new();
            };
            if existing.items.len() >= MAX_ITEMS {
                return Vec::new();
            }
            let Some(mut item) = resolve_target(&target, apps) else {
                return Vec::new();
            };
            item.layout = layout;
            if existing.items.iter().any(|i| i.target.eq_ignore_ascii_case(&item.target)) {
                return Vec::new();
            }
            let shown = item.display_name();
            let detail = match item_layout_label(&item) {
                Some(lbl) => format!("{} · {lbl}", tr("Profile")),
                None => tr("Profile").into(),
            };
            vec![Found {
                name: trf("Add to {}: {}", &[&existing.name, &shown]),
                detail,
                target: Target::Profile(ProfileAction::AddItem { profile: existing.name.clone(), item }),
            }]
        }
    }
}

/// Creates a new empty profile in `list`; returns false if invalid, duplicate, or full.
pub fn create_in(list: &mut Vec<Profile>, name: &str) -> bool {
    let name = name.trim();
    if !valid_name(name) || list.len() >= MAX_PROFILES {
        return false;
    }
    let folded = fold(name);
    if list.iter().any(|p| fold(&p.name) == folded) {
        return false;
    }
    list.push(Profile { name: name.to_string(), items: Vec::new() });
    true
}

/// Appends `item` to the named profile inside `list`.
pub fn add_item_in(list: &mut [Profile], profile_name: &str, mut item: ProfileItem) -> AddResult {
    if !valid_target(&item.target) {
        return AddResult::Invalid;
    }
    item.layout = clean_layout(item.layout);
    let folded = fold(profile_name);
    let Some(p) = list.iter_mut().find(|p| fold(&p.name) == folded) else {
        return AddResult::NotFound;
    };
    if p.items.iter().any(|i| i.target.eq_ignore_ascii_case(&item.target)) {
        return AddResult::AlreadyPresent;
    }
    if p.items.len() >= MAX_ITEMS {
        return AddResult::Full;
    }
    p.items.push(item);
    AddResult::Added
}

/// Loads profiles from `file`, enforcing caps and dropping malformed entries.
pub fn load(file: &Path) -> Vec<Profile> {
    let raw: Vec<Profile> = kept::load(file);
    let mut out: Vec<Profile> = Vec::new();
    for p in raw {
        if !create_in(&mut out, &p.name) {
            continue;
        }
        let added = out.last_mut().unwrap();
        for mut item in p.items {
            if added.items.len() >= MAX_ITEMS {
                break;
            }
            item.layout = clean_layout(item.layout);
            if valid_target(&item.target) && !added.items.iter().any(|i| i.target.eq_ignore_ascii_case(&item.target)) {
                added.items.push(item);
            }
        }
    }
    out
}

/// Writes `list` to `file` atomically via `kept::save`.
pub fn save(file: &Path, list: &[Profile]) -> io::Result<()> {
    kept::save(file, list)
}

/// Creates an empty profile in `file` and returns the updated list.
pub fn create(file: &Path, name: &str) -> io::Result<Option<Vec<Profile>>> {
    let mut list = load(file);
    if !create_in(&mut list, name) {
        return Ok(None);
    }
    save(file, &list)?;
    Ok(Some(list))
}

/// Adds an item to `profile_name` in `file` and returns the updated list.
pub fn add_item(file: &Path, profile_name: &str, item: ProfileItem) -> io::Result<Option<Vec<Profile>>> {
    let mut list = load(file);
    if add_item_in(&mut list, profile_name, item) != AddResult::Added {
        return Ok(None);
    }
    save(file, &list)?;
    Ok(Some(list))
}

/// Runs `open` on each item in order and returns `(opened, total)`.
pub fn launch_items(items: &[ProfileItem], mut open: impl FnMut(&str) -> bool) -> (usize, usize) {
    let mut opened = 0;
    for item in items {
        if open(&item.target) {
            opened += 1;
        }
    }
    (opened, items.len())
}

/// Cumulative lookup intervals: 0.7 s, 1.5 s, 3.0 s, 5.0 s.
const SNAP_STEP_MS: [u64; 4] = [700, 800, 1500, 2000];

struct PendingSnap {
    pid: Option<u32>,
    stem: Option<String>,
    excluded: HashSet<isize>,
    action: arrange::Action,
}

/// Whether we have a way to match the newly opened window (by PID or fallback exe stem).
fn can_locate_window(pid: Option<u32>, stem: Option<&str>) -> bool {
    pid.is_some() || stem.is_some()
}

fn fallback_exe_stem(target: &str) -> Option<String> {
    if let Some(stem) = exe_stem(target) {
        return Some(stem);
    }
    let head = target.get(..APPS_FOLDER_PREFIX.len())?;
    if head.eq_ignore_ascii_case(APPS_FOLDER_PREFIX) {
        let id = &target[APPS_FOLDER_PREFIX.len()..];
        return program_of_app(id).and_then(|p| exe_stem(&p));
    }
    None
}

/// Launches every item in `profile` sequentially on a worker thread.
pub fn launch(profile: &Profile) -> (usize, usize) {
    launch_items(&profile.items, shell::open_target)
}

/// Launches every item in `profile` sequentially on a worker thread, reports
/// `(opened, total)` immediately through `on_launched`, and then waits on the
/// same worker thread at 0.7 / 1.5 / 3.0 / 5.0 s to arrange items with layouts.
pub fn launch_and_snap(profile: &Profile, on_launched: impl FnOnce(usize, usize)) {
    let mut opened = 0usize;
    let mut pending: Vec<PendingSnap> = Vec::new();
    for item in &profile.items {
        let action = match item.layout.as_deref() {
            Some(raw) if !raw.trim().is_empty() => match parse_layout(raw) {
                Some(a) => Some(a),
                None => {
                    log::debug(&format!("unknown profile layout ignored: {raw}"));
                    None
                }
            },
            _ => None,
        };
        let Some(action) = action else {
            if shell::open_target(&item.target) {
                opened += 1;
            }
            continue;
        };
        let stem = fallback_exe_stem(&item.target);
        let excluded = stem.as_deref().map(arrange::existing_windows_by_exe_stem).unwrap_or_default();
        let (ok, pid) = shell::open_target_with_pid(&item.target);
        if !ok {
            continue;
        }
        opened += 1;
        if can_locate_window(pid, stem.as_deref()) {
            pending.push(PendingSnap { pid, stem, excluded, action });
        } else {
            log::debug(&format!("profile layout skipped (no pid or exe stem, {:?})", action));
        }
    }
    on_launched(opened, profile.items.len());
    if pending.is_empty() {
        return;
    }
    for delay_ms in SNAP_STEP_MS {
        std::thread::sleep(Duration::from_millis(delay_ms));
        let mut snapped: Vec<isize> = Vec::new();
        pending.retain(|p| {
            let by_pid = p.pid.and_then(arrange::find_window_by_pid).filter(|h| !p.excluded.contains(h));
            let hwnd = by_pid.or_else(|| {
                p.stem.as_deref().and_then(|s| arrange::find_window_by_exe_stem(s, &p.excluded))
            });
            let Some(hwnd) = hwnd else {
                return true;
            };
            let via = if by_pid.is_some() { "pid" } else { "exe" };
            let pid_str = p.pid.map_or_else(|| "-".into(), |v| v.to_string());
            // Use idempotent placement so a window opening already maximised is not restored.
            match arrange::place(hwnd, p.action) {
                Ok(()) => log::debug(&format!("profile window arranged ({via}, pid {pid_str}, {:?})", p.action)),
                Err(e) => log::debug(&format!("profile window arrange failed ({via}, pid {pid_str}, {:?}): {e}", p.action)),
            }
            snapped.push(hwnd);
            false
        });
        for hwnd in snapped {
            for p in &mut pending {
                p.excluded.insert(hwnd);
            }
        }
        if pending.is_empty() {
            return;
        }
    }
    for p in pending {
        let pid_str = p.pid.map_or_else(|| "-".into(), |v| v.to_string());
        log::debug(&format!(
            "profile window not found (pid {pid_str}, {:?}, stem={:?})",
            p.action,
            p.stem.as_deref().unwrap_or("-")
        ));
    }
}

/// Short user-facing status line after launching a profile.
pub fn launch_summary(opened: usize, total: usize) -> String {
    if total == 0 {
        tr("Profile is empty").into()
    } else {
        trf("{} / {} opened", &[&opened, &total])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str, id: &str) -> AppItem {
        AppItem { name: name.into(), id: id.into() }
    }

    fn item(target: &str) -> ProfileItem {
        ProfileItem { target: target.into(), label: String::new(), layout: None }
    }

    #[test]
    fn turkish_and_english_profile_queries_are_parsed() {
        assert_eq!(parse_query("profil"), Some(ProfileQuery::ListAll));
        assert_eq!(parse_query("profiller"), Some(ProfileQuery::ListAll));
        assert_eq!(parse_query("PROFİL"), Some(ProfileQuery::ListAll));
        assert_eq!(parse_query("PROFİLLER"), Some(ProfileQuery::ListAll));
        assert_eq!(parse_query("profile"), Some(ProfileQuery::ListAll));
        assert_eq!(parse_query("profiles"), Some(ProfileQuery::ListAll));

        assert_eq!(parse_query("profil kod"), Some(ProfileQuery::Filter("kod".into())));
        assert_eq!(parse_query("profile code"), Some(ProfileQuery::Filter("code".into())));
        assert_eq!(parse_query("PROFİL IŞIK"), Some(ProfileQuery::Filter("IŞIK".into())));

        assert_eq!(parse_query("profil yeni kod"), Some(ProfileQuery::Create("kod".into())));
        assert_eq!(parse_query("profile new code"), Some(ProfileQuery::Create("code".into())));
        assert_eq!(parse_query("PROFİL YENİ İŞ"), Some(ProfileQuery::Create("İŞ".into())));

        assert_eq!(
            parse_query(r"profil kod + C:\x"),
            Some(ProfileQuery::AddItem { profile: "kod".into(), target: r"C:\x".into(), layout: None })
        );
        assert_eq!(
            parse_query(r"profile code + C:\x"),
            Some(ProfileQuery::AddItem { profile: "code".into(), target: r"C:\x".into(), layout: None })
        );
        assert_eq!(
            parse_query(r"profil kod + C:\x | sol yarı"),
            Some(ProfileQuery::AddItem { profile: "kod".into(), target: r"C:\x".into(), layout: Some("left-half".into()) })
        );
        assert_eq!(
            parse_query(r"profile code + C:\x | left half"),
            Some(ProfileQuery::AddItem { profile: "code".into(), target: r"C:\x".into(), layout: Some("left-half".into()) })
        );
        assert_eq!(
            parse_query(r"profil kod + C:\x | bilinmeyen"),
            Some(ProfileQuery::AddItem { profile: "kod".into(), target: r"C:\x | bilinmeyen".into(), layout: None })
        );
        assert_eq!(
            parse_query(r"profil kod + C:\x | "),
            Some(ProfileQuery::AddItem { profile: "kod".into(), target: r"C:\x |".into(), layout: None })
        );
        assert_eq!(parse_query("profil kod + | sol yarı"), None);
        assert_eq!(parse_query("profil kod + "), None);
        assert_eq!(parse_query("chrome"), None);
        assert_eq!(parse_query("pro"), None);
    }

    #[test]
    fn targets_resolve_paths_urls_apps_and_reject_unknowns() {
        let apps = vec![
            app("Terminal", "Microsoft.WindowsTerminal_8wekyb3d8bbwe!App"),
            app("Not Defteri", "Microsoft.WindowsNotepad_8wekyb3d8bbwe!App"),
        ];

        assert_eq!(resolve_target(r"C:\x", &apps), Some(item(r"C:\x")));
        assert_eq!(resolve_target("github.com", &apps), Some(item("https://github.com")));
        assert_eq!(
            resolve_target("Terminal", &apps),
            Some(ProfileItem {
                target: r"shell:AppsFolder\Microsoft.WindowsTerminal_8wekyb3d8bbwe!App".into(),
                label: "Terminal".into(),
                layout: None,
            })
        );
        assert_eq!(
            resolve_target(r"shell:AppsFolder\Microsoft.WindowsTerminal_8wekyb3d8bbwe!App", &apps),
            Some(ProfileItem {
                target: r"shell:AppsFolder\Microsoft.WindowsTerminal_8wekyb3d8bbwe!App".into(),
                label: "Terminal".into(),
                layout: None,
            })
        );
        assert_eq!(resolve_target("unknown_xyz", &apps), None);
    }

    #[test]
    fn rows_list_filter_create_and_add_with_turkish_folding() {
        let apps = vec![app("Terminal", "Microsoft.WindowsTerminal_8wekyb3d8bbwe!App")];
        let profiles = vec![
            Profile { name: "Kodlama".into(), items: vec![item("https://github.com")] },
            Profile { name: "İş".into(), items: vec![] },
        ];

        let all = rows("profil", &profiles, &apps);
        assert_eq!(all.len(), 2);
        assert_eq!((all[0].name.as_str(), all[0].detail.as_str()), ("Kodlama", "1 item"));
        assert_eq!((all[1].name.as_str(), all[1].detail.as_str()), ("İş", "Empty"));

        let filtered = rows("profil IS", &profiles, &apps);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].name, "İş");

        let created = rows("profil yeni Oyun", &profiles, &apps);
        assert_eq!(created.len(), 1);
        assert_eq!(created[0].target, Target::Profile(ProfileAction::Create("Oyun".into())));

        // Duplicate name (folded) is not offered again.
        assert!(rows("profil yeni IS", &profiles, &apps).is_empty());

        let added = rows("profil kodlama + Terminal", &profiles, &apps);
        assert_eq!(added.len(), 1);
        assert_eq!(added[0].name, "Add to Kodlama: Terminal");
    }

    #[test]
    fn caps_of_twenty_profiles_and_twenty_items_are_enforced() {
        let mut list = Vec::new();
        for i in 0..MAX_PROFILES {
            assert!(create_in(&mut list, &format!("p{i}")));
        }
        assert!(!create_in(&mut list, "extra"));

        for i in 0..MAX_ITEMS {
            assert_eq!(add_item_in(&mut list, "p0", item(&format!("https://s{i}.example.com"))), AddResult::Added);
        }
        assert_eq!(add_item_in(&mut list, "p0", item("https://extra.example.com")), AddResult::Full);
        assert_eq!(add_item_in(&mut list, "p0", item("https://s0.example.com")), AddResult::AlreadyPresent);
    }

    #[test]
    fn launching_counts_opened_items_and_skips_failures() {
        let items = vec![item("https://a.example.com"), item(r"C:\missing"), item("https://b.example.com")];
        let (opened, total) = launch_items(&items, |t| t.starts_with("https://"));
        assert_eq!((opened, total), (2, 3));
        assert_eq!(launch_summary(2, 3), "2 / 3 opened");
        assert_eq!(launch_summary(0, 0), "Profile is empty");
    }

    #[test]
    fn paste_accepts_quoted_paths_folders_and_links_and_rejects_junk() {
        assert_eq!(item_from_paste(r#"  "C:\Projects\turanium"  "#), Some(item(r"C:\Projects\turanium")));
        assert_eq!(item_from_paste("https://docs.rs"), Some(item("https://docs.rs")));
        assert_eq!(item_from_paste("github.com"), Some(item("https://github.com")));
        assert_eq!(item_from_paste("just words"), None);
        assert_eq!(item_from_paste("https://a.com\nhttps://b.com"), None);
    }

    #[test]
    fn profiles_save_and_reload_via_kept_and_detect_external_changes() {
        let file = kept::test_file("profiles");
        let _ = std::fs::remove_file(&file);

        let mut cache = ProfileCache::default();
        cache.reload_if_changed(&file);
        assert!(cache.list.is_empty());

        let created = create(&file, "Kodlama").unwrap().unwrap();
        assert_eq!(created.len(), 1);
        cache.reload_if_changed(&file);
        assert_eq!(cache.list, created);

        let updated = add_item(&file, "kodlama", item("https://github.com")).unwrap().unwrap();
        assert_eq!(updated[0].items.len(), 1);
        cache.reload_if_changed(&file);
        assert_eq!(cache.list, updated);

        std::fs::remove_file(&file).unwrap();
    }

    #[test]
    fn a_plus_inside_the_target_stays_in_the_target_and_names_cannot_hold_one() {
        assert_eq!(
            parse_query("profil kod + https://a.com/?q=a+b"),
            Some(ProfileQuery::AddItem { profile: "kod".into(), target: "https://a.com/?q=a+b".into(), layout: None })
        );
        assert_eq!(
            parse_query("profil  kod   +   C:\\x  "),
            Some(ProfileQuery::AddItem { profile: "kod".into(), target: "C:\\x".into(), layout: None })
        );
        assert_eq!(parse_query("profil + x"), None);
        assert!(!valid_name("a+b"));
        assert!(!valid_name("   "));
        assert!(!valid_name(&"n".repeat(MAX_NAME_CHARS + 1)));
        assert!(valid_name(&"n".repeat(MAX_NAME_CHARS)));
    }

    #[test]
    fn a_too_long_new_name_is_a_filter_not_a_create() {
        let long = "n".repeat(MAX_NAME_CHARS + 1);
        assert_eq!(parse_query(&format!("profil yeni {long}")), Some(ProfileQuery::Filter(format!("yeni {long}"))));
        assert_eq!(parse_query("profil yeni"), Some(ProfileQuery::Filter("yeni".into())));
        assert_eq!(parse_query("profil   "), Some(ProfileQuery::ListAll));
        assert_eq!(parse_query("profilim"), None);
    }

    #[test]
    fn loading_enforces_both_caps_and_drops_duplicates_and_bad_targets() {
        let file = kept::test_file("profiles-clean");
        let _ = std::fs::remove_file(&file);
        let mut raw: Vec<Profile> = (0..MAX_PROFILES + 3)
            .map(|i| Profile { name: format!("p{i}"), items: Vec::new() })
            .collect();
        raw[0].items = (0..MAX_ITEMS + 5).map(|i| item(&format!("https://s{i}.example.com"))).collect();
        raw[1].items = vec![item("https://a.com"), item("HTTPS://A.COM"), item("javascript:alert(1)"), item("just words")];
        raw.insert(2, Profile { name: "P0".into(), items: Vec::new() });
        raw.insert(3, Profile { name: "a+b".into(), items: Vec::new() });
        save(&file, &raw).unwrap();
        let got = load(&file);
        assert_eq!(got.len(), MAX_PROFILES);
        assert_eq!(got[0].items.len(), MAX_ITEMS);
        assert_eq!(got[1].items, vec![item("https://a.com")]);
        assert!(got.iter().all(|p| p.name != "a+b" && p.name != "P0"));
        std::fs::remove_file(&file).unwrap();
    }

    #[test]
    fn create_and_add_rows_are_withheld_when_full_or_duplicate_or_unknown() {
        let apps: Vec<AppItem> = Vec::new();
        let full = Profile { name: "Dolu".into(), items: (0..MAX_ITEMS).map(|i| item(&format!("https://s{i}.example.com"))).collect() };
        let list = vec![full, Profile { name: "Boş".into(), items: vec![item("https://a.com")] }];
        assert!(rows("profil dolu + https://new.example.com", &list, &apps).is_empty());
        assert!(rows("profil bos + https://a.com", &list, &apps).is_empty());
        assert!(rows("profil yok + https://a.com", &list, &apps).is_empty());
        assert!(rows("profil bos + just words", &list, &apps).is_empty());
        assert_eq!(rows("profil bos + https://b.com", &list, &apps).len(), 1);
    }

    #[test]
    fn launching_runs_items_in_order() {
        let items = vec![item("https://1.example.com"), item("https://2.example.com"), item("https://3.example.com")];
        let mut seen = Vec::new();
        let (opened, total) = launch_items(&items, |t| {
            seen.push(t.to_string());
            true
        });
        assert_eq!((opened, total), (3, 3));
        assert_eq!(seen, ["https://1.example.com", "https://2.example.com", "https://3.example.com"]);
    }

    #[test]
    fn short_targets_name_the_last_folder_the_host_or_the_app_id() {
        assert_eq!(short_target(r"D:\Demo\Projects\"), "Projects");
        assert_eq!(short_target(r"D:\"), r"D:\");
        assert_eq!(short_target("https://github.com/"), "github.com");
        assert_eq!(short_target(r"shell:AppsFolder\X.Y!App"), "X.Y!App");
    }

    #[test]
    fn profile_layouts_parse_bilingually_and_legacy_json_loads_without_layout() {
        assert_eq!(parse_layout("sol yarı"), Some(arrange::Action::LeftHalf));
        assert_eq!(parse_layout("SAG YARI"), Some(arrange::Action::RightHalf));
        assert_eq!(parse_layout("left half"), Some(arrange::Action::LeftHalf));
        assert_eq!(parse_layout("top left"), Some(arrange::Action::TopLeft));
        assert_eq!(parse_layout("sağ alt"), Some(arrange::Action::BottomRight));
        assert_eq!(parse_layout("BÜYÜT"), Some(arrange::Action::Maximize));
        assert_eq!(parse_layout("ortala"), Some(arrange::Action::Center));
        assert_eq!(parse_layout("center"), Some(arrange::Action::Center));
        assert_eq!(parse_layout("left-half"), Some(arrange::Action::LeftHalf));
        assert_eq!(parse_layout("bogus"), None);
        assert_eq!(parse_layout(""), None);

        // Old profiles.json without `layout` loads cleanly and omits `layout` when re-saved.
        let file = kept::test_file("profiles-legacy");
        let _ = std::fs::remove_file(&file);
        std::fs::write(
            &file,
            r#"[{"name":"Kodlama","items":[{"target":"https://github.com"},{"target":"C:\\Tools\\a.exe","layout":"sol yarı"},{"target":"C:\\Tools\\b.exe","layout":"bilinmeyen"}]}]"#,
        )
        .unwrap();
        let loaded = load(&file);
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].items.len(), 3);
        assert_eq!(loaded[0].items[0].layout, None);
        assert_eq!(loaded[0].items[1].layout.as_deref(), Some("left-half"));
        assert_eq!(loaded[0].items[2].layout, None, "unknown layout is ignored");

        let json = serde_json::to_string(&loaded[0].items[0]).unwrap();
        assert!(!json.contains("layout"), "empty layout is omitted from json: {json}");
        std::fs::remove_file(&file).unwrap();

        // Search row shows the parsed layout in detail and stores canonical id on the item.
        let apps = vec![app("Terminal", "Microsoft.WindowsTerminal_8wekyb3d8bbwe!App")];
        let r = rows("profil kodlama + Terminal | sağ yarı", &loaded, &apps);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].detail, "Profile · Right half");
        match &r[0].target {
            Target::Profile(ProfileAction::AddItem { item, .. }) => assert_eq!(item.layout.as_deref(), Some("right-half")),
            other => panic!("unexpected target: {other:?}"),
        }
    }

    #[test]
    fn adding_an_item_stores_a_canonical_layout_and_drops_an_unknown_one() {
        let mut list = vec![Profile { name: "Kodlama".into(), items: vec![] }];
        let with = |layout: &str| ProfileItem { target: r"C:\Tools\a.exe".into(), label: String::new(), layout: Some(layout.into()) };
        assert_eq!(add_item_in(&mut list, "kodlama", with(" Sol Yarı ")), AddResult::Added);
        assert_eq!(list[0].items[0].layout.as_deref(), Some("left-half"));

        let mut list = vec![Profile { name: "Kodlama".into(), items: vec![] }];
        assert_eq!(add_item_in(&mut list, "kodlama", with("nonsense")), AddResult::Added);
        assert_eq!(list[0].items[0].layout, None);
        assert_eq!(add_item_in(&mut list, "kodlama", with("   ")), AddResult::AlreadyPresent);
    }

    #[test]
    fn layouts_that_are_not_window_snaps_are_not_accepted_for_profiles() {
        // Moving to another monitor and always-on-top make no sense for a launch.
        assert_eq!(parse_layout("next-monitor"), None);
        assert_eq!(parse_layout("toggle-topmost"), None);
        assert_eq!(parse_layout("always on top"), None);
        for a in arrange::Action::ALL {
            match a {
                arrange::Action::NextMonitor | arrange::Action::ToggleTopmost => assert_eq!(parse_layout(a.id()), None),
                _ => assert_eq!(parse_layout(a.id()), Some(a), "{a:?}"),
            }
        }
    }

    #[test]
    fn exe_stem_only_extracts_executable_names() {
        assert_eq!(exe_stem(r"C:\Windows\System32\notepad.exe").as_deref(), Some("notepad"));
        assert_eq!(exe_stem(r#" "C:\Tools\Code.EXE" "#).as_deref(), Some("code"));
        assert_eq!(exe_stem("https://github.com/app.exe"), None);
        assert_eq!(exe_stem(r"shell:AppsFolder\Microsoft.WindowsTerminal_8wekyb3d8bbwe!App"), None);
        assert_eq!(exe_stem(r"C:\Users\Demo\notes.txt"), None);
    }

    #[test]
    fn pipe_inside_target_stays_part_of_target_unless_suffix_is_a_valid_layout() {
        assert_eq!(
            parse_query("profil kod + https://x/?a=b|c"),
            Some(ProfileQuery::AddItem { profile: "kod".into(), target: "https://x/?a=b|c".into(), layout: None })
        );
        assert_eq!(
            parse_query("profil kod + https://x/?a=b|c | sol yarı"),
            Some(ProfileQuery::AddItem {
                profile: "kod".into(),
                target: "https://x/?a=b|c".into(),
                layout: Some("left-half".into()),
            })
        );
        let list = vec![Profile { name: "kod".into(), items: vec![] }];
        let r = rows("profil kod + https://x/?a=b|c", &list, &[]);
        assert_eq!(r.len(), 1);
        match &r[0].target {
            Target::Profile(ProfileAction::AddItem { item, .. }) => {
                assert_eq!(item.target, "https://x/?a=b|c");
                assert_eq!(item.layout, None);
            }
            other => panic!("unexpected target: {other:?}"),
        }
    }

    #[test]
    fn pending_snap_waits_with_pid_or_exe_stem_and_skips_when_neither_exists() {
        assert!(can_locate_window(Some(1234), None));
        assert!(can_locate_window(None, Some("notepad")));
        assert!(can_locate_window(Some(1234), Some("notepad")));
        assert!(!can_locate_window(None, None));
    }
}
