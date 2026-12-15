//! Dosya arama: Windows Arama dizinini WinRT `Windows.Storage.Search` üzerinden
//! sorgular (`dosya <metin>` veya `?<metin>`).
//!
//! Kaynak kuralı: kalıcı iş parçacığı, dosya izleyici veya sorgulama döngüsü yok.
//! Her arama kullanıcı yazmayı durdurduktan sonra kısa ömürlü bir iş parçacığında
//! çalışır, WinRT apartmanını yalnızca o iş parçacığında açıp kapatır ve
//! en fazla 8 sonuç döndürür.

use std::path::Path;

use windows::Storage::Search::{FolderDepth, IndexerOption, QueryOptions};
use windows::Storage::StorageFolder;
use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};
use windows::core::HSTRING;

/// Tek aramada döndürülecek en fazla dosya sayısı.
pub const MAX_RESULTS: u32 = 8;
/// Dosya aramasını tetiklemek için gereken en az karakter sayısı.
pub const MIN_QUERY_CHARS: usize = 2;
/// Sonuç alt satırında klasör yolu için en fazla karakter uzunluğu.
pub const MAX_DIR_CHARS: usize = 58;

/// Arama sonucu olan tek bir dosya kaydı.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileResult {
    pub name: String,
    pub short_dir: String,
    pub path: String,
}

struct WinrtGuard {
    uninit: bool,
}

impl WinrtGuard {
    fn new() -> Result<Self, String> {
        // SAFETY: RoInitialize bu iş parçacığında çoklu iş parçacıklı WinRT apartmanı açar;
        // başarı Drop'ta RoUninitialize ile dengelenir.
        match unsafe { RoInitialize(RO_INIT_MULTITHREADED) } {
            Ok(()) => Ok(Self { uninit: true }),
            Err(e) if e.code() == RPC_E_CHANGED_MODE => Ok(Self { uninit: false }),
            Err(e) => Err(format!("RoInitialize başarısız: {e}")),
        }
    }
}

impl Drop for WinrtGuard {
    fn drop(&mut self) {
        if self.uninit {
            // SAFETY: yalnızca başarılı RoInitialize çağrısının karşılığıdır.
            unsafe { RoUninitialize() };
        }
    }
}

/// Sorguyu dosya arama terimine çevirir (`dosya <metin>` veya `?<metin>`, en az 2 karakter).
/// Başka sorgular için `None` döner.
pub fn parse_query(q: &str) -> Option<&str> {
    let q = q.trim();
    if let Some(rest) = q.strip_prefix('?') {
        let term = rest.trim();
        return (term.chars().count() >= MIN_QUERY_CHARS).then_some(term);
    }
    let (head, rest) = q.split_once(char::is_whitespace)?;
    if head.eq_ignore_ascii_case("dosya") {
        let term = rest.trim();
        if term.chars().count() >= MIN_QUERY_CHARS {
            return Some(term);
        }
    }
    None
}

