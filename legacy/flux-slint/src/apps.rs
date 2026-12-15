//! Başlat menüsündeki kısayolları ve Store (paketli) uygulamaları indeksler,
//! katmanlı arama yapar ve sık açılan uygulamaları öne çıkarır.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

pub struct AppEntry {
    pub name: String,
    /// Açılacak hedef: kısayol yolu ya da `shell:AppsFolder\<AUMID>`.
    pub target: String,
    /// Katlanmış (küçük harf, Türkçe → ASCII) ad, karakter karakter.
    folded: Box<[char]>,
    /// `folded` içinde kelime başlarının konumları.
    starts: Box<[u32]>,
}

impl AppEntry {
    pub fn new(name: &str, target: String) -> Self {
        let name = name.trim();
        let mut folded = Vec::with_capacity(name.len());
        let mut starts = Vec::new();
        let mut prev: Option<char> = None;
        for c in name.chars() {
            // Kelime başı: ayraçtan sonra ya da camelCase sınırında.
            let is_start = c.is_alphanumeric()
                && match prev {
                    None => true,
                    Some(p) => !p.is_alphanumeric() || (c.is_uppercase() && (p.is_lowercase() || p.is_numeric())),
                };
            let at = folded.len();
            folded.extend(fold_char(c));
            if is_start && folded.len() > at {
                starts.push(at as u32);
            }
            prev = Some(c);
        }
        AppEntry { name: name.to_string(), target, folded: folded.into(), starts: starts.into() }
    }

    fn key(&self) -> String {
        self.folded.iter().collect()
    }
}

/// Büyük/küçük harf ve Türkçe karakter farkını yok sayan biçim
/// ("sag yari" de "sağ yarı"yı, "isik" de "Işık"ı bulsun).
pub fn fold(s: &str) -> String {
    s.trim().chars().flat_map(fold_char).collect()
}

fn fold_char(c: char) -> impl Iterator<Item = char> {
    c.to_lowercase()
        // "İ".to_lowercase() = "i" + birleşik nokta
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

const SKIP_WORDS: &[&str] = &["uninstall", "kaldır", "readme", "help", "yardım", "documentation"];

fn skipped(name: &str) -> bool {
    let lower = name.to_lowercase();
    SKIP_WORDS.iter().any(|w| lower.contains(w))
}

/// Tam indeks: Başlat menüsü kısayolları + AppsFolder'daki diğer uygulamalar.
/// COM kullanır; arka plan iş parçacığında çağrılmalı.
pub fn build_index() -> Vec<AppEntry> {
    let mut seen = HashSet::new();
    let mut out = build_lnk_index_into(&mut seen);
    packaged_apps(&mut out, &mut seen);
    out
}

/// Yalnızca Başlat menüsü klasörlerindeki kısayollar (hızlı, COM yok).
pub fn build_lnk_index() -> Vec<AppEntry> {
    build_lnk_index_into(&mut HashSet::new())
}

fn build_lnk_index_into(seen: &mut HashSet<String>) -> Vec<AppEntry> {
    let mut roots = Vec::new();
    if let Ok(p) = std::env::var("ProgramData") {
        roots.push(PathBuf::from(p).join(r"Microsoft\Windows\Start Menu\Programs"));
    }
    if let Ok(p) = std::env::var("APPDATA") {
        roots.push(PathBuf::from(p).join(r"Microsoft\Windows\Start Menu\Programs"));
    }

    let mut out = Vec::new();
    for root in roots {
        walk(&root, 0, &mut |path| {
            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
            if !matches!(ext.as_str(), "lnk" | "url" | "appref-ms") {
                return;
            }
            let Some(name) = path.file_stem().and_then(|s| s.to_str()) else { return };
            if skipped(name) {
                return;
            }
            let e = AppEntry::new(name, path.to_string_lossy().into_owned());
            if !e.folded.is_empty() && seen.insert(e.key()) {
                out.push(e);
            }
        });
    }
    out
}

fn walk(dir: &Path, depth: usize, f: &mut impl FnMut(&Path)) {
    if depth > 6 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let p = e.path();
        match e.file_type() {
            Ok(t) if t.is_dir() => walk(&p, depth + 1, f),
            Ok(_) => f(&p),
            Err(_) => {}
        }
    }
}

