//! Komut çubuğuna yazılan dosya veya klasör yollarını tanır ve yerel tamamlama önerileri üretir.

use std::path::Path;

/// Ayrıştırılmış dosya veya klasör yolu sorgusu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathQuery {
    pub path: String,
    pub is_network: bool,
}

/// Tamamlama önerisi olarak sunulan klasör veya dosya öğesi.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub path: String,
    pub name: String,
    pub is_dir: bool,
}

/// Sorgu bir dosya ya da klasör yoluna benziyorsa genişletilmiş biçimde ayrıştırır.
pub fn parse(q: &str) -> Option<PathQuery> {
    let s = strip_quotes(q.trim()).trim();
    if s.is_empty() {
        return None;
    }

    let expanded = if s.starts_with('%') {
        expand_env_vars(s)?
    } else {
        s.to_string()
    };

    let mut normalized = expanded.replace('/', "\\");
    if normalized.is_empty() {
        return None;
    }

    if normalized == "~" || normalized.starts_with("~\\") {
        let profile = user_profile_dir()?;
        let base = profile.trim_end_matches('\\');
        normalized = format!("{base}{}", &normalized[1..]);
    }

    // UNC ağ yolu: \\sunucu\paylaşım...
    if let Some(rest) = normalized.strip_prefix("\\\\") {
        if rest.is_empty() || rest.starts_with('\\') {
            return None;
        }
        return Some(PathQuery { path: normalized, is_network: true });
    }

    // Sürücü harfi ile başlayan yerel yol: C:, C:\, c:/...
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

/// Yerel yol için klasör içeriğinden tamamlama önerileri döndürür.
/// Ağ yollarında disk erişimi yapmaz ve boş liste döndürür.
pub fn suggestions(pq: &PathQuery, limit: usize) -> Vec<Entry> {
    if pq.is_network || limit == 0 {
        return Vec::new();
    }

    let (dir_str, prefix) = if pq.path.ends_with('\\') {
        (pq.path.as_str(), "")
    } else if let Some(idx) = pq.path.rfind('\\') {
        (&pq.path[..=idx], &pq.path[idx + 1..])
    } else {
        return Vec::new();
    };

    let Ok(read_dir) = std::fs::read_dir(Path::new(dir_str)) else {
        return Vec::new();
    };

    let mut raw = Vec::new();
    for item in read_dir.flatten() {
        let Ok(meta) = item.metadata() else {
            continue;
        };
        if is_hidden_or_system(&meta) {
            continue;
        }
        let name = item.file_name().to_string_lossy().into_owned();
        raw.push((name, meta.is_dir()));
    }

    filter_sort(&raw, prefix, limit)
        .into_iter()
        .map(|(name, is_dir)| Entry {
            path: format!("{dir_str}{name}"),
            name,
            is_dir,
        })
        .collect()
}

/// Ad listesini öneke göre (Türkçe katlamalı, büyük/küçük harf duyarsız) filtreler
/// ve önce klasörler sonra dosyalar alfabetik olacak şekilde sıralar.
pub(crate) fn filter_sort(entries: &[(String, bool)], prefix: &str, limit: usize) -> Vec<(String, bool)> {
    if limit == 0 {
        return Vec::new();
    }
    let folded_prefix = crate::apps::fold(prefix);
    let mut matched: Vec<(String, bool, String)> = entries
        .iter()
        .filter_map(|(name, is_dir)| {
            let folded = crate::apps::fold(name);
            folded.starts_with(&folded_prefix).then(|| (name.clone(), *is_dir, folded))
        })
        .collect();

    matched.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.2.cmp(&b.2)).then_with(|| a.0.cmp(&b.0)));
    matched.truncate(limit);
    matched.into_iter().map(|(name, is_dir, _)| (name, is_dir)).collect()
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
    use super::{PathQuery, filter_sort, parse};

    #[test]
    fn parse_yerel_ve_tirnakli_yollar() {
        assert_eq!(
            parse(r"C:\Users\Public\Desktop"),
            Some(PathQuery { path: r"C:\Users\Public\Desktop".into(), is_network: false })
        );
        assert_eq!(
            parse("c:/users"),
            Some(PathQuery { path: r"c:\users".into(), is_network: false })
        );
        assert_eq!(
            parse("C:"),
            Some(PathQuery { path: r"C:\".into(), is_network: false })
        );
        assert_eq!(
            parse(r#"  "C:\Users\Public\Desktop"  "#),
            Some(PathQuery { path: r"C:\Users\Public\Desktop".into(), is_network: false })
        );
        assert_eq!(
            parse(r"  'C:\Users\Public'  "),
            Some(PathQuery { path: r"C:\Users\Public".into(), is_network: false })
        );
    }

    #[test]
    fn parse_ag_ve_ortam_ve_tilde() {
        assert_eq!(
            parse(r"\\sunucu\paylaşım"),
            Some(PathQuery { path: r"\\sunucu\paylaşım".into(), is_network: true })
        );

        let profile = std::env::var("USERPROFILE").expect("USERPROFILE tanımlı olmalı");
        let expected_env = format!(r"{}\Desktop", profile.trim_end_matches('\\'));
        assert_eq!(
            parse(r"%USERPROFILE%\Desktop"),
            Some(PathQuery { path: expected_env, is_network: false })
        );

        let expected_tilde = format!(r"{}\Belgeler", profile.trim_end_matches('\\'));
        assert_eq!(
            parse(r"~\Belgeler"),
            Some(PathQuery { path: expected_tilde, is_network: false })
        );
    }

    #[test]
    fn parse_yol_olmayanlar_none() {
        assert_eq!(parse("github.com"), None);
        assert_eq!(parse("notlar"), None);
        assert_eq!(parse("1.5"), None);
        assert_eq!(parse(""), None);
        assert_eq!(parse(r"%OLMAYAN_FLUX_DEGISKENI_XYZ%\test"), None);
    }

    #[test]
    fn filter_sort_klasor_once_ve_turkce_katlama() {
        let items = vec![
            ("notlar.txt".to_string(), false),
            ("Şablonlar".to_string(), true),
            ("Belgeler".to_string(), true),
            ("sablon.md".to_string(), false),
            ("Diğer".to_string(), true),
        ];

        // Boş önek: önce klasörler alfabetik, sonra dosyalar alfabetik.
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

        // Türkçe katlama: "sa" hem "Şablonlar" hem "sablon.md" ile eşleşir.
        assert_eq!(
            filter_sort(&items, "sa", 10),
            vec![
                ("Şablonlar".to_string(), true),
                ("sablon.md".to_string(), false),
            ]
        );

        // Sınır (limit) uygulanır.
        assert_eq!(
            filter_sort(&items, "", 2),
            vec![
                ("Belgeler".to_string(), true),
                ("Diğer".to_string(), true),
            ]
        );
    }
}
