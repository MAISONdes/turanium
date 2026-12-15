//! Çalışma alanı profilleri: `%APPDATA%\Flux\profiller.txt` dosyasından okur,
//! komut çubuğundan bir grup uygulama/URL açar ve isteğe bağlı olarak
//! pencerelerini istenen konuma yaslar.
//!
//! Kaynak kuralı: dosya izleyici veya zamanlayıcı yok. Dosya yalnızca kullanıcı
//! `profil` / `profiller` yazdığında kontrol edilir; değiştirilme zamanı
//! değişmemişse bellekteki kopya kullanılır.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::winmgmt::Action;

const TEMPLATE: &str = "\
# Flux çalışma alanı profilleri (UTF-8)
# Köşeli parantez içinde bir profil adı yazarak bölüm başlatın.
# Bölümdeki her satır açılacak bir hedeftir: dosya yolu, URL veya shell:AppsFolder\\<kimlik>
# İsteğe bağlı pencere yerleşimi için satır sonuna | <yerleşim> ekleyin:
#   sol yarı, sağ yarı, üst yarı, alt yarı, sol üst, sağ üst, sol alt, sağ alt, büyüt, ortala
#
# Örnek:
# [kodlama]
# C:\\Program Files\\Microsoft VS Code\\Code.exe | sol yarı
# https://github.com | sağ yarı
";

/// Profil içindeki tek bir hedef satırı.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileTarget {
    pub target: String,
    pub layout: Option<Action>,
}

/// Adlandırılmış bir profil bölümü.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    pub name: String,
    pub folded_name: String,
    pub items: Vec<ProfileTarget>,
}

/// Kullanıcının yazdığı sorgudan çıkarılan profil komutu.
#[derive(Debug, PartialEq, Eq)]
pub enum ProfileQuery<'a> {
    All,
    Filter(&'a str),
}

#[derive(Default)]
pub struct Profiles {
    entries: Vec<Profile>,
    mtime: Option<SystemTime>,
    loaded: bool,
}

impl Profiles {
    /// Sorguyla eşleşen profilleri döndürür (`All` ise tümü).
    /// Dosya yoksa yalnızca açıklama satırlarıyla oluşturur.
    pub fn search(&mut self, query: &ProfileQuery<'_>, mut on_err: impl FnMut(&str)) -> Vec<Profile> {
        if let Err(e) = self.reload_if_needed() {
            on_err(&e);
        }
        match query {
            ProfileQuery::All => self.entries.clone(),
            ProfileQuery::Filter(term) => filter_profiles(&self.entries, term),
        }
    }

    /// Katlanmış ya da tam ada göre profil döndürür.
    pub fn find(&mut self, name: &str, mut on_err: impl FnMut(&str)) -> Option<Profile> {
        if let Err(e) = self.reload_if_needed() {
            on_err(&e);
        }
        let folded = crate::apps::fold(name);
        self.entries.iter().find(|p| p.folded_name == folded).cloned()
    }

    fn reload_if_needed(&mut self) -> Result<(), String> {
        let path = ensure_file()?;
        let mtime = std::fs::metadata(&path)
            .and_then(|m| m.modified())
            .map_err(|e| format!("profiller.txt bilgisi okunamadı: {e}"))?;
        if self.loaded && self.mtime == Some(mtime) {
            return Ok(());
        }
        let content = std::fs::read_to_string(&path)
            .map_err(|e| format!("profiller.txt okunamadı: {e}"))?;
        self.entries = parse(&content);
        self.mtime = Some(mtime);
        self.loaded = true;
        Ok(())
    }
}

/// `%APPDATA%\Flux\profiller.txt` yolunu döndürür.
pub fn path() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|p| PathBuf::from(p).join("Flux").join("profiller.txt"))
}