/// Kabuğun "AppsFolder" klasöründeki (Başlat menüsünün tüm listesi) uygulamaları
/// ekler; aynı adlı bir kısayol zaten varsa onu korur. Hata olursa sessizce geçer.
fn packaged_apps(out: &mut Vec<AppEntry>, seen: &mut HashSet<String>) {
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
    // İş parçacığı başka kipte açılmışsa (RPC_E_CHANGED_MODE) yine de deneriz
    // ama kapatmayız.
    let inited = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    // COM nesneleri CoUninitialize'dan önce bırakılsın diye ayrı işlev.
    let _ = enum_apps_folder(out, seen);
    if inited {
        unsafe { CoUninitialize() };
    }
}

fn enum_apps_folder(out: &mut Vec<AppEntry>, seen: &mut HashSet<String>) -> windows::core::Result<()> {
    use windows::Win32::UI::Shell::{
        BHID_EnumItems, FOLDERID_AppsFolder, IEnumShellItems, IShellItem, KF_FLAG_DEFAULT, SHGetKnownFolderItem,
        SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING,
    };
    unsafe {
        let folder: IShellItem = SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)?;
        let items: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
        loop {
            let mut buf: [Option<IShellItem>; 32] = Default::default();
            let mut fetched = 0u32;
            items.Next(&mut buf, Some(&mut fetched))?;
            if fetched == 0 {
                break;
            }
            for item in buf.iter().take(fetched as usize).flatten() {
                let Some(name) = item.GetDisplayName(SIGDN_NORMALDISPLAY).ok().and_then(take_pwstr) else { continue };
                // Paketli uygulamalarda AUMID, masaüstü uygulamalarında yol benzeri bir ad.
                let Some(id) = item.GetDisplayName(SIGDN_PARENTRELATIVEPARSING).ok().and_then(take_pwstr) else {
                    continue;
                };
                if id.is_empty() || id.contains("://") || skipped(&name) {
                    continue;
                }
                let e = AppEntry::new(&name, format!("shell:AppsFolder\\{id}"));
                if !e.folded.is_empty() && seen.insert(e.key()) {
                    out.push(e);
                }
            }
        }
    }
    Ok(())
}

/// Kabuğun verdiği metni String'e çevirir ve belleğini bırakır.
fn take_pwstr(p: windows::core::PWSTR) -> Option<String> {
    use windows::Win32::System::Com::CoTaskMemFree;
    if p.is_null() {
        return None;
    }
    let s = unsafe { p.to_string() }.ok();
    unsafe { CoTaskMemFree(Some(p.0 as *const _)) };
    s.filter(|s| !s.trim().is_empty())
}

// ---------------------------------------------------------------------------
// Açılış sıklığı

const MAX_LAUNCHES: usize = 300;
const WEEK: u64 = 7 * 24 * 3600;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Stat {
    count: u32,
    last: u64,
}

/// Flux'tan açılan uygulamaların sayacı: `%APPDATA%\Flux\launches.tsv`,
/// satır başına `sayı<TAB>son_unix_saniye<TAB>hedef`.
#[derive(Default)]
pub struct Launches {
    map: HashMap<String, Stat>,
}

impl Launches {
    pub fn path() -> Option<PathBuf> {
        std::env::var_os("APPDATA").map(|p| PathBuf::from(p).join("Flux").join("launches.tsv"))
    }

    /// Dosya yoksa ya da bozuksa boş başlar.
    pub fn load() -> Self {
        Self::path()
            .and_then(|p| std::fs::read(p).ok())
            .map(|b| Self::parse(&String::from_utf8_lossy(&b)))
            .unwrap_or_default()
    }

    pub fn save(&self) -> std::io::Result<()> {
        let Some(path) = Self::path() else { return Ok(()) };
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("tsv.tmp");
        std::fs::write(&tmp, self.serialize())?;
        std::fs::rename(&tmp, &path)
    }

    /// Bozuk satırları atlar.
    pub fn parse(text: &str) -> Self {
        let mut map: HashMap<String, Stat> = HashMap::new();
        for line in text.lines() {
            let mut parts = line.trim_end_matches('\r').splitn(3, '\t');
            let (Some(c), Some(t), Some(key)) = (parts.next(), parts.next(), parts.next()) else { continue };
            let (Ok(count), Ok(last)) = (c.trim().parse::<u32>(), t.trim().parse::<u64>()) else { continue };
            if key.is_empty() || count == 0 {
                continue;
            }
            let s = map.entry(key.to_string()).or_insert(Stat { count: 0, last: 0 });
            s.count = s.count.max(count);
            s.last = s.last.max(last);
        }
        let mut l = Launches { map };
        l.trim();
        l
    }

