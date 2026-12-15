//! Komut çubuğuna yazılan metnin bir web bağlantısı (URL) olup olmadığını
//! yalnızca metin kurallarıyla algılar; ağ isteği veya DNS sorgusu yapmaz.

/// Bilinen tek parçalı üst düzey alan adları (TLD).
const TLDS: &[&str] = &[
    "com", "net", "org", "io", "dev", "app", "ai", "co", "me", "tv", "gg", "xyz", "info", "biz",
    "edu", "gov", "mil", "int", "tr", "uk", "de", "fr", "nl", "eu", "us", "ca", "au", "jp", "ru",
    "it", "es", "ch", "se", "no", "be", "at", "pl", "cz", "in", "br", "mx", "page", "site",
    "online", "store", "shop", "tech", "cloud", "blog", "news", "link", "live", "so", "sh",
];

/// Bilinen iki parçalı Türkiye alan adı uzantıları.
const TR_SECOND_LEVEL: &[&str] = &[
    "com", "org", "net", "gov", "edu", "k12", "gen", "web", "av", "bel",
];

/// Sorgu bir bağlantıya benziyorsa açılacak tam adresi döndürür.
pub fn detect(q: &str) -> Option<String> {
    let q = q.trim();
    if q.is_empty() || q.chars().any(char::is_whitespace) {
        return None;
    }

    // Açık http:// veya https:// şeması: en az bir karakter host olmalı.
    for prefix in ["https://", "http://"] {
        if let Some(head) = q.get(..prefix.len()) {
            if head.eq_ignore_ascii_case(prefix) {
                let rest = &q[prefix.len()..];
                let host = rest.split(['/', '?', '#']).next().unwrap_or("");
                return (!host.is_empty()).then(|| q.to_string());
            }
        }
    }

    // www. ile başlayan adresler.
    if let Some(head) = q.get(..4) {
        if head.eq_ignore_ascii_case("www.") {
            let authority = q.split(['/', '?', '#']).next().unwrap_or("");
            let (host, port) = split_host_port(authority)?;
            if host.len() > 4 && has_valid_labels(host) && port_ok(port) {
                return Some(format!("https://{q}"));
            }
            return None;
        }
    }

    let authority = q.split(['/', '?', '#']).next().unwrap_or("");
    let (host, port) = split_host_port(authority)?;
    if !port_ok(port) {
        return None;
    }

    // localhost veya localhost:port
    if host.eq_ignore_ascii_case("localhost") {
        return Some(format!("http://{q}"));
    }

    // IPv4 adresi (her parça 0-255)
    if is_ipv4(host) {
        return Some(format!("http://{q}"));
    }

    // alan.uzantı biçimi
    if is_domain_with_known_tld(host) {
        return Some(format!("https://{q}"));
    }

    None
}

fn split_host_port(authority: &str) -> Option<(&str, Option<&str>)> {
    match authority.split_once(':') {
        Some((host, port)) => (!host.is_empty()).then_some((host, Some(port))),
        None => (!authority.is_empty()).then_some((authority, None)),
    }
}

fn port_ok(port: Option<&str>) -> bool {
    match port {
        None => true,
        Some(p) => !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) && p.parse::<u16>().is_ok(),
    }
}

fn is_ipv4(host: &str) -> bool {
    let mut count = 0;
    for part in host.split('.') {
        count += 1;
        if count > 4 || part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        if part.parse::<u8>().is_err() {
            return false;
        }
    }
    count == 4
}

fn has_valid_labels(host: &str) -> bool {
    let mut count = 0;
    for label in host.split('.') {
        count += 1;
        if label.is_empty() || label.starts_with('-') || label.ends_with('-') {
            return false;
        }
        if !label.chars().all(|c| c.is_alphanumeric() || c == '-') {
            return false;
        }
    }
    count >= 2
}

fn is_domain_with_known_tld(host: &str) -> bool {
    if !has_valid_labels(host) {
        return false;
    }
    let labels: Vec<&str> = host.split('.').collect();
    let Some(&last_raw) = labels.last() else {
        return false;
    };
    let last = last_raw.to_ascii_lowercase();

    if labels.len() >= 3 && last == "tr" {
        let second = labels[labels.len() - 2].to_ascii_lowercase();
        if TR_SECOND_LEVEL.contains(&second.as_str()) {
            return true;
        }
    }

    TLDS.contains(&last.as_str())
}

#[cfg(test)]
mod tests {
    use super::detect;

    #[test]
    fn olumlu_ornekler() {
        assert_eq!(detect("github.com").as_deref(), Some("https://github.com"));
        assert_eq!(detect("  github.com  ").as_deref(), Some("https://github.com"));
        assert_eq!(detect("www.github.com").as_deref(), Some("https://www.github.com"));
        assert_eq!(detect("https://x.com/a?b=1").as_deref(), Some("https://x.com/a?b=1"));
        assert_eq!(detect("http://example.org/test").as_deref(), Some("http://example.org/test"));
        assert_eq!(detect("google.com.tr/arama").as_deref(), Some("https://google.com.tr/arama"));
        assert_eq!(detect("meb.k12.tr").as_deref(), Some("https://meb.k12.tr"));
        assert_eq!(detect("sub.example.io:8080/x").as_deref(), Some("https://sub.example.io:8080/x"));
        assert_eq!(detect("localhost").as_deref(), Some("http://localhost"));
        assert_eq!(detect("localhost:3000").as_deref(), Some("http://localhost:3000"));
        assert_eq!(detect("localhost:3000/api").as_deref(), Some("http://localhost:3000/api"));
        assert_eq!(detect("192.168.1.10:8080").as_deref(), Some("http://192.168.1.10:8080"));
        assert_eq!(detect("127.0.0.1/panel").as_deref(), Some("http://127.0.0.1/panel"));
        assert_eq!(detect("çiçek.com").as_deref(), Some("https://çiçek.com"));
    }

    #[test]
    fn olumsuz_ornekler() {
        assert_eq!(detect(""), None);
        assert_eq!(detect("   "), None);
        assert_eq!(detect("http://"), None);
        assert_eq!(detect("https://"), None);
        assert_eq!(detect("www."), None);
        assert_eq!(detect("256.1.1.1"), None);
        assert_eq!(detect("192.168.1.10:99999"), None);
        assert_eq!(detect("main.rs"), None);
        assert_eq!(detect("notlar.md"), None);
        assert_eq!(detect("flux.exe"), None);
        assert_eq!(detect("rapor.pdf"), None);
        assert_eq!(detect("1.5"), None);
        assert_eq!(detect("3.14"), None);
        assert_eq!(detect("merhaba dünya"), None);
        assert_eq!(detect("github.com /arama"), None);
        assert_eq!(detect("-abc.com"), None);
        assert_eq!(detect("abc-.com"), None);
    }
}
