//! Quick search: apps, Windows' settings pages and files by name, as you
//! type. Everything is looked up on this PC; only "Search the web" goes
//! out, and only when it is picked.

pub mod calc;
pub mod commands;
pub mod index;
pub mod pages;
pub mod panel;
pub mod pathopen;
pub mod profiles;
pub mod recent;
pub mod shell;
pub mod snippets;
pub mod url;

use std::collections::HashMap;

use crate::i18n::{Lang, tr, trf};
use pages::PAGES;

/// Lowercase and fold Turkish diacritics so ASCII typing matches Turkish words
/// (e.g. "parlaklik" matches "parlaklık", "ISIK" matches "Işık").
pub fn fold(s: &str) -> String {
    s.trim().chars().flat_map(fold_char).collect()
}

fn fold_char(c: char) -> impl Iterator<Item = char> {
    c.to_lowercase()
        // 'İ'.to_lowercase() yields 'i' followed by U+0307 combining dot above.
        .filter(|c| *c != '\u{307}')
        .map(|c| match c {
            'ı' => 'i',
            'ğ' => 'g',
            'ü' => 'u',
            'ş' => 's',
            'ö' => 'o',
            'ç' => 'c',
            c => c,
        })
}

/// An app from Windows' Applications folder.
#[derive(Clone, Debug, PartialEq)]
pub struct AppItem {
    pub name: String,
    pub id: String,
}

/// What a result opens.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    App(String),
    /// A settings page's address.
    Page(&'static str),
    /// A file's or folder's path.
    File(String),
    /// The words to look for on the web.
    Web(String),
    /// A typed web address, opened directly in the default browser.
    Link(String),
    /// The answer to a typed sum, to copy.
    Answer(String),
    /// A typed quick command (volume, brightness, theme, focus timer, window, note, task).
    Command(commands::Command),
    /// A text snippet to paste or save.
    Snippet(snippets::SnippetAction),
    /// A workspace profile to open, create or extend.
    Profile(profiles::ProfileAction),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    /// A settings page's in English (see `shown_name`).
    pub name: String,
    /// What it is: "App", "Settings" (in English, see `shown_detail`), or
    /// the folder a file is in.
    pub detail: String,
    pub target: Target,
}

impl Found {
    /// The name as shown: a settings page's in the current language.
    pub fn shown_name(&self) -> &str {
        match self.target {
            Target::Page(_) => tr(&self.name),
            _ => &self.name,
        }
    }

    /// What it is, as shown: a file's folder or pre-formatted command detail
    /// as it is, "App", "Settings" and "Link" in the current language.
    pub fn shown_detail(&self) -> &str {
        match self.target {
            Target::File(_) | Target::Command(_) | Target::Snippet(_) | Target::Profile(_) => &self.detail,
            _ => tr(&self.detail),
        }
    }
}

/// News from the background.
#[derive(Debug)]
pub enum News {
    Apps(Vec<AppItem>),
    /// Paths for question number `asked`, newest first; `None` when Windows'
    /// search can't be asked.
    Files { asked: u64, paths: Option<Vec<String>> },
    /// An icon's pixels (premultiplied BGRA), by what it belongs to.
    Icon { of: String, size: (u32, u32), pixels: Vec<u8> },
    /// Directory listing for a typed local path query.
    Path { asked: u64, query: String, listing: pathopen::PathListing },
    /// Current speaker volume (0..=100) and mute flag, or `None` without a device.
    Audio(Option<(u8, bool)>),
    /// Current screen brightness (0..=100), or `None` when unsupported.
    Brightness(Option<u8>),
    /// Current Windows light-theme flag.
    LightTheme(bool),
    /// Outcome of a `Ctrl+Shift+Enter` elevated launch.
    AdminDone { asked: u64, index: usize, found: Found, outcome: shell::AdminOutcome },
    /// Outcome of running a typed command on a worker thread.
    CommandDone {
        cmd: commands::Command,
        ok: bool,
        volume: Option<(u8, bool)>,
        brightness: Option<u8>,
        light_theme: Option<bool>,
    },
    /// A note added from Search, so an already-loaded Notes tab reloads it.
    NoteAdded(crate::notes::Note),
    /// A task added from Search, so an already-loaded Todo tab reloads it.
    TodoAdded(crate::todo::Todo),
    /// Outcome of saving a snippet from Search.
    SnippetsSaved { ok: bool, list: Option<Vec<snippets::Snippet>> },
    /// Outcome of creating a profile or adding an item from Search.
    ProfilesSaved { ok: bool, list: Option<Vec<profiles::Profile>> },
    /// Outcome of launching a workspace profile's items on a worker thread.
    ProfileLaunched { name: String, opened: usize, total: usize },
}

/// Most results kept.
const MOST: usize = 14;
/// Where a file stands against an app that matches as well.
const PAGE_AFTER: u32 = 2;
/// Past an app's initials (30): a folder full of files starting with the
/// query must not push out "Google Chrome" for "chrome".
const FILE_AFTER: u32 = 30;
/// Files of one name shown at most.
const SAME_NAME: usize = 2;

