//! Address-bar input normalization, search URLs and link resolution.

use std::path::Path;
use url::Url;

pub const HOME_URL: &str = "feather://home";
pub const BOOKMARKS_URL: &str = "feather://bookmarks";
pub const HISTORY_URL: &str = "feather://history";
pub const SEARCH_PREFIX: &str = "https://lite.duckduckgo.com/lite/?q=";

/// Percent-encode a search query (UTF-8). Spaces become `%20`.
pub fn percent_encode_query(query: &str) -> String {
    let mut out = String::with_capacity(query.len() * 2);
    for byte in query.as_bytes() {
        match *byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(*byte as char),
            b' ' => out.push_str("%20"),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

pub fn search_url(query: &str) -> String {
    format!("{SEARCH_PREFIX}{}", percent_encode_query(query.trim()))
}

fn host_like(host: &str) -> bool {
    if host.is_empty() || host.chars().any(char::is_whitespace) {
        return false;
    }
    let lower = host.to_ascii_lowercase();
    if lower == "localhost" || lower.starts_with("localhost:") || lower == "127.0.0.1" || lower.starts_with("127.0.0.1:") {
        return true;
    }
    if lower.starts_with('[') {
        return lower.contains("]:") || lower.ends_with(']');
    }
    // Strip a port, if present.
    let name = lower.split(':').next().unwrap_or("");
    if name.is_empty() || name.starts_with('.') || name.ends_with('.') || !name.contains('.') {
        return false;
    }
    name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')
        && !name.contains("..")
        && name.rsplit('.').next().is_some_and(|tld| tld.len() >= 2 && tld.chars().all(|c| c.is_ascii_alphabetic()))
}

/// Turn whatever the user typed into a URL to load.
///
/// * `example.com` -> `https://example.com/`
/// * `localhost:3000` -> `http://localhost:3000/`
/// * `C:\page.html` or a path that exists -> `file:///...`
/// * anything else -> DuckDuckGo Lite search
pub fn normalize_input(raw: &str) -> Option<String> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    let lower = s.to_ascii_lowercase();
    if lower == "home" || lower == "about:home" || lower == HOME_URL {
        return Some(HOME_URL.to_string());
    }

    // Existing local path (absolute, or relative to the working directory).
    let path = Path::new(s);
    if !s.contains('\n') && (path.is_absolute() || (s.contains(std::path::MAIN_SEPARATOR) && !s.contains('.')) || s.ends_with(".html") || s.ends_with(".htm")) {
        if path.exists() {
            if let Ok(abs) = std::fs::canonicalize(path) {
                let abs = abs.to_string_lossy();
                let trimmed = abs.strip_prefix(r"\\?\").unwrap_or(&abs);
                if let Ok(url) = Url::from_file_path(trimmed) {
                    return Some(url.to_string());
                }
            }
        }
    }

    // Explicit scheme.
    if let Ok(url) = Url::parse(s) {
        match url.scheme() {
            "http" | "https" | "file" => return Some(url.to_string()),
            "feather" => match url.host_str() {
                Some("home") => return Some(HOME_URL.to_string()),
                Some("bookmarks") => return Some(BOOKMARKS_URL.to_string()),
                Some("history") => return Some(HISTORY_URL.to_string()),
                None if url.path() == "home" => return Some(HOME_URL.to_string()),
                _ => {}
            },
            _ => {}
        }
    }

    // A bare host without a scheme.
    let authority = s.split(['/', '?', '#']).next().unwrap_or("");
    if host_like(authority) {
        let scheme = if authority.eq_ignore_ascii_case("localhost")
            || authority.to_ascii_lowercase().starts_with("localhost:")
            || authority.starts_with("127.0.0.1")
            || authority.starts_with("[")
        {
            "http"
        } else {
            "https"
        };
        if let Ok(url) = Url::parse(&format!("{scheme}://{s}")) {
            return Some(url.to_string());
        }
    }

    Some(search_url(s))
}

/// Resolve an `<a href>` against the page URL. Only schemes Feather can render are kept.
pub fn resolve_link(base: &str, href: &str) -> Option<String> {
    let href = href.trim();
    if href.is_empty() || href.starts_with('#') && href.len() == 1 {
        return None;
    }
    let lower = href.to_ascii_lowercase();
    if lower.starts_with("javascript:") || lower.starts_with("mailto:") || lower.starts_with("tel:") || lower.starts_with("data:") || lower.starts_with("blob:") {
        return None;
    }
    let base_url = Url::parse(base).ok()?;
    let joined = base_url.join(href).ok()?;
    match joined.scheme() {
        "http" | "https" | "file" | "feather" => Some(joined.to_string()),
        _ => None,
    }
}

pub fn scheme_of(url: &str) -> &str {
    url.split_once("://").map(|(scheme, _)| scheme).unwrap_or("")
}

pub fn is_web_url(url: &str) -> bool {
    Url::parse(url).map(|u| matches!(u.scheme(), "http" | "https")).unwrap_or(false)
}

pub fn is_file_url(url: &str) -> bool {
    Url::parse(url).map(|u| u.scheme() == "file").unwrap_or(false)
}

/// Short host label for the status bar and window chrome.
pub fn display_host(url: &str) -> String {
    match Url::parse(url) {
        Ok(u) if u.scheme() == "feather" => match u.host_str() {
            Some("bookmarks") => "Feather bookmarks".to_string(),
            Some("history") => "Feather history".to_string(),
            _ => "Feather home".to_string(),
        },
        Ok(u) if u.scheme() == "file" => u
            .to_file_path()
            .ok()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
            .unwrap_or_else(|| "Local file".to_string()),
        Ok(u) => {
            let host = u.host_str().unwrap_or("").trim_start_matches("www.").to_string();
            if host.is_empty() {
                u.scheme().to_string()
            } else {
                host
            }
        }
        Err(_) => String::new(),
    }
}

/// The same document, ignoring any `#fragment`.
pub fn without_fragment(url: &str) -> String {
    match Url::parse(url) {
        Ok(mut u) => {
            u.set_fragment(None);
            u.to_string()
        }
        Err(_) => url.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_queries_are_encoded() {
        assert_eq!(
            search_url("rust browser & ram"),
            "https://lite.duckduckgo.com/lite/?q=rust%20browser%20%26%20ram"
        );
        assert_eq!(percent_encode_query("café"), "caf%C3%A9");
    }

    #[test]
    fn domains_become_https_urls() {
        assert_eq!(normalize_input("example.com").as_deref(), Some("https://example.com/"));
        assert_eq!(normalize_input("  https://example.com/a?b=1 ").as_deref(), Some("https://example.com/a?b=1"));
        assert_eq!(normalize_input("localhost:8080/test").as_deref(), Some("http://localhost:8080/test"));
        assert_eq!(normalize_input("127.0.0.1:9000").as_deref(), Some("http://127.0.0.1:9000/"));
    }

    #[test]
    fn plain_words_become_a_search() {
        let url = normalize_input("how much ram does rust use").unwrap();
        assert!(url.starts_with(SEARCH_PREFIX));
        assert!(url.contains("how%20much%20ram"));
        assert_eq!(normalize_input("   "), None);
    }

    #[test]
    fn home_aliases_work() {
        assert_eq!(normalize_input("home").as_deref(), Some(HOME_URL));
        assert_eq!(normalize_input("about:home").as_deref(), Some(HOME_URL));
        assert_eq!(normalize_input("feather://home").as_deref(), Some(HOME_URL));
    }

    #[test]
    fn library_addresses_are_preserved() {
        assert_eq!(normalize_input("feather://bookmarks").as_deref(), Some(BOOKMARKS_URL));
        assert_eq!(normalize_input("feather://history").as_deref(), Some(HISTORY_URL));
        assert_eq!(normalize_input("feather://elsewhere").as_deref().map(|u| u.starts_with(SEARCH_PREFIX)), Some(true));
    }

    #[test]
    fn library_addresses_have_readable_labels() {
        assert_eq!(display_host("feather://bookmarks"), "Feather bookmarks");
        assert_eq!(display_host("feather://history"), "Feather history");
        assert_eq!(display_host("feather://home"), "Feather home");
    }

    #[test]
    fn unsupported_schemes_are_not_executed() {
        let url = normalize_input("javascript:alert(1)").unwrap();
        assert!(url.starts_with(SEARCH_PREFIX));
    }

    #[test]
    fn links_resolve_relative_to_the_page() {
        assert_eq!(
            resolve_link("https://example.com/docs/start.html", "../guide.html").as_deref(),
            Some("https://example.com/guide.html")
        );
        assert_eq!(resolve_link("https://example.com/", "javascript:void(0)"), None);
        assert_eq!(resolve_link("https://example.com/", "mailto:a@b.c"), None);
        assert_eq!(resolve_link("https://example.com/", "#").as_deref(), None);
    }

    #[test]
    fn display_host_hides_www() {
        assert_eq!(display_host("https://www.example.com/x"), "example.com");
        assert_eq!(display_host("feather://home"), "Feather home");
    }
}