/// Dosya yoksa yalnızca açıklama satırlarıyla güvenli biçimde oluşturur.
pub fn ensure_file() -> Result<PathBuf, String> {
    let path = path().ok_or_else(|| "APPDATA ortam değişkeni bulunamadı".to_string())?;
    if !path.exists() {
        write_atomic(&path, TEMPLATE)?;
    }
    Ok(path)
}

fn write_atomic(path: &Path, content: &str) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("klasör oluşturulamadı: {e}"))?;
    }
    let tmp = path.with_extension("txt.tmp");
    std::fs::write(&tmp, content.as_bytes()).map_err(|e| format!("geçici dosya yazılamadı: {e}"))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("dosya taşınamadı: {e}"))?;
    Ok(())
}

/// Türkçe harf katlamalı yerleşim adını `winmgmt::Action`'a çevirir.
pub fn parse_layout(s: &str) -> Option<Action> {
    match crate::apps::fold(s).as_str() {
        "sol yari" => Some(Action::LeftHalf),
        "sag yari" => Some(Action::RightHalf),
        "ust yari" => Some(Action::TopHalf),
        "alt yari" => Some(Action::BottomHalf),
        "sol ust" => Some(Action::TopLeft),
        "sag ust" => Some(Action::TopRight),
        "sol alt" => Some(Action::BottomLeft),
        "sag alt" => Some(Action::BottomRight),
        "buyut" => Some(Action::Maximize),
        "ortala" => Some(Action::Center),
        _ => None,
    }
}

/// `profiller.txt` içeriğini ayrıştırır.
/// Boş satırlar ve `#` yorum satırları yok sayılır; bozuk satırlar atlanır.
/// Aynı katlanmış profil adı tekrar ederse sonuncusu geçerli olur.
pub fn parse(content: &str) -> Vec<Profile> {
    let mut out: Vec<Profile> = Vec::new();
    let mut current: Option<usize> = None;

    for raw in content.lines() {
        let trimmed = raw
            .trim_end_matches('\r')
            .strip_prefix('\u{FEFF}')
            .unwrap_or_else(|| raw.trim_end_matches('\r'))
            .trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some(inner) = trimmed.strip_prefix('[') {
            let Some(name_raw) = inner.strip_suffix(']') else {
                // Kapanmamış köşeli parantez: bozuk satır, bölümü kapatmadan atla.
                continue;
            };
            let name = name_raw.trim();
            if name.is_empty() {
                current = None;
                continue;
            }
            let folded = crate::apps::fold(name);
            let profile = Profile {
                name: name.to_string(),
                folded_name: folded.clone(),
                items: Vec::new(),
            };
            if let Some(pos) = out.iter().position(|p| p.folded_name == folded) {
                out[pos] = profile;
                current = Some(pos);
            } else {
                out.push(profile);
                current = Some(out.len() - 1);
            }
            continue;
        }

        let Some(idx) = current else {
            // Bölüm başlığı dışında kalan hedef satırı atlanır.
            continue;
        };
        if let Some(item) = parse_target_line(trimmed) {
            out[idx].items.push(item);
        }
    }
    out
}

fn parse_target_line(trimmed: &str) -> Option<ProfileTarget> {
    match trimmed.rsplit_once('|') {
        Some((left, right)) => {
            let target = left.trim();
            let layout_str = right.trim();
            if target.is_empty() || layout_str.is_empty() {
                return None;
            }
            let layout = parse_layout(layout_str)?;
            Some(ProfileTarget {
                target: target.to_string(),
                layout: Some(layout),
            })
        }
        None => {
            if trimmed.is_empty() {
                None
            } else {
                Some(ProfileTarget {
                    target: trimmed.to_string(),
                    layout: None,
                })
            }
        }
    }
}