/// How well `name` answers `query`, lower being better; `None`: not at all.
pub fn score(name: &str, query: &str) -> Option<u32> {
    let query_trim = query.trim();
    if query_trim.is_empty() {
        return None;
    }
    let exact_same = name.to_lowercase() == query_trim.to_lowercase();
    let (name, query) = (fold(name), fold(query_trim));
    if query.is_empty() {
        return None;
    }
    if name == query {
        return Some(if exact_same { 0 } else { 1 });
    }
    if name.starts_with(&query) {
        return Some(10);
    }
    let words: Vec<&str> = name.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let asked: Vec<&str> = query.split_whitespace().collect();
    if asked.iter().all(|q| words.iter().any(|w| w.starts_with(q))) {
        return Some(20);
    }
    let initials: String = words.iter().filter_map(|w| w.chars().next()).collect();
    if query.chars().count() > 1 && initials.starts_with(&query) {
        return Some(30);
    }
    // One or two letters inside a word match nearly everything.
    (query.chars().count() > 2 && asked.iter().all(|q| name.contains(q))).then_some(50)
}

/// A path's last part, and the folder it is in.
pub fn split_path(path: &str) -> (&str, &str) {
    path.rsplit_once('\\').map_or((path, ""), |(dir, name)| (name, dir))
}

/// A folder with its middle left out: the drive and the last two names.
fn short_folder(dir: &str) -> String {
    let parts: Vec<&str> = dir.split('\\').collect();
    match parts.as_slice() {
        [drive, _, .., a, b] => format!("{drive}\\…\\{a}\\{b}"),
        _ => dir.to_string(),
    }
}