    pub fn serialize(&self) -> String {
        let mut v: Vec<(&String, &Stat)> = self.map.iter().collect();
        v.sort_by(|a, b| b.1.count.cmp(&a.1.count).then(b.1.last.cmp(&a.1.last)).then(a.0.cmp(b.0)));
        let mut out = String::new();
        for (key, s) in v.into_iter().take(MAX_LAUNCHES) {
            out.push_str(&format!("{}\t{}\t{}\n", s.count, s.last, key));
        }
        out
    }

    pub fn record(&mut self, key: &str, now: u64) {
        if key.is_empty() || key.contains(['\t', '\n', '\r']) {
            return;
        }
        let s = self.map.entry(key.to_string()).or_insert(Stat { count: 0, last: 0 });
        s.count = s.count.saturating_add(1);
        s.last = now;
        self.trim();
    }

    #[cfg(test)]
    fn count(&self, key: &str) -> u32 {
        self.map.get(key).map_or(0, |s| s.count)
    }

    /// En az kullanılanları atarak sınırın altında tut.
    fn trim(&mut self) {
        while self.map.len() > MAX_LAUNCHES {
            let Some(k) = self
                .map
                .iter()
                .min_by(|a, b| a.1.count.cmp(&b.1.count).then(a.1.last.cmp(&b.1.last)))
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            self.map.remove(&k);
        }
    }

    /// (katman içi puan, bir katman yükselir mi)
    fn boost(&self, key: &str, now: u64) -> (f32, bool) {
        let Some(s) = self.map.get(key) else { return (0.0, false) };
        let mut b = (1.0 + s.count as f32).ln();
        let age = now.saturating_sub(s.last);
        if age < WEEK {
            b += 0.5 * (1.0 - age as f32 / WEEK as f32);
        }
        (b, s.count >= 3)
    }
}

pub fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

// ---------------------------------------------------------------------------
// Arama

/// Eşleşme katmanı; 0 = eşleşme yok.
fn tier(e: &AppEntry, q: &[char]) -> u8 {
    let n = &e.folded[..];
    if n == q {
        return 6;
    }
    if n.starts_with(q) {
        return 5;
    }
    if e.starts.iter().any(|&s| n[s as usize..].starts_with(q)) {
        return 4;
    }
    if q.len() < 2 {
        return 0;
    }
    if acronym(e, q) {
        return 3;
    }
    if n.len() >= q.len() && n.windows(q.len()).any(|w| w == q) {
        return 2;
    }
    if tight_fuzzy(e, q) {
        return 1;
    }
    0
}

/// Sorgu harfleri ardışık kelimelerin baş harfleri mi ("vsc" → Visual Studio Code)?
fn acronym(e: &AppEntry, q: &[char]) -> bool {
    if q.contains(&' ') || e.starts.len() < q.len() {
        return false;
    }
    (0..=e.starts.len() - q.len())
        .any(|i| q.iter().enumerate().all(|(k, c)| e.folded[e.starts[i + k] as usize] == *c))
}

/// Sıkı bulanık eşleşme: ilk harf bir kelime başında ve eşleşen aralık
/// sorgu uzunluğunun en fazla iki katı.
fn tight_fuzzy(e: &AppEntry, q: &[char]) -> bool {
    let n = &e.folded;
    let max = 2 * q.len();
    e.starts.iter().any(|&s| {
        let s = s as usize;
        if n[s] != q[0] {
            return false;
        }
        let end = n.len().min(s + max);
        let mut qi = 1;
        let mut j = s + 1;
        while qi < q.len() && j < end {
            if n[j] == q[qi] {
                qi += 1;
            }
            j += 1;
        }
        qi == q.len()
    })
}

/// En iyi `limit` eşleşmenin indekslerini döndürür.
pub fn search(index: &[AppEntry], query: &str, limit: usize, launches: &Launches) -> Vec<usize> {
    search_at(index, query, limit, launches, now_secs())
}