/// Sorguyu profil komutuna çevirir (`profil`, `profiller`, `profil <ad>`).
pub fn parse_query(q: &str) -> Option<ProfileQuery<'_>> {
    let q = q.trim();
    if q.is_empty() {
        return None;
    }
    if let Some(pos) = q.find(char::is_whitespace) {
        let first = crate::apps::fold(&q[..pos]);
        let rest = q[pos..].trim();
        if (first == "profil" || first == "profiller") && !rest.is_empty() {
            return Some(ProfileQuery::Filter(rest));
        }
    }
    let fq = crate::apps::fold(q);
    if fq.chars().count() >= 3 && "profiller".starts_with(&fq) {
        return Some(ProfileQuery::All);
    }
    None
}

/// Profil adını katlanmış arama terimine göre süzer (ön ekler önce, sonra içerme).
pub fn filter_profiles(profiles: &[Profile], term: &str) -> Vec<Profile> {
    let ft = crate::apps::fold(term);
    if ft.is_empty() {
        return profiles.to_vec();
    }
    let mut scored: Vec<(u8, usize)> = profiles
        .iter()
        .enumerate()
        .filter_map(|(i, p)| {
            let tier = if p.folded_name == ft {
                3
            } else if p.folded_name.starts_with(&ft) {
                2
            } else if p.folded_name.contains(&ft) {
                1
            } else {
                0
            };
            (tier > 0).then_some((tier, i))
        })
        .collect();
    scored.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then(profiles[a.1].folded_name.len().cmp(&profiles[b.1].folded_name.len()))
            .then(profiles[a.1].folded_name.cmp(&profiles[b.1].folded_name))
    });
    scored.into_iter().map(|(_, i)| profiles[i].clone()).collect()
}