/// Common requests in the UI language. Use exact phrases so a short
/// fragment does not crowd apps or files out of the list.
fn local_page(lang: Lang, query: &str) -> Option<&'static str> {
    if lang == Lang::En {
        return None;
    }
    let q = if lang == Lang::Tr { fold(query) } else { query.trim().to_lowercase() };
    match (lang, q.as_str()) {
        (Lang::ZhCn, "卸载软件") => Some("Installed apps"),
        (Lang::ZhCn, "分辨率") => Some("Display"),
        (Lang::ZhCn, "深色模式") => Some("Colors"),
        (Lang::ZhCn, "壁纸") => Some("Background"),
        (Lang::ZhCn, "音频输出") => Some("Sound"),
        (Lang::ZhCn, "无线网络") => Some("Wi-Fi"),
        (Lang::ZhCn, "节电模式") => Some("Power and battery"),
        (Lang::ZhCn, "字号") => Some("Text size"),
        (Lang::ZhCn, "时区") => Some("Date and time"),
        (Lang::Vi, "gỡ ứng dụng") => Some("Installed apps"),
        (Lang::Vi, "độ phân giải") => Some("Display"),
        (Lang::Vi, "chế độ tối") => Some("Colors"),
        (Lang::Vi, "hình nền máy tính") => Some("Background"),
        (Lang::Vi, "đầu ra âm thanh") => Some("Sound"),
        (Lang::Vi, "mạng không dây") => Some("Wi-Fi"),
        (Lang::Vi, "tiết kiệm pin") => Some("Power and battery"),
        (Lang::Vi, "cỡ chữ") => Some("Text size"),
        (Lang::Vi, "múi giờ") => Some("Date and time"),
        (Lang::Ru, "удалить программу") => Some("Installed apps"),
        (Lang::Ru, "разрешение экрана") => Some("Display"),
        (Lang::Ru, "тёмная тема") => Some("Colors"),
        (Lang::Ru, "обои") => Some("Background"),
        (Lang::Ru, "вывод звука") => Some("Sound"),
        (Lang::Ru, "беспроводная сеть") => Some("Wi-Fi"),
        (Lang::Ru, "экономия заряда") => Some("Power and battery"),
        (Lang::Ru, "размер шрифта") => Some("Text size"),
        (Lang::Ru, "часовой пояс") => Some("Date and time"),
        (Lang::Ko, "프로그램 제거") => Some("Installed apps"),
        (Lang::Ko, "해상도") => Some("Display"),
        (Lang::Ko, "다크 모드") => Some("Colors"),
        (Lang::Ko, "바탕 화면 배경") => Some("Background"),
        (Lang::Ko, "오디오 출력") => Some("Sound"),
        (Lang::Ko, "무선 네트워크") => Some("Wi-Fi"),
        (Lang::Ko, "배터리 절약") => Some("Power and battery"),
        (Lang::Ko, "글자 크기") => Some("Text size"),
        (Lang::Ko, "시간대") => Some("Date and time"),
        (Lang::Ja, "アンインストール") => Some("Installed apps"),
        (Lang::Ja, "解像度") => Some("Display"),
        (Lang::Ja, "ダークモード") => Some("Colors"),
        (Lang::Ja, "壁紙") => Some("Background"),
        (Lang::Ja, "音声出力") => Some("Sound"),
        (Lang::Ja, "無線lan") => Some("Wi-Fi"),
        (Lang::Ja, "バッテリー節約") => Some("Power and battery"),
        (Lang::Ja, "文字サイズ") => Some("Text size"),
        (Lang::Ja, "タイムゾーン") => Some("Date and time"),
        (Lang::Hi, "ऐप हटाएँ") => Some("Installed apps"),
        (Lang::Hi, "स्क्रीन रिज़ॉल्यूशन") => Some("Display"),
        (Lang::Hi, "डार्क मोड") => Some("Colors"),
        (Lang::Hi, "वॉलपेपर") => Some("Background"),
        (Lang::Hi, "ऑडियो आउटपुट") => Some("Sound"),
        (Lang::Hi, "वाईफाई") => Some("Wi-Fi"),
        (Lang::Hi, "बैटरी सेवर") => Some("Power and battery"),
        (Lang::Hi, "फ़ॉन्ट का आकार") => Some("Text size"),
        (Lang::Hi, "समय क्षेत्र") => Some("Date and time"),
        (Lang::PtBr, "desinstalar programa") => Some("Installed apps"),
        (Lang::PtBr, "resolução") => Some("Display"),
        (Lang::PtBr, "modo escuro") => Some("Colors"),
        (Lang::PtBr, "papel de parede") => Some("Background"),
        (Lang::PtBr, "saída de áudio") => Some("Sound"),
        (Lang::PtBr, "rede sem fio") => Some("Wi-Fi"),
        (Lang::PtBr, "economia de bateria") => Some("Power and battery"),
        (Lang::PtBr, "tamanho da fonte") => Some("Text size"),
        (Lang::PtBr, "fuso horário") => Some("Date and time"),
        (Lang::Es, "desinstalar programa") => Some("Installed apps"),
        (Lang::Es, "resolución") => Some("Display"),
        (Lang::Es, "modo oscuro") => Some("Colors"),
        (Lang::Es, "fondo de pantalla") => Some("Background"),
        (Lang::Es, "salida de audio") => Some("Sound"),
        (Lang::Es, "red inalámbrica") => Some("Wi-Fi"),
        (Lang::Es, "ahorro de batería") => Some("Power and battery"),
        (Lang::Es, "tamaño de letra") => Some("Text size"),
        (Lang::Es, "zona horaria") => Some("Date and time"),
        (Lang::Fr, "désinstaller une application") => Some("Installed apps"),
        (Lang::Fr, "résolution") => Some("Display"),
        (Lang::Fr, "mode sombre") => Some("Colors"),
        (Lang::Fr, "fond d’écran" | "fond d'écran") => Some("Background"),
        (Lang::Fr, "sortie audio") => Some("Sound"),
        (Lang::Fr, "réseau sans fil") => Some("Wi-Fi"),
        (Lang::Fr, "économiseur de batterie") => Some("Power and battery"),
        (Lang::Fr, "taille de police") => Some("Text size"),
        (Lang::Fr, "fuseau horaire") => Some("Date and time"),
        (Lang::De, "programm deinstallieren") => Some("Installed apps"),
        (Lang::De, "auflösung") => Some("Display"),
        (Lang::De, "dunkler modus") => Some("Colors"),
        (Lang::De, "hintergrundbild") => Some("Background"),
        (Lang::De, "audioausgabe") => Some("Sound"),
        (Lang::De, "funknetz") => Some("Wi-Fi"),
        (Lang::De, "energiesparmodus") => Some("Power and battery"),
        (Lang::De, "schriftgröße") => Some("Text size"),
        (Lang::De, "zeitzone") => Some("Date and time"),
        (Lang::Tr, "program kaldir") => Some("Installed apps"),
        (Lang::Tr, "ekran cozunurlugu") => Some("Display"),
        (Lang::Tr, "koyu mod") => Some("Colors"),
        (Lang::Tr, "duvar kagidi") => Some("Background"),
        (Lang::Tr, "ses cikisi") => Some("Sound"),
        (Lang::Tr, "kablosuz ag") => Some("Wi-Fi"),
        (Lang::Tr, "pil tasarrufu") => Some("Power and battery"),
        (Lang::Tr, "yazi boyutu") => Some("Text size"),
        (Lang::Tr, "saat dilimi") => Some("Date and time"),
        _ => None,
    }
}

/// The results for `query`, the best first. `files` are paths that already
/// match, the newest first.
pub fn rank(apps: &[AppItem], files: &[String], query: &str) -> Vec<Found> {
    rank_all_in(apps, files, query, None, &commands::CommandState::default(), &[], &[], snippets::local_now(), crate::i18n::current())
}

/// Like `rank`, including background path suggestions and live command state.
pub fn rank_with(
    apps: &[AppItem],
    files: &[String],
    query: &str,
    path: Option<&pathopen::PathListing>,
    state: &commands::CommandState,
) -> Vec<Found> {
    rank_all_in(apps, files, query, path, state, &[], &[], snippets::local_now(), crate::i18n::current())
}

/// Like `rank_with`, including cached snippets, workspace profiles and local time.
#[allow(clippy::too_many_arguments)]
pub fn rank_all(
    apps: &[AppItem],
    files: &[String],
    query: &str,
    path: Option<&pathopen::PathListing>,
    state: &commands::CommandState,
    user_snippets: &[snippets::Snippet],
    user_profiles: &[profiles::Profile],
    now: snippets::LocalDateTime,
) -> Vec<Found> {
    rank_all_in(apps, files, query, path, state, user_snippets, user_profiles, now, crate::i18n::current())
}