/// AQS (`System.FileName:~="..."`) filtresi için çift tırnak, denetim karakterleri
/// ve sorgu sözdizimini etkileyen özel karakterleri temizler.
pub fn sanitize_filter(term: &str) -> String {
    let mut out = String::with_capacity(term.len());
    let mut prev_space = true;
    for c in term.chars() {
        if c.is_control()
            || matches!(
                c,
                '"' | '\'' | '`' | '*' | '?' | ':' | '<' | '>' | '|' | '/' | '\\'
                    | '(' | ')' | '[' | ']' | '{' | '}' | '~' | '=' | '!' | '&' | '^' | ';'
            )
        {
            continue;
        }
        if c.is_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(c);
            prev_space = false;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

/// Klasör yolu `max_chars` sınırını aşıyorsa başını `…` ile kısaltır;
/// mümkünse klasör ayracı (`\` veya `/`) sınırından keser.
pub fn shorten_dir(dir: &str, max_chars: usize) -> String {
    let count = dir.chars().count();
    if count <= max_chars {
        return dir.to_string();
    }
    if max_chars == 0 {
        return String::new();
    }
    if max_chars == 1 {
        return "…".to_string();
    }
    let budget = max_chars - 1;
    let mut best_start: Option<usize> = None;
    for (idx, ch) in dir.char_indices() {
        if ch == '\\' || ch == '/' {
            let tail_chars = dir[idx..].chars().count();
            if tail_chars <= budget && tail_chars > 1 {
                best_start = Some(idx);
                break;
            }
        }
    }
    if let Some(idx) = best_start {
        return format!("…{}", &dir[idx..]);
    }
    let tail: String = dir.chars().skip(count - budget).collect();
    format!("…{tail}")
}

/// Windows Arama dizininde `%USERPROFILE%` altında `term` ile eşleşen en fazla 8 dosya arar.
/// Kısa ömürlü arka plan iş parçacığından çağrılmalıdır.
pub fn search(term: &str) -> Result<Vec<FileResult>, String> {
    let clean = sanitize_filter(term);
    if clean.is_empty() {
        return Ok(Vec::new());
    }
    let root = std::env::var("USERPROFILE")
        .map_err(|_| "USERPROFILE ortam değişkeni bulunamadı".to_string())?;

    // WinRT nesneleri `_winrt` korumasından sonra oluşturulup ondan önce düşmelidir.
    let _winrt = WinrtGuard::new()?;

    let folder = StorageFolder::GetFolderFromPathAsync(&HSTRING::from(&root))
        .map_err(|e| format!("StorageFolder açılamadı: {e}"))?
        .join()
        .map_err(|e| format!("StorageFolder beklenemedi: {e}"))?;

    let opts = QueryOptions::new().map_err(|e| format!("QueryOptions oluşturulamadı: {e}"))?;
    opts.SetFolderDepth(FolderDepth::Deep)
        .map_err(|e| format!("FolderDepth ayarlanamadı: {e}"))?;
    opts.SetIndexerOption(IndexerOption::OnlyUseIndexer)
        .map_err(|e| format!("IndexerOption ayarlanamadı: {e}"))?;
    let filter = format!("System.FileName:~=\"{clean}\"");
    opts.SetApplicationSearchFilter(&HSTRING::from(&filter))
        .map_err(|e| format!("ApplicationSearchFilter ayarlanamadı: {e}"))?;

    let query = folder
        .CreateFileQueryWithOptions(&opts)
        .map_err(|e| format!("dosya sorgusu oluşturulamadı: {e}"))?;
    let files = query
        .GetFilesAsync(0, MAX_RESULTS)
        .map_err(|e| format!("GetFilesAsync başlatılamadı: {e}"))?
        .join()
        .map_err(|e| format!("GetFilesAsync başarısız: {e}"))?;

    let len = files.Size().map_err(|e| format!("sonuç sayısı okunamadı: {e}"))?;
    let mut out = Vec::with_capacity(len as usize);
    for i in 0..len {
        let Ok(file) = files.GetAt(i) else {
            continue;
        };
        let path = file.Path().map(|s| s.to_string_lossy()).unwrap_or_default();
        if path.is_empty() {
            continue;
        }
        let mut name = file.Name().map(|s| s.to_string_lossy()).unwrap_or_default();
        if name.is_empty() {
            name = Path::new(&path)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(&path)
                .to_string();
        }
        let dir = Path::new(&path)
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let short_dir = shorten_dir(&dir, MAX_DIR_CHARS);
        out.push(FileResult { name, short_dir, path });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_query_prefixes_and_min_length() {
        assert_eq!(parse_query("dosya rapor"), Some("rapor"));
        assert_eq!(parse_query("DOSYA   yıllık rapor "), Some("yıllık rapor"));
        assert_eq!(parse_query("Dosya ab"), Some("ab"));
        assert_eq!(parse_query("?rapor"), Some("rapor"));
        assert_eq!(parse_query("?  ab "), Some("ab"));
        assert_eq!(parse_query("?iş"), Some("iş"));

        assert_eq!(parse_query("dosya"), None);
        assert_eq!(parse_query("dosya "), None);
        assert_eq!(parse_query("dosya a"), None);
        assert_eq!(parse_query("?"), None);
        assert_eq!(parse_query("? "), None);
        assert_eq!(parse_query("?a"), None);
        assert_eq!(parse_query("dosyalar"), None);
        assert_eq!(parse_query("chrome"), None);
    }

    #[test]
    fn sanitize_filter_strips_quotes_and_special_chars() {
        assert_eq!(sanitize_filter("rapor"), "rapor");
        assert_eq!(sanitize_filter(r#"  "yıllık rapor"  "#), "yıllık rapor");
        assert_eq!(sanitize_filter("proje-plani_v2.pdf"), "proje-plani_v2.pdf");
        assert_eq!(sanitize_filter("a*b?c:d(e)[f]{g}~=h!"), "abcdefgh");
        assert_eq!(sanitize_filter("dosya\t\n  adı; 'test'"), "dosya adı test");
        assert_eq!(sanitize_filter(r#""""***???"#), "");
    }

    #[test]
    fn shorten_dir_keeps_short_and_truncates_long_from_start() {
        assert_eq!(shorten_dir(r"C:\Users\turan\Belgeler", 50), r"C:\Users\turan\Belgeler");

        let long = r"C:\Users\turan\Documents\Projeler\2026\Musteriler\Acme\Sozlesmeler";
        let short = shorten_dir(long, 46);
        assert!(short.starts_with('…'));
        assert!(short.chars().count() <= 46);
        assert_eq!(short, r"…\Projeler\2026\Musteriler\Acme\Sozlesmeler");

        let single_long = r"C:\CokUzunBirKlasorAdiHicBolunmeyenTekParca1234567890";
        let cut = shorten_dir(single_long, 20);
        assert_eq!(cut.chars().count(), 20);
        assert!(cut.starts_with('…'));

        let tr = r"C:\Kullanıcılar\Öğretmen\Belgeler\Çalışmalar\Ödevler";
        let tr_short = shorten_dir(tr, 25);
        assert!(tr_short.starts_with('…'));
        assert!(tr_short.chars().count() <= 25);
    }
}