/// Hedef bir `.exe` dosya yolu ya da `.exe` adıysa küçük harfli dosya adı gövdesini döndürür.
/// `shell:AppsFolder\...` ve URL hedefleri için `None` döner.
pub fn exe_stem(target: &str) -> Option<String> {
    let s = target.trim().trim_matches('"').trim();
    if s.is_empty() {
        return None;
    }
    // `shell:...` veya `https://...` gibi şemaları dışla; yalnızca tek harfli sürücüye izin ver.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_names_with_turkish_folding() {
        assert_eq!(parse_layout("sol yarı"), Some(Action::LeftHalf));
        assert_eq!(parse_layout("SAG YARI"), Some(Action::RightHalf));
        assert_eq!(parse_layout("üst yarı"), Some(Action::TopHalf));
        assert_eq!(parse_layout("ust yari"), Some(Action::TopHalf));
        assert_eq!(parse_layout("alt yarı"), Some(Action::BottomHalf));
        assert_eq!(parse_layout("sol üst"), Some(Action::TopLeft));
        assert_eq!(parse_layout("sağ üst"), Some(Action::TopRight));
        assert_eq!(parse_layout("sol alt"), Some(Action::BottomLeft));
        assert_eq!(parse_layout("sağ alt"), Some(Action::BottomRight));
        assert_eq!(parse_layout("büyüt"), Some(Action::Maximize));
        assert_eq!(parse_layout("BUYUT"), Some(Action::Maximize));
        assert_eq!(parse_layout("  ortala "), Some(Action::Center));
        assert_eq!(parse_layout("bilinmeyen"), None);
        assert_eq!(parse_layout(""), None);
    }

    #[test]
    fn parse_sections_layouts_comments_and_corrupt_lines() {
        let doc = "\
\u{FEFF}# Açıklama satırı
   # Girintili yorum

bolum_disi_hedef.exe
[]
[acik_parantez

[Kodlama]
C:\\Tools\\Code.exe | sol yarı\r
https://docs.rs | sağ yarı
shell:AppsFolder\\Microsoft.WindowsTerminal_8wekyb3d8bbwe!App | büyüt
https://example.com
| sol yarı
hedef_bos_yerlesim |
bozuk_yerlesim.exe | yanlis_konum

[Toplantı]
https://meet.example.com | ortala
";
        let profiles = parse(doc);
        assert_eq!(profiles.len(), 2);

        assert_eq!(profiles[0].name, "Kodlama");
        assert_eq!(profiles[0].folded_name, "kodlama");
        assert_eq!(profiles[0].items.len(), 4);
        assert_eq!(
            profiles[0].items[0],
            ProfileTarget {
                target: "C:\\Tools\\Code.exe".into(),
                layout: Some(Action::LeftHalf),
            }
        );
        assert_eq!(
            profiles[0].items[1],
            ProfileTarget {
                target: "https://docs.rs".into(),
                layout: Some(Action::RightHalf),
            }
        );
        assert_eq!(
            profiles[0].items[2],
            ProfileTarget {
                target: "shell:AppsFolder\\Microsoft.WindowsTerminal_8wekyb3d8bbwe!App".into(),
                layout: Some(Action::Maximize),
            }
        );
        assert_eq!(
            profiles[0].items[3],
            ProfileTarget {
                target: "https://example.com".into(),
                layout: None,
            }
        );

        assert_eq!(profiles[1].name, "Toplantı");
        assert_eq!(profiles[1].folded_name, "toplanti");
        assert_eq!(profiles[1].items.len(), 1);
        assert_eq!(profiles[1].items[0].layout, Some(Action::Center));
    }

    #[test]
    fn duplicate_profile_uses_last_with_folding() {
        let doc = "[Çalışma]\nhttps://eski.com\n[calisma]\nhttps://yeni.com\n";
        let profiles = parse(doc);
        assert_eq!(profiles.len(), 1);
        assert_eq!(profiles[0].name, "calisma");
        assert_eq!(profiles[0].items.len(), 1);
        assert_eq!(profiles[0].items[0].target, "https://yeni.com");
    }

    #[test]
    fn query_parsing_and_filtering() {
        assert_eq!(parse_query("profil"), Some(ProfileQuery::All));
        assert_eq!(parse_query("profiller"), Some(ProfileQuery::All));
        assert_eq!(parse_query("pro"), Some(ProfileQuery::All));
        assert_eq!(parse_query("profil kod"), Some(ProfileQuery::Filter("kod")));
        assert_eq!(parse_query("PROFIL   toplantı "), Some(ProfileQuery::Filter("toplantı")));
        assert_eq!(parse_query("pr"), None);
        assert_eq!(parse_query("chrome"), None);

        let profiles = parse("[Kodlama]\nhttps://a.com\n[Çalışma]\nhttps://b.com\n[Odak Kod]\nhttps://c.com\n");
        let filtered = filter_profiles(&profiles, "kod");
        assert_eq!(filtered.len(), 2);
        assert_eq!(filtered[0].name, "Kodlama");
        assert_eq!(filtered[1].name, "Odak Kod");

        let tr = filter_profiles(&profiles, "calisma");
        assert_eq!(tr.len(), 1);
        assert_eq!(tr[0].name, "Çalışma");
    }

    #[test]
    fn exe_stem_extraction() {
        assert_eq!(exe_stem(r"C:\Windows\System32\notepad.exe").as_deref(), Some("notepad"));
        assert_eq!(exe_stem("notepad.exe").as_deref(), Some("notepad"));
        assert_eq!(exe_stem(r#"  "C:\Program Files\Microsoft VS Code\Code.exe"  "#).as_deref(), Some("code"));
        assert_eq!(exe_stem(r#""NOTEPAD.EXE""#).as_deref(), Some("notepad"));
        assert_eq!(exe_stem("NOTEPAD.EXE").as_deref(), Some("notepad"));
        assert_eq!(exe_stem(r"shell:AppsFolder\Microsoft.WindowsNotepad_8wekyb3d8bbwe!App"), None);
        assert_eq!(exe_stem(r"SHELL:AppsFolder\Something.exe"), None);
        assert_eq!(exe_stem("https://github.com/app.exe"), None);
        assert_eq!(exe_stem(r"C:\Users\turan\notlar.txt"), None);
        assert_eq!(exe_stem(""), None);
        assert_eq!(exe_stem(".exe"), None);
    }
}
