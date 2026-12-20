//! Detects whether a Search query looks like a web address using pure text
//! rules — never touches the network or DNS.

/// Known single-part top-level domains. Excludes `sh`, `so`, `pl`, `in`, `it`,
/// and `no` because they collide with common file extensions; those still work
/// with an explicit `http(s)://` or `www.` prefix.
const TLDS: &[&str] = &[
    "com", "net", "org", "io", "dev", "app", "ai", "co", "me", "tv", "gg", "xyz", "info", "biz",
    "edu", "gov", "mil", "int", "tr", "uk", "de", "fr", "nl", "eu", "us", "ca", "au", "jp", "ru",
    "es", "ch", "se", "be", "at", "cz", "br", "mx", "page", "site", "online", "store", "shop",
    "tech", "cloud", "blog", "news", "link", "live",
];

/// Known two-part `.tr` domain suffixes.
const TR_SECOND_LEVEL: &[&str] = &[
    "com", "org", "net", "gov", "edu", "k12", "gen", "web", "av", "bel",
];

/// Returns the full URL to open when `q` looks like a web address.
pub fn detect(q: &str) -> Option<String> {
    let q = q.trim();
    if q.is_empty() || q.chars().any(char::is_whitespace) {
        return None;
    }

    // Explicit http:// or https:// scheme needs a valid host (including single-label intranet hosts) and port.
    for prefix in ["https://", "http://"] {
        if let Some(head) = q.get(..prefix.len())
            && head.eq_ignore_ascii_case(prefix)
        {
            let rest = &q[prefix.len()..];
            let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
            let (host, port) = split_host_port(authority)?;
            if !port_ok(port) {
                return None;
            }
            if is_ipv4(host) || has_valid_labels(host, 1) {
                return Some(q.to_string());
            }
            return None;
        }
    }

    // Addresses starting with www. require at least three labels (e.g. www.example.com).
    if let Some(head) = q.get(..4)
        && head.eq_ignore_ascii_case("www.")
    {
        let authority = q.split(['/', '?', '#']).next().unwrap_or("");
        let (host, port) = split_host_port(authority)?;
        if host.len() > 4 && has_valid_labels(host, 3) && port_ok(port) {
            return Some(format!("https://{q}"));
        }
        return None;
    }

    let authority = q.split(['/', '?', '#']).next().unwrap_or("");
    let (host, port) = split_host_port(authority)?;
    if !port_ok(port) {
        return None;
    }

    // Local development hosts default to plain HTTP.
    if host.eq_ignore_ascii_case("localhost") {
        return Some(format!("http://{q}"));
    }

    if is_ipv4(host) {
        return Some(format!("http://{q}"));
    }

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
        Some(p) => !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) && p.parse::<u16>().is_ok_and(|n| n > 0),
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

fn has_valid_labels(host: &str, min_labels: usize) -> bool {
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
    count >= min_labels
}

fn is_domain_with_known_tld(host: &str) -> bool {
    if !has_valid_labels(host, 2) {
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
    fn common_web_addresses_and_local_hosts_are_recognised() {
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
    fn file_names_numbers_and_broken_addresses_are_not_links() {
        for input in [
            "",
            "   ",
            "http://",
            "https://",
            "www.",
            "256.1.1.1",
            "192.168.1.10:99999",
            "main.rs",
            "notes.md",
            "turanium.exe",
            "report.pdf",
            "1.5",
            "3.14",
            "hello world",
            "github.com /search",
            "-abc.com",
            "abc-.com",
        ] {
            assert_eq!(detect(input), None, "{input:?}");
        }
    }

    #[test]
    fn a_file_name_is_not_a_link() {
        for input in ["main.rs", "notes.md", "Cargo.toml", "app.py", "index.html", "a.b", "v1.2.3", "user@host.com", "C:\\x.com", "foo:bar.com"] {
            assert_eq!(detect(input), None, "{input:?}");
        }
    }

    #[test]
    fn schemes_and_hosts_are_matched_without_regard_to_case() {
        assert_eq!(detect("HTTPS://Example.com").as_deref(), Some("HTTPS://Example.com"));
        assert_eq!(detect("WWW.Example.com").as_deref(), Some("https://WWW.Example.com"));
        assert_eq!(detect("LOCALHOST:80").as_deref(), Some("http://LOCALHOST:80"));
        assert_eq!(detect("Github.COM").as_deref(), Some("https://Github.COM"));
    }

    #[test]
    fn odd_input_never_panics() {
        for input in ["ü", "www.ü", "https://ü", "çç.com:", "localhost:", "http://:80", "....", "a.\u{307}", "😀.com", "www.😀"] {
            let _ = detect(input);
        }
    }

    /// Extensions that collide with common file names (`sh`, `so`, `pl`, `in`,
    /// `it`, `no`) are not links as bare domains, but still open with a scheme
    /// or `www.` prefix.
    #[test]
    fn script_and_library_names_are_not_links() {
        for input in ["build.sh", "lib.so", "report.pl", "data.in", "notes.it", "config.no"] {
            assert_eq!(detect(input), None, "{input:?}");
        }
        assert_eq!(detect("https://build.sh").as_deref(), Some("https://build.sh"));
        assert_eq!(detect("http://example.pl/docs").as_deref(), Some("http://example.pl/docs"));
        assert_eq!(detect("www.example.sh").as_deref(), Some("https://www.example.sh"));
        assert_eq!(detect("www.example.it").as_deref(), Some("https://www.example.it"));
        assert_eq!(detect("www.foo"), None);
        assert_eq!(detect("http://:80"), None);
        assert_eq!(detect("http://localhost:0"), None);
    }
}