#[cfg(test)]
fn rank_in(apps: &[AppItem], files: &[String], query: &str, lang: Lang) -> Vec<Found> {
    rank_all_in(apps, files, query, None, &commands::CommandState::default(), &[], &[], snippets::local_now(), lang)
}

fn path_rows(pq: &pathopen::PathQuery, listing: Option<&pathopen::PathListing>) -> Vec<Found> {
    if pq.is_network {
        return vec![Found { name: pq.path.clone(), detail: tr("Network path").into(), target: Target::File(pq.path.clone()) }];
    }
    let Some(listing) = listing else { return Vec::new() };
    let mut out = Vec::new();
    if let Some(is_dir) = listing.direct {
        let detail = if is_dir { tr("Folder") } else { tr("File") };
        out.push(Found { name: pq.path.clone(), detail: detail.into(), target: Target::File(pq.path.clone()) });
    }
    for entry in listing.entries.iter().take(pathopen::MAX_SUGGESTIONS) {
        let name = if entry.is_dir { format!("{}\\", entry.name) } else { entry.name.clone() };
        let detail = if entry.is_dir { tr("Folder") } else { tr("File") };
        out.push(Found { name, detail: detail.into(), target: Target::File(entry.path.clone()) });
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn rank_all_in(
    apps: &[AppItem],
    files: &[String],
    query: &str,
    path: Option<&pathopen::PathListing>,
    state: &commands::CommandState,
    user_snippets: &[snippets::Snippet],
    user_profiles: &[profiles::Profile],
    now: snippets::LocalDateTime,
    lang: Lang,
) -> Vec<Found> {
    let query = query.trim();
    if query.is_empty() {
        return Vec::new();
    }
    if let Some(snip_rows) = snippets::rows(query, user_snippets, now) {
        return snip_rows;
    }
    if let Some(pq) = pathopen::parse(query) {
        return path_rows(&pq, path);
    }
    let prof_query = profiles::parse_query(query);
    let prof_rows = profiles::rows(query, user_profiles, apps);
    if matches!(prof_query, Some(profiles::ProfileQuery::Create(_) | profiles::ProfileQuery::AddItem { .. })) {
        return prof_rows;
    }
    let of_apps = apps.iter().filter_map(|a| {
        let s = score(&a.name, query)?;
        Some((s, Found { name: a.name.clone(), detail: k!("App").into(), target: Target::App(a.id.clone()) }))
    });
    let local = local_page(lang, query);
    let of_pages = PAGES.iter().filter_map(|p| {
        // What it is also called counts a little less than its name.
        // Its name in the language shown, or in English.
        let named = score(tr(p.name), query).into_iter().chain(score(p.name, query)).min();
        let alias = if local == Some(p.name) { Some(5) } else { None };
        let s = named.into_iter().chain(alias).min()
            .or_else(|| p.also.split(',').filter_map(|w| score(w, query)).min().map(|s| s + 5))?;
        Some((s + PAGE_AFTER, Found { name: p.name.into(), detail: k!("Settings").into(), target: Target::Page(p.address) }))
    });
    let mut seen: HashMap<String, usize> = HashMap::new();
    let of_files = files.iter().filter_map(|path| {
        let (name, dir) = split_path(path);
        let times = seen.entry(name.to_lowercase()).or_default();
        *times += 1;
        // A file's whole name is no better than the start of an app's.
        let s = score(name, query).unwrap_or(40).max(10);
        (*times <= SAME_NAME).then(|| (s + FILE_AFTER, Found { name: name.into(), detail: short_folder(dir), target: Target::File(path.clone()) }))
    });
    let link = url::detect(query).map(|addr| Found { name: trf("Open {}", &[&addr]), detail: k!("Link").into(), target: Target::Link(addr) });
    let answer = calc::eval(query).map(|v| Found { name: format!("= {}", calc::shown(v)), detail: k!("Copy").into(), target: Target::Answer(calc::shown(v)) });
    let cmds = commands::rows(query, state);
    // Commands sit after strong app/settings matches (exact, prefix, or word start)
    // and ahead of weak substring matches, files, and web search so commands are never
    // pushed past MOST by incidental substring hits.
    let body: Vec<Found> = if cmds.is_empty() {
        let mut all: Vec<(u32, Found)> = of_apps.chain(of_pages).chain(of_files).collect();
        // Equals keep their order (files: the newest first).
        all.sort_by_key(|(s, _)| *s);
        all.into_iter().map(|(_, f)| f).take(MOST).collect()
    } else {
        const STRONG_CUTOFF: u32 = 20 + PAGE_AFTER;
        let (mut ahead, mut weak): (Vec<(u32, Found)>, Vec<(u32, Found)>) =
            of_apps.chain(of_pages).partition(|(s, _)| *s <= STRONG_CUTOFF);
        ahead.sort_by_key(|(s, _)| *s);
        weak.extend(of_files);
        weak.sort_by_key(|(s, _)| *s);
        ahead
            .into_iter()
            .map(|(_, f)| f)
            .chain(cmds)
            .chain(weak.into_iter().map(|(_, f)| f))
            .take(MOST)
            .collect()
    };
    let web = Found { name: trf("Search the web for “{}”", &[&query]), detail: String::new(), target: Target::Web(query.into()) };
    prof_rows.into_iter().chain(link).chain(answer).chain(body).chain([web]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str) -> AppItem {
        AppItem { name: name.into(), id: format!("id-{name}") }
    }

    #[test]
    fn the_closer_the_name_the_better_the_score() {
        let s = |q| score("Visual Studio Code", q);
        assert_eq!(s("visual studio code"), Some(0));
        assert!(s("vis") < s("code") && s("code") < s("vsc") && s("vsc") < s("udio"));
        assert!(s("stu co").is_some());
        assert_eq!((s("xyz"), s(""), s("  ")), (None, None, None));
        // Two letters somewhere inside are no match.
        assert_eq!(s("di"), None);
    }

    #[test]
    fn a_sum_is_answered_first_and_words_are_not() {
        let r = rank(&[app("Calculator")], &[], "6*7");
        assert_eq!((r[0].name.as_str(), &r[0].target), ("= 42", &Target::Answer("42".into())));
        assert!(rank(&[app("Calculator")], &[], "calc").iter().all(|f| !matches!(f.target, Target::Answer(_))));
    }

    #[test]
    fn letters_beyond_english_match_too() {
        assert_eq!(score("Éditeur", "éd"), Some(10));
        assert_eq!(score("ক্যালকুলেটর", "ক্যাল"), Some(10));
    }

    #[test]
    fn an_app_stands_before_a_file_of_the_same_name_and_the_web_is_last() {
        let files = ["D:\\a\\notes.txt".to_string(), "D:\\b\\Notepad guide.pdf".to_string()];
        let r = rank(&[app("Paint"), app("Notepad")], &files, "note");
        let kinds: Vec<&str> = r.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(kinds, ["Notepad", "notes.txt", "Notepad guide.pdf", "Search the web for “note”"]);
        assert_eq!(r[1].detail, "D:\\a");
    }

    #[test]
    fn files_of_one_name_dont_push_out_the_settings_page() {
        let files: Vec<String> = (0..20).map(|i| format!("D:\\{i}\\Bluetooth")).collect();
        let r = rank(&[], &files, "bluetooth");
        assert_eq!(r[0].target, Target::Page("ms-settings:bluetooth"));
        assert_eq!(r.iter().filter(|f| f.name == "Bluetooth").count(), 2);
    }

    #[test]
    fn many_files_starting_with_the_query_dont_push_out_an_app_named_by_a_later_word() {
        // "chrome" is Google Chrome's second word, while the files start with it.
        let files: Vec<String> = (0..30).map(|i| format!("C:\\game\\states\\chrome_coral_{i}.json5")).collect();
        let r = rank(&[app("Google Chrome")], &files, "chrome");
        assert_eq!(r[0].target, Target::App("id-Google Chrome".into()));
        assert!(matches!(r.last().map(|f| &f.target), Some(Target::Web(_))));
    }

    #[test]
    fn long_folders_keep_their_ends() {
        assert_eq!(short_folder("D:\\a"), "D:\\a");
        assert_eq!(short_folder("D:\\a\\b"), "D:\\a\\b");
        assert_eq!(short_folder("D:\\a\\b\\c\\d"), "D:\\…\\c\\d");
    }

    #[test]
    fn settings_pages_are_found_by_what_people_call_them() {
        let first = |q: &str| rank(&[], &[], q)[0].target.clone();
        assert_eq!(first("bluetooth"), Target::Page("ms-settings:bluetooth"));
        assert_eq!(first("wifi"), Target::Page("ms-settings:network-wifi"));
        assert_eq!(first("uninstall"), Target::Page("ms-settings:appsfeatures"));
        assert_eq!(first("microphone"), Target::Page(crate::taskbar::tray::MIC_SETTINGS));
    }

    #[test]
    fn nothing_typed_finds_nothing_and_long_lists_are_cut() {
        assert!(rank(&[app("Paint")], &[], " ").is_empty());
        let many: Vec<AppItem> = (0..40).map(|i| app(&format!("Paint {i}"))).collect();
        assert_eq!(rank(&many, &[], "paint").len(), MOST + 1);
    }

    #[test]
    fn a_path_splits_into_name_and_folder() {
        assert_eq!(split_path("C:\\a\\b.txt"), ("b.txt", "C:\\a"));
        assert_eq!(split_path("b.txt"), ("b.txt", ""));
    }

    #[test]
    fn tr_phrases_open_the_expected_settings_pages() {
        let page = |q| rank_in(&[], &[], q, Lang::Tr)[0].target.clone();
        assert_eq!(page("program kaldır"), Target::Page("ms-settings:appsfeatures"));
        assert_eq!(page("ekran çözünürlüğü"), Target::Page("ms-settings:display"));
        assert_eq!(page("saat dilimi"), Target::Page("ms-settings:dateandtime"));
    }

    #[test]
    fn de_phrases_open_the_expected_settings_pages() {
        let page = |q| rank_in(&[], &[], q, Lang::De)[0].target.clone();
        assert_eq!(page("programm deinstallieren"), Target::Page("ms-settings:appsfeatures"));
        assert_eq!(page("auflösung"), Target::Page("ms-settings:display"));
        assert_eq!(page("zeitzone"), Target::Page("ms-settings:dateandtime"));
    }

    #[test]
    fn fr_phrases_open_the_expected_settings_pages() {
        let page = |q| rank_in(&[], &[], q, Lang::Fr)[0].target.clone();
        assert_eq!(page("désinstaller une application"), Target::Page("ms-settings:appsfeatures"));
        assert_eq!(page("résolution"), Target::Page("ms-settings:display"));
        assert_eq!(page("fuseau horaire"), Target::Page("ms-settings:dateandtime"));
    }

    #[test]
    fn es_phrases_open_the_expected_settings_pages() {
        let page = |q| rank_in(&[], &[], q, Lang::Es)[0].target.clone();
        assert_eq!(page("desinstalar programa"), Target::Page("ms-settings:appsfeatures"));
        assert_eq!(page("resolución"), Target::Page("ms-settings:display"));
        assert_eq!(page("zona horaria"), Target::Page("ms-settings:dateandtime"));
    }

    #[test]
    fn ptbr_phrases_open_the_expected_settings_pages() {
        let page = |q| rank_in(&[], &[], q, Lang::PtBr)[0].target.clone();
        assert_eq!(page("desinstalar programa"), Target::Page("ms-settings:appsfeatures"));
        assert_eq!(page("resolução"), Target::Page("ms-settings:display"));
        assert_eq!(page("fuso horário"), Target::Page("ms-settings:dateandtime"));
    }

    #[test]
    fn hi_phrases_open_the_expected_settings_pages() {
        let page = |q| rank_in(&[], &[], q, Lang::Hi)[0].target.clone();
        assert_eq!(page("ऐप हटाएँ"), Target::Page("ms-settings:appsfeatures"));
        assert_eq!(page("स्क्रीन रिज़ॉल्यूशन"), Target::Page("ms-settings:display"));
        assert_eq!(page("समय क्षेत्र"), Target::Page("ms-settings:dateandtime"));
    }

    #[test]
    fn ja_phrases_open_the_expected_settings_pages() {
        let page = |q| rank_in(&[], &[], q, Lang::Ja)[0].target.clone();
        assert_eq!(page("アンインストール"), Target::Page("ms-settings:appsfeatures"));
        assert_eq!(page("解像度"), Target::Page("ms-settings:display"));
        assert_eq!(page("タイムゾーン"), Target::Page("ms-settings:dateandtime"));
    }

    #[test]
    fn ko_phrases_open_the_expected_settings_pages() {
        let page = |q| rank_in(&[], &[], q, Lang::Ko)[0].target.clone();
        assert_eq!(page("프로그램 제거"), Target::Page("ms-settings:appsfeatures"));
        assert_eq!(page("해상도"), Target::Page("ms-settings:display"));
        assert_eq!(page("시간대"), Target::Page("ms-settings:dateandtime"));
    }

    #[test]
    fn ru_phrases_open_the_expected_settings_pages() {
        let page = |q| rank_in(&[], &[], q, Lang::Ru)[0].target.clone();
        assert_eq!(page("удалить программу"), Target::Page("ms-settings:appsfeatures"));
        assert_eq!(page("разрешение экрана"), Target::Page("ms-settings:display"));
        assert_eq!(page("часовой пояс"), Target::Page("ms-settings:dateandtime"));
    }

    #[test]
    fn vi_phrases_open_the_expected_settings_pages() {
        let page = |q| rank_in(&[], &[], q, Lang::Vi)[0].target.clone();
        assert_eq!(page("gỡ ứng dụng"), Target::Page("ms-settings:appsfeatures"));
        assert_eq!(page("độ phân giải"), Target::Page("ms-settings:display"));
        assert_eq!(page("múi giờ"), Target::Page("ms-settings:dateandtime"));
    }

    #[test]
    fn zhcn_phrases_open_the_expected_settings_pages() {
        let page = |q| rank_in(&[], &[], q, Lang::ZhCn)[0].target.clone();
        assert_eq!(page("卸载软件"), Target::Page("ms-settings:appsfeatures"));
        assert_eq!(page("分辨率"), Target::Page("ms-settings:display"));
        assert_eq!(page("时区"), Target::Page("ms-settings:dateandtime"));
    }

    #[test]
    fn an_exact_app_match_stays_ahead_of_a_local_settings_alias() {
        let r = rank_in(&[app("Koyu Mod")], &[], "  KOYU MOD ", Lang::Tr);
        assert!(matches!(r[0].target, Target::App(_)));
        assert_eq!(r[1].target, Target::Page("ms-settings:colors"));
        assert_eq!(r.last().unwrap().target, Target::Web("KOYU MOD".into()));
        assert_eq!(local_page(Lang::En, "koyu mod"), None);
        assert_eq!(local_page(Lang::Tr, "koyu"), None);
        assert_eq!(local_page(Lang::Tr, "SAAT DİLİMİ"), Some("Date and time"));
        assert_eq!(local_page(Lang::Fr, "fond d'écran"), Some("Background"));
    }

    #[test]
    fn a_web_link_comes_first_while_file_names_and_numbers_are_not_links() {
        let r = rank(&[], &[], "github.com");
        assert_eq!(r[0].target, Target::Link("https://github.com".into()));
        assert_eq!(r[0].name, "Open https://github.com");
        assert_eq!(r[0].detail, "Link");
        assert_eq!(r.last().unwrap().target, Target::Web("github.com".into()));

        for non_link in ["main.rs", "notes.md", "1.5"] {
            assert!(rank(&[], &[], non_link).iter().all(|f| !matches!(f.target, Target::Link(_))), "{non_link}");
        }
    }

    #[test]
    fn a_recognised_path_omits_the_web_search_row_and_lists_entries() {
        let listing = pathopen::PathListing {
            direct: Some(true),
            entries: vec![
                pathopen::PathEntry { path: r"C:\Users\Public\Desktop".into(), name: "Desktop".into(), is_dir: true },
                pathopen::PathEntry { path: r"C:\Users\Public\readme.txt".into(), name: "readme.txt".into(), is_dir: false },
            ],
        };
        let r = rank_with(&[], &[], r"C:\Users\Public\", Some(&listing), &commands::CommandState::default());
        assert_eq!(r.len(), 3);
        assert_eq!(r[0].target, Target::File(r"C:\Users\Public\".into()));
        assert_eq!(r[0].detail, "Folder");
        assert_eq!((r[1].name.as_str(), r[1].detail.as_str()), ("Desktop\\", "Folder"));
        assert_eq!((r[2].name.as_str(), r[2].detail.as_str()), ("readme.txt", "File"));
        assert!(r.iter().all(|f| !matches!(f.target, Target::Web(_))));

        let net = rank_with(&[], &[], r"\\server\share", None, &commands::CommandState::default());
        assert_eq!(net.len(), 1);
        assert_eq!((net[0].detail.as_str(), &net[0].target), ("Network path", &Target::File(r"\\server\share".into())));
    }

    #[test]
    fn at_most_eight_completions_follow_the_typed_path() {
        let entries: Vec<_> = (0..12).map(|i| pathopen::PathEntry { path: format!(r"D:\Demo\f{i:02}"), name: format!("f{i:02}"), is_dir: false }).collect();
        let listing = pathopen::PathListing { direct: None, entries };
        let r = rank_with(&[], &[], r"D:\Demo\f", Some(&listing), &commands::CommandState::default());
        assert_eq!(r.len(), pathopen::MAX_SUGGESTIONS);
        // Until the listing has come, a local path shows nothing (and no web row).
        assert!(rank_with(&[], &[], r"D:\Demo\f", None, &commands::CommandState::default()).is_empty());
        // A link is never shown for a path, and a path never for a link.
        assert!(r.iter().all(|f| !matches!(f.target, Target::Link(_) | Target::Web(_))));
        assert!(rank(&[], &[], "github.com").iter().all(|f| !matches!(f.target, Target::File(_))));
    }

    #[test]
    fn a_link_stays_ahead_of_apps_and_the_web_row_stays_last() {
        let r = rank(&[app("Github Desktop")], &[], "github.com");
        assert!(matches!(r[0].target, Target::Link(_)));
        assert!(matches!(r.last().unwrap().target, Target::Web(_)));
        let r = rank(&[], &[], "localhost:3000");
        assert_eq!(r[0].target, Target::Link("http://localhost:3000".into()));
        let r = rank(&[], &[], "192.168.1.10:8080");
        assert_eq!(r[0].target, Target::Link("http://192.168.1.10:8080".into()));
    }

    #[test]
    fn a_focus_command_never_pushes_an_app_with_that_name_off_the_top() {
        let state = commands::CommandState { timer: Some((25, 5)), ..commands::CommandState::default() };
        // (Windows' own "Focus" settings page may also sit ahead of the command.)
        let at = |r: &[Found], pred: &dyn Fn(&Target) -> bool| r.iter().position(|f| pred(&f.target));
        let is_timer = |t: &Target| matches!(t, Target::Command(commands::Command::StartTimer { .. }));
        let r = rank_with(&[app("Focusrite Control"), app("Breeze Player")], &[], "focus", None, &state);
        let (a, c) = (at(&r, &|t| *t == Target::App("id-Focusrite Control".into())), at(&r, &is_timer));
        assert!(a.is_some() && c.is_some() && a < c, "{r:?}");
        let r = rank_with(&[app("Breeze Player")], &[], "bre", None, &state);
        let (a, c) = (at(&r, &|t| *t == Target::App("id-Breeze Player".into())), at(&r, &is_timer));
        assert!(a.is_some() && c.is_some() && a < c, "{r:?}");
    }

    #[test]
    fn commands_appear_ahead_of_apps_and_web_search() {
        let state = commands::CommandState {
            audio: commands::AudioState::Ready(50, false),
            brightness: Some(70),
            light_theme: Some(true),
            ..commands::CommandState::default()
        };
        let r = rank_with(&[app("Settings")], &[], "ses 40", None, &state);
        assert_eq!(r[0].target, Target::Command(commands::Command::SetVolume(40)));
        assert_eq!(r.last().unwrap().target, Target::Web("ses 40".into()));

        let r = rank_with(&[], &[], "karanlık", None, &state);
        assert_eq!(r[0].target, Target::Command(commands::Command::SetTheme { light: false }));

        let r = rank_with(&[], &[], "not deneme", None, &state);
        assert_eq!(r[0].target, Target::Command(commands::Command::AddNote("deneme".into())));

        let r = rank_with(&[], &[], "yap deneme", None, &state);
        assert_eq!(r[0].target, Target::Command(commands::Command::AddTodo("deneme".into())));
    }

    #[test]
    fn commands_sit_behind_matching_apps_and_settings_and_ahead_of_files() {
        let state = commands::CommandState {
            audio: commands::AudioState::Ready(50, false),
            brightness: Some(70),
            light_theme: Some(true),
            ..commands::CommandState::default()
        };
        let files = [r"D:\docs\not defteri.txt".to_string()];
        let r = rank_with(&[app("Not Defteri")], &files, "not defteri", None, &state);
        assert_eq!(r[0].target, Target::App("id-Not Defteri".into()));
        assert_eq!(r[1].target, Target::Command(commands::Command::AddNote("defteri".into())));
        assert_eq!(r[2].target, Target::File(r"D:\docs\not defteri.txt".into()));
        assert_eq!(r[3].target, Target::Web("not defteri".into()));

        // A matching settings page also stays ahead of the command, while files follow it.
        let r = rank_with(&[], &[r"D:\audio\sound.wav".to_string()], "sound", None, &state);
        assert_eq!(r[0].target, Target::Page("ms-settings:sound"));
        let cmd_at = r.iter().position(|f| matches!(f.target, Target::Command(commands::Command::ToggleMute))).unwrap();
        let file_at = r.iter().position(|f| matches!(f.target, Target::File(_))).unwrap();
        assert!(cmd_at > 0 && cmd_at < file_at);

        // With no matching app or page, the command stands first.
        let r = rank_with(&[app("Not Defteri")], &[], "karanlık", None, &state);
        assert_eq!(r[0].target, Target::Command(commands::Command::SetTheme { light: false }));

        // Two-letter prefixes never surface commands.
        let r = rank_with(&[], &[], "ko", None, &state);
        assert!(r.iter().all(|f| !matches!(f.target, Target::Command(_))));
    }

    #[test]
    fn snippets_and_profiles_rank_without_polluting_each_other() {
        let now = snippets::LocalDateTime { year: 2026, month: 12, day: 16, hour: 10, minute: 15 };
        let user_snips = vec![snippets::Snippet { key: ";imza".into(), text: "Saygılarımla,\nAli".into() }];
        let user_profs = vec![profiles::Profile {
            name: "Kodlama".into(),
            items: vec![profiles::ProfileItem { target: "https://github.com".into(), label: String::new(), layout: None }],
        }];
        let apps = [app("Terminal")];

        // `;` queries return only snippet rows and never a web search row.
        // (";im" would also find ";time", which contains "im".)
        let r = rank_all(&apps, &[], ";imz", None, &commands::CommandState::default(), &user_snips, &user_profs, now);
        assert_eq!(r.iter().map(|f| f.name.clone()).collect::<Vec<_>>(), vec![";imza".to_string()]);
        assert_eq!(r[0].shown_detail(), "Saygılarımla, ⏎ Ali");
        assert!(r.iter().all(|f| !matches!(f.target, Target::Web(_))));

        // Profile list/filter sits ahead of web search.
        let r = rank_all(&apps, &[], "profil kod", None, &commands::CommandState::default(), &user_snips, &user_profs, now);
        assert_eq!(r[0].target, Target::Profile(profiles::ProfileAction::Launch("Kodlama".into())));
        assert_eq!(r[0].shown_detail(), "1 item");

        // Profile create and add omit web search rows.
        let r = rank_all(&apps, &[], "profil yeni iş", None, &commands::CommandState::default(), &user_snips, &user_profs, now);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].target, Target::Profile(profiles::ProfileAction::Create("iş".into())));

        let r = rank_all(&apps, &[], r"profil kodlama + C:\x", None, &commands::CommandState::default(), &user_snips, &user_profs, now);
        assert_eq!(r.len(), 1);
        assert!(matches!(r[0].target, Target::Profile(profiles::ProfileAction::AddItem { .. })));
    }

    #[test]
    fn window_commands_rank_after_apps_and_hide_without_a_target() {
        let state = commands::CommandState {
            window: Some(commands::WindowState {
                hwnd: 1,
                topmost: false,
                multi_monitor: true,
                keys: crate::config::WindowKeys::CtrlAlt,
            }),
            ..commands::CommandState::default()
        };
        let r = rank_with(&[app("Solitaire")], &[], "sol", None, &state);
        assert_eq!(r[0].target, Target::App("id-Solitaire".into()));
        // Settings pages that match ("sol" is in one's keywords) may sit between.
        assert!(r.iter().any(|f| f.target == Target::Command(commands::Command::Window(crate::window::arrange::Action::LeftHalf))));
        assert!(rank_with(&[app("Solitaire")], &[], "sol", None, &commands::CommandState::default()).iter().all(|f| !matches!(f.target, Target::Command(_))));
    }
}
