//! Metin kısaltmaları: `%APPDATA%\Flux\kisaltmalar.txt` dosyasından okur ve
//! `;anahtar` sorgularını çözer.
//!
//! Kaynak kuralı: dosya izleyici veya zamanlayıcı yok. Dosya yalnızca kullanıcı
//! `;` ile başlayan bir sorgu yazdığında kontrol edilir; değiştirilme zamanı
//! değişmemişse bellekteki kopya kullanılır.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

const MAX_RESULTS: usize = 8;
const PREVIEW_MAX_CHARS: usize = 70;

const TEMPLATE: &str = "\
# Flux metin kısaltmaları (UTF-8)
# Biçim: ;anahtar = metin
# Çok satır için \\n, sekme için \\t kullanabilirsiniz. Örnek: ;imza = Saygılarımla,\\nAdınız
# Yerleşik dinamik anahtarlar (dosyada yoksa çalışır): ;tarih, ;saat, ;tarihsaat
";

/// Yerel tarih ve saat bilgisi.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalDateTime {
    pub year: u16,
    pub month: u16,
    pub day: u16,
    pub hour: u16,
    pub minute: u16,
}

/// Windows yerel saatini döndürür.
pub fn local_now() -> LocalDateTime {
    #[repr(C)]
    struct SystemTimeWin {
        year: u16,
        month: u16,
        day_of_week: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        milliseconds: u16,
    }
    unsafe extern "system" {
        fn GetLocalTime(lp_system_time: *mut SystemTimeWin);
    }
    let mut st = SystemTimeWin {
        year: 0,
        month: 0,
        day_of_week: 0,
        day: 0,
        hour: 0,
        minute: 0,
        second: 0,
        milliseconds: 0,
    };
    unsafe { GetLocalTime(&mut st) };
    LocalDateTime {
        year: st.year,
        month: st.month,
        day: st.day,
        hour: st.hour,
        minute: st.minute,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snippet {
    pub key: String,
    pub folded_key: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnippetMatch {
    pub key: String,
    pub text: String,
    pub preview: String,
}

#[derive(Default)]
pub struct Snippets {
    entries: Vec<Snippet>,
    mtime: Option<SystemTime>,
    loaded: bool,
}

impl Snippets {
    /// `;` ile başlayan sorgu için en fazla 8 kısaltma eşleşmesi döndürür.
    /// Dosya yoksa yalnızca yorum satırlarıyla oluşturur; disk hatası olsa bile
    /// yerleşik dinamik anahtarlar çalışmaya devam eder.
    pub fn search(&mut self, query: &str, dt: LocalDateTime, mut on_err: impl FnMut(&str)) -> Vec<SnippetMatch> {
        if let Err(e) = self.reload_if_needed() {
            on_err(&e);
        }
        let all = resolve_all(&self.entries, dt);
        search_entries(&all, query, MAX_RESULTS)
    }

    fn reload_if_needed(&mut self) -> Result<(), String> {
        let path = ensure_file()?;
        let mtime = std::fs::metadata(&path)
            .and_then(|m| m.modified())
            .map_err(|e| format!("kisaltmalar.txt bilgisi okunamadı: {e}"))?;
        if self.loaded && self.mtime == Some(mtime) {
            return Ok(());
        }
        let content = std::fs::read_to_string(&path)
            .map_err(|e| format!("kisaltmalar.txt okunamadı: {e}"))?;
        self.entries = parse(&content);
        self.mtime = Some(mtime);
        self.loaded = true;
        Ok(())
    }
}

/// `%APPDATA%\Flux\kisaltmalar.txt` yolunu döndürür.
pub fn path() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|p| PathBuf::from(p).join("Flux").join("kisaltmalar.txt"))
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

/// Tek bir satırı `;anahtar = metin` biçiminde ayrıştırır.
/// Boş satırlar, `#` yorum satırları ve bozuk satırlar `None` döner.
pub fn parse_line(raw: &str) -> Option<Snippet> {
    let line = raw
        .trim_end_matches('\r')
        .strip_prefix('\u{FEFF}')
        .unwrap_or_else(|| raw.trim_end_matches('\r'))
        .trim_start();
    if line.is_empty() || line.starts_with('#') || !line.starts_with(';') {
        return None;
    }
    let (left, right) = line.split_once('=')?;
    let key = left.trim();
    let body = key.strip_prefix(';')?;
    if body.is_empty() || body.chars().any(char::is_whitespace) {
        return None;
    }
    let val_raw = right.trim();
    if val_raw.is_empty() {
        return None;
    }
    let text = unescape(val_raw);
    Some(Snippet {
        folded_key: crate::apps::fold(key),
        key: key.to_string(),
        text,
    })
}

/// Dosya içeriğini ayrıştırır; aynı katlanmış anahtar tekrar ederse sonuncusu geçerli olur.
pub fn parse(content: &str) -> Vec<Snippet> {
    let mut out: Vec<Snippet> = Vec::new();
    for line in content.lines() {
        let Some(s) = parse_line(line) else { continue };
        if let Some(existing) = out.iter_mut().find(|e| e.folded_key == s.folded_key) {
            *existing = s;
        } else {
            out.push(s);
        }
    }
    out
}

/// `\n` → satır sonu, `\t` → sekme, `\\` → `\`; diğer kaçışları olduğu gibi korur.
fn unescape(s: &str) -> String {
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

/// Yerleşik dinamik kısaltmaları üretir (`;tarih`, `;saat`, `;tarihsaat`).
pub fn dynamic_snippets(dt: LocalDateTime) -> [(&'static str, String); 3] {
    let date = format!("{:02}.{:02}.{:04}", dt.day, dt.month, dt.year);
    let time = format!("{:02}:{:02}", dt.hour, dt.minute);
    let both = format!("{date} {time}");
    [(";tarih", date), (";saat", time), (";tarihsaat", both)]
}

/// Dosya girdilerini yerleşik anahtarlarla birleştirir; aynı anahtar dosyada varsa dosyadaki korunur.
pub fn resolve_all(file_entries: &[Snippet], dt: LocalDateTime) -> Vec<Snippet> {
    let mut out = file_entries.to_vec();
    for (k, v) in dynamic_snippets(dt) {
        let fk = crate::apps::fold(k);
        if !out.iter().any(|s| s.folded_key == fk) {
            out.push(Snippet {
                key: k.to_string(),
                folded_key: fk,
                text: v,
            });
        }
    }
    out
}

/// Kısaltma metninden en fazla `max_chars` karakterlik tek satırlık önizleme üretir.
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

/// `;` ile başlayan sorguyu katlanmış anahtarlarla eşleştirir.
pub fn search_entries(entries: &[Snippet], query: &str, limit: usize) -> Vec<SnippetMatch> {
    let fq = crate::apps::fold(query);
    if !fq.starts_with(';') {
        return Vec::new();
    }
    let body = &fq[1..];
    let mut scored: Vec<(u8, usize)> = entries
        .iter()
        .enumerate()
        .filter_map(|(i, e)| {
            let tier = if e.folded_key == fq {
                3
            } else if e.folded_key.starts_with(&fq) {
                2
            } else if !body.is_empty() && e.folded_key.len() > 1 && e.folded_key[1..].contains(body) {
                1
            } else {
                0
            };
            (tier > 0).then_some((tier, i))
        })
        .collect();

    scored.sort_by(|a, b| {
        let (ea, eb) = (&entries[a.1], &entries[b.1]);
        b.0.cmp(&a.0)
            .then(ea.folded_key.len().cmp(&eb.folded_key.len()))
            .then(ea.folded_key.cmp(&eb.folded_key))
    });
    scored.truncate(limit);
    scored
        .into_iter()
        .map(|(_, i)| {
            let e = &entries[i];
            SnippetMatch {
                key: e.key.clone(),
                text: e.text.clone(),
                preview: preview(&e.text, PREVIEW_MAX_CHARS),
            }
        })
        .collect()
}

/// `"kısaltmalar"` veya `"kisaltma"` yazıldığında düzenleme öğesi gösterilsin mi?
pub fn matches_edit_command(query: &str) -> bool {
    let fq = crate::apps::fold(query);
    fq.chars().count() >= 2 && "kisaltmalar".starts_with(&fq)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dt() -> LocalDateTime {
        LocalDateTime {
            year: 2026,
            month: 12,
            day: 7,
            hour: 5,
            minute: 9,
        }
    }

    #[test]
    fn parse_valid_and_escaped_lines() {
        let s = parse_line("  ;imza  =  Saygılarımla,\\nTuran\\tBey  ").unwrap();
        assert_eq!(s.key, ";imza");
        assert_eq!(s.folded_key, ";imza");
        assert_eq!(s.text, "Saygılarımla,\nTuran\tBey");

        let path = parse_line(";yol = C:\\Users\\\\turan\\nalt").unwrap();
        assert_eq!(path.text, "C:\\Users\\turan\nalt");
    }

    #[test]
    fn parse_ignores_comments_blank_and_corrupt_lines() {
        let input = "\
\u{FEFF}# yorum satırı
   # girintili yorum

noktali_virgul_yok = merhaba
;esittir_yok
; = metin_var_anahtar_yok
;bos_deger =   
;bosluklu anahtar = metin
;mail = ali@ornek.com\r
";
        let list = parse(input);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].key, ";mail");
        assert_eq!(list[0].text, "ali@ornek.com");
    }

    #[test]
    fn duplicate_key_in_file_uses_last_with_folding() {
        let input = ";Şirket = Eski\n;sirket = Yeni";
        let list = parse(input);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].text, "Yeni");
    }

    #[test]
    fn dynamic_snippets_and_file_override() {
        let file = parse(";tarih = özel tarih");
        let resolved = resolve_all(&file, dt());
        let m_date = search_entries(&resolved, ";tarih", 8);
        assert_eq!(m_date[0].text, "özel tarih");

        let m_time = search_entries(&resolved, ";saat", 8);
        assert_eq!(m_time[0].text, "05:09");

        let m_both = search_entries(&resolved, ";tarihsaat", 8);
        assert_eq!(m_both[0].text, "07.12.2026 05:09");
    }

    #[test]
    fn turkish_folding_search_and_limit() {
        let mut content = String::from(";şirket = Açıklama\n;Işık = Parlak\n");
        for i in 0..10 {
            content.push_str(&format!(";k{i} = değer {i}\n"));
        }
        let entries = resolve_all(&parse(&content), dt());

        let m1 = search_entries(&entries, ";SIRKET", 8);
        assert_eq!(m1.len(), 1);
        assert_eq!(m1[0].key, ";şirket");

        let m2 = search_entries(&entries, ";isik", 8);
        assert_eq!(m2.len(), 1);
        assert_eq!(m2[0].key, ";Işık");

        let all = search_entries(&entries, ";", 8);
        assert_eq!(all.len(), 8);
    }

    #[test]
    fn preview_is_single_line_and_capped() {
        assert_eq!(preview("satır1\nsatır2\t  son", 70), "satır1 ⏎ satır2 son");
        let long = "a".repeat(100);
        let p = preview(&long, 70);
        assert_eq!(p.chars().count(), 70);
        assert!(p.ends_with('…'));
    }

    #[test]
    fn edit_command_matching() {
        assert!(matches_edit_command("kısaltmalar"));
        assert!(matches_edit_command("kisaltma"));
        assert!(matches_edit_command("KISALT"));
        assert!(!matches_edit_command("k"));
        assert!(!matches_edit_command("chrome"));
    }
}