pub fn search_at(index: &[AppEntry], query: &str, limit: usize, launches: &Launches, now: u64) -> Vec<usize> {
    let q: Vec<char> = fold(query).chars().collect();
    if q.is_empty() {
        return Vec::new();
    }
    let mut scored: Vec<(u8, f32, usize)> = index
        .iter()
        .enumerate()
        .filter_map(|(i, e)| {
            let t = tier(e, &q);
            if t == 0 {
                return None;
            }
            let (b, lift) = launches.boost(&e.target, now);
            Some((t + lift as u8, b, i))
        })
        .collect();

    scored.sort_by(|a, b| {
        let (ea, eb) = (&index[a.2], &index[b.2]);
        b.0.cmp(&a.0)
            .then(b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal))
            .then(ea.folded.len().cmp(&eb.folded.len()))
            .then(ea.folded.cmp(&eb.folded))
    });
    scored.truncate(limit);
    scored.into_iter().map(|(_, _, i)| i).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn idx(names: &[&str]) -> Vec<AppEntry> {
        names.iter().map(|n| AppEntry::new(n, format!("C:\\x\\{n}.lnk"))).collect()
    }

    fn names(index: &[AppEntry], q: &str, l: &Launches) -> Vec<String> {
        search_at(index, q, 50, l, 1_000_000).into_iter().map(|i| index[i].name.clone()).collect()
    }

    fn t(name: &str, q: &str) -> u8 {
        let q: Vec<char> = fold(q).chars().collect();
        tier(&AppEntry::new(name, String::new()), &q)
    }

    #[test]
    fn tiers() {
        assert_eq!(t("Firefox", "firefox"), 6);
        assert_eq!(t("Google Chrome", "goo"), 5);
        assert_eq!(t("Google Chrome", "chr"), 4);
        assert_eq!(t("SharkX3Mouse", "mouse"), 4); // camelCase sınırı
        assert_eq!(t("my-tool_app.x", "app"), 4);
        assert_eq!(t("Visual Studio Code", "vsc"), 3);
        assert_eq!(t("Google Chrome", "gc"), 3);
        assert_eq!(t("Notepad", "tepa"), 2);
        assert_eq!(t("Character Map", "chr"), 1);
        assert_eq!(t("Notepad", "ntp"), 1);
        assert_eq!(t("Notepad", "xyz"), 0);
    }

    #[test]
    fn single_char_only_prefix_tiers() {
        assert_eq!(t("Notepad", "n"), 5);
        assert_eq!(t("Google Chrome", "c"), 4);
        assert_eq!(t("Notepad", "t"), 0);
        assert_eq!(t("X", "x"), 6);
    }

    #[test]
    fn loose_matches_excluded() {
        let l = Launches::default();
        let index = idx(&["System Configuration", "Security Configuration Management", "Steam Support Center", "Attack SharkX3Mouse"]);
        assert!(names(&index, "sonr", &l).is_empty());
        assert!(names(&index, "chr", &l).is_empty());
    }

    #[test]
    fn chrome_above_character_map() {
        let l = Launches::default();
        let index = idx(&["Character Map", "Attack SharkX3Mouse", "Google Chrome"]);
        assert_eq!(names(&index, "chr", &l), vec!["Google Chrome", "Character Map"]);
    }

    #[test]
    fn acronym_finds_vscode() {
        let l = Launches::default();
        let index = idx(&["Visual Studio Installer", "Visual Studio Code", "Notepad"]);
        assert_eq!(names(&index, "vsc", &l)[0], "Visual Studio Code");
    }

    #[test]
    fn turkish_folding() {
        let l = Launches::default();
        let index = idx(&["Hesap Makinesi", "Ayarlar", "Işık", "İstanbul Kart", "Görev Yöneticisi"]);
        assert_eq!(names(&index, "hesap", &l), vec!["Hesap Makinesi"]);
        assert_eq!(names(&index, "ayar", &l), vec!["Ayarlar"]);
        assert_eq!(names(&index, "isik", &l), vec!["Işık"]);
        assert_eq!(names(&index, "IŞIK", &l), vec!["Işık"]);
        assert_eq!(names(&index, "istanbul", &l), vec!["İstanbul Kart"]);
        assert_eq!(names(&index, "gorev", &l), vec!["Görev Yöneticisi"]);
        assert_eq!(fold("  Şeker ÇÖĞÜ İı "), "seker cogu ii");
    }

    #[test]
    fn order_within_tier_shorter_then_alpha() {
        let l = Launches::default();
        let index = idx(&["Notepad++", "Notes", "Notepad", "Note"]);
        assert_eq!(names(&index, "note", &l), vec!["Note", "Notes", "Notepad", "Notepad++"]);
    }

    #[test]
    fn frequency_reorders_within_tier() {
        let index = idx(&["Notepad", "Notepad++"]);
        let mut l = Launches::default();
        l.record(&index[1].target, 999_000);
        assert_eq!(names(&index, "notep", &l), vec!["Notepad++", "Notepad"]);
    }

    #[test]
    fn frequency_lifts_at_most_one_tier() {
        // "Code Runner" tier 5, "Visual Studio Code" tier 4, "Barcode" tier 2.
        let index = idx(&["Code Runner", "Visual Studio Code", "Barcode"]);
        let mut l = Launches::default();
        for _ in 0..2 {
            l.record(&index[1].target, 999_000);
            l.record(&index[2].target, 999_000);
        }
        // 2 açılış: katman değişmez.
        assert_eq!(names(&index, "code", &l), vec!["Code Runner", "Visual Studio Code", "Barcode"]);
        for _ in 0..50 {
            l.record(&index[1].target, 999_000);
            l.record(&index[2].target, 999_000);
        }
        // ≥3 açılış: bir katman yukarı. VS Code (4→5) Code Runner'ı geçer;
        // Barcode (2→3) en fazla 3'e çıkar, yine de sonda kalır.
        assert_eq!(names(&index, "code", &l), vec!["Visual Studio Code", "Code Runner", "Barcode"]);
    }

    #[test]
    fn launches_round_trip() {
        let mut l = Launches::default();
        l.record("C:\\a\\Chrome.lnk", 100);
        l.record("C:\\a\\Chrome.lnk", 200);
        l.record("shell:AppsFolder\\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App", 150);
        let text = l.serialize();
        assert_eq!(
            text,
            "2\t200\tC:\\a\\Chrome.lnk\n1\t150\tshell:AppsFolder\\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App\n"
        );
        let back = Launches::parse(&text);
        assert_eq!(back.map, l.map);
    }

    #[test]
    fn launches_corrupt_lines_tolerated() {
        let text = "garbage\n3\t100\tC:\\ok.lnk\r\nx\t1\tC:\\bad.lnk\n2\tyy\tC:\\bad2.lnk\n\n5\t1\t\n0\t5\tC:\\zero.lnk\n4\t50\tC:\\with\ttab.lnk\n";
        let l = Launches::parse(text);
        assert_eq!(l.count("C:\\ok.lnk"), 3);
        assert_eq!(l.count("C:\\with\ttab.lnk"), 4);
        assert_eq!(l.map.len(), 2);
        assert!(Launches::parse("\u{0}\u{1}\t\t\t").map.is_empty());
    }

    #[test]
    fn launches_capped() {
        let mut l = Launches::default();
        for i in 0..350u32 {
            l.map.insert(format!("k{i}"), Stat { count: i + 1, last: 0 });
        }
        let back = Launches::parse(&l.serialize());
        assert_eq!(back.map.len(), MAX_LAUNCHES);
        assert!(back.map.contains_key("k349") && !back.map.contains_key("k0"));
        l.record("new", 1);
        assert_eq!(l.map.len(), MAX_LAUNCHES);
    }

    #[test]
    fn timing_1000_entries_100_searches() {
        let words = ["Visual", "Studio", "Code", "Google", "Chrome", "Steam", "Support", "Center", "Hesap", "Makinesi", "Microsoft", "Edge", "Terminal", "Ayarlar"];
        let index: Vec<AppEntry> = (0..1000)
            .map(|i| {
                let name = format!("{} {} {} {i}", words[i % 14], words[(i * 7 + 3) % 14], words[(i * 3 + 5) % 14]);
                AppEntry::new(&name, format!("C:\\x\\{i}.lnk"))
            })
            .collect();
        let mut l = Launches::default();
        for i in 0..50 {
            l.record(&index[i * 13].target, 999_000);
        }
        let queries = ["c", "chr", "vsc", "hesap", "sonr", "steam sup", "code", "ayar", "mic edge", "zzzz"];
        let start = std::time::Instant::now();
        for k in 0..100 {
            let _ = search_at(&index, queries[k % queries.len()], 7, &l, 1_000_000);
        }
        let ms = start.elapsed().as_millis();
        assert!(ms < 500, "100 arama {ms} ms sürdü");
    }
}
