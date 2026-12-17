//! Network and local-file loading. Everything here is blocking and runs on a
//! worker thread; the UI thread never waits for the network.

use std::io::Read;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use encoding_rs::{Encoding, UTF_8, WINDOWS_1252};
use url::Url;

use crate::extract;
use crate::home::HOME_HTML;
use crate::model::{Block, BlockKind, Page, PageStats, Span, SpanStyle};
use crate::urls;

/// Hard cap on downloaded / read bytes before decoding. Keeps memory bounded
/// and protects against huge pages or decompression bombs.
pub const MAX_BODY_BYTES: usize = 8 * 1024 * 1024;

pub const USER_AGENT: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) FeatherLite/0.1 Safari/537.36";

const ACCEPT: &str = "text/html,application/xhtml+xml,text/plain;q=0.9,application/json;q=0.6,*/*;q=0.1";

#[derive(Debug, Clone)]
pub struct LoadedPage {
    pub page: Page,
    pub note: Option<String>,
}

fn agent() -> Result<&'static ureq::Agent, String> {
    static AGENT: OnceLock<Result<ureq::Agent, String>> = OnceLock::new();
    let result = AGENT.get_or_init(|| {
        // ureq only uses native-tls when it is passed explicitly; enabling the
        // Cargo feature alone is not enough.
        let connector = ureq::native_tls::TlsConnector::new()
            .map_err(|_| "Feather Lite couldn't initialize HTTPS support on this system.".to_string())?;
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(8))
            .timeout_read(Duration::from_secs(12))
            .timeout_write(Duration::from_secs(12))
            .timeout(Duration::from_secs(25))
            .redirects(8)
            .user_agent(USER_AGENT)
            .tls_connector(std::sync::Arc::new(connector))
            .build();
        Ok(agent)
    });
    match result {
        Ok(agent) => Ok(agent),
        Err(message) => Err(message.clone()),
    }
}

pub fn home_page() -> Page {
    let mut page = extract::extract_html(HOME_HTML, urls::HOME_URL);
    page.stats = PageStats {
        source_bytes: HOME_HTML.len(),
        ..page.stats
    };
    page.stats.load_ms = 0;
    page.stats.status = 200;
    page
}

/// Load any URL accepted by Feather Lite. Errors are human-readable sentences
/// suitable for an in-app notice page.
pub fn load(url: &str) -> Result<LoadedPage, String> {
    let parsed = Url::parse(url).map_err(|_| "That address isn't a valid URL.".to_string())?;
    match parsed.scheme() {
        "feather" => {
            if parsed.host_str() == Some("home") || parsed.path().trim_matches('/') == "home" {
                Ok(LoadedPage {
                    page: home_page(),
                    note: None,
                })
            } else if parsed.host_str() == Some("bookmarks") {
                load_library(
                    "bookmarks.html",
                    "feather://bookmarks",
                    "No imported bookmarks are on disk yet. Run tools\\import_brave.py to bring your Brave bookmarks across.",
                )
            } else if parsed.host_str() == Some("history") {
                load_library(
                    "history.html",
                    "feather://history",
                    "No imported history is on disk yet. Run tools\\import_brave.py to bring your Brave history across.",
                )
            } else {
                Err("That Feather address doesn't exist.".to_string())
            }
        }
        "file" => load_file(&parsed),
        "http" | "https" => load_http(&parsed),
        other => Err(format!("Feather Lite can't open \"{other}:\" addresses.")),
    }
}

/// Find a generated library file (`bookmarks.html`, `history.html`).
///
/// Looks next to the executable first (`dist\data\...`), then walks up the
/// directory tree checking both `data\` and `dist\data\`, so the debug and
/// release builds in `target\` also find the files created by the importer.
fn library_file(name: &str) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let exe = std::fs::canonicalize(&exe).unwrap_or(exe);
    let mut dir = exe.parent()?.to_path_buf();
    for _ in 0..5 {
        for candidate in [dir.join("data").join(name), dir.join("dist").join("data").join(name)] {
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        if !dir.pop() {
            break;
        }
    }
    let fallback = std::env::current_dir().ok()?.join("data").join(name);
    fallback.is_file().then_some(fallback)
}

/// Load an imported local library page under its `feather://` address, so the
/// address bar, history and reload all treat it like any other built-in page.
fn load_library(name: &str, virtual_url: &str, missing_message: &str) -> Result<LoadedPage, String> {
    let Some(path) = library_file(name) else {
        return Err(missing_message.to_string());
    };
    let started = Instant::now();
    let metadata = std::fs::metadata(&path).map_err(|_| missing_message.to_string())?;
    if metadata.len() > MAX_BODY_BYTES as u64 {
        return Err(format!(
            "The imported library file is larger than Feather Lite's {} MB limit.",
            MAX_BODY_BYTES / (1024 * 1024)
        ));
    }
    let bytes = std::fs::read(&path).map_err(|_| missing_message.to_string())?;
    let elapsed = started.elapsed().as_millis() as u64;
    finish_loaded(&bytes, "text/html", virtual_url, 200, elapsed)
}

fn load_http(url: &Url) -> Result<LoadedPage, String> {
    let started = Instant::now();
    let request = agent()?
        .get(url.as_str())
        .set("Accept", ACCEPT)
        .set("Accept-Language", "en-US,en;q=0.8");

    let response = match request.call() {
        Ok(response) => response,
        // Keep HTTP error pages if the server sent a body worth reading.
        Err(ureq::Error::Status(_, response)) => response,
        Err(error) => return Err(friendly_transport_error(&error)),
    };

    let status = response.status();
    let final_url = response.get_url().to_string();
    let content_type = response.header("content-type").unwrap_or("").to_ascii_lowercase();

    let mut body = Vec::new();
    let read_result = response
        .into_reader()
        .take((MAX_BODY_BYTES + 1) as u64)
        .read_to_end(&mut body);
    if let Err(error) = read_result {
        return Err(if error.kind() == std::io::ErrorKind::InvalidData {
            "The server sent data that couldn't be decoded or decompressed.".to_string()
        } else {
            "The connection was interrupted while the page was loading.".to_string()
        });
    }
    if body.len() > MAX_BODY_BYTES {
        return Err(format!(
            "That page is larger than Feather Lite's {} MB limit for HTML. It was not loaded.",
            MAX_BODY_BYTES / (1024 * 1024)
        ));
    }

    let elapsed = started.elapsed().as_millis() as u64;
    finish_loaded(&body, &content_type, &final_url, status, elapsed)
}

fn load_file(url: &Url) -> Result<LoadedPage, String> {
    let path = url
        .to_file_path()
        .map_err(|_| "That local file address isn't supported.".to_string())?;
    let started = Instant::now();
    let metadata = std::fs::metadata(&path).map_err(|_| "That file doesn't exist or can't be read.".to_string())?;
    if metadata.is_dir() {
        return Err("That path is a folder, not a web page.".to_string());
    }
    if metadata.len() > MAX_BODY_BYTES as u64 {
        return Err(format!(
            "That file is larger than Feather Lite's {} MB limit.",
            MAX_BODY_BYTES / (1024 * 1024)
        ));
    }
    let bytes = std::fs::read(&path).map_err(|error| match error.kind() {
        std::io::ErrorKind::PermissionDenied => "Windows denied permission to read that file.".to_string(),
        _ => "That file couldn't be read.".to_string(),
    })?;

    let extension = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let mime = match extension.as_str() {
        "html" | "htm" | "xhtml" => "text/html",
        "txt" | "md" | "markdown" | "json" | "xml" | "css" | "js" | "rs" | "toml" | "log" | "csv" | "yaml" | "yml" => {
            "text/plain"
        }
        _ => "",
    };

    let text = decode_body(&bytes, "");
    if mime.is_empty() && !looks_like_html(&text, "") {
        return Err("Feather Lite can only open HTML and plain-text local files.".to_string());
    }

    let final_url = Url::from_file_path(&path)
        .map_err(|_| "That local file path couldn't be converted to a URL.".to_string())?
        .to_string();
    let elapsed = started.elapsed().as_millis() as u64;
    finish_loaded(&bytes, mime, &final_url, 200, elapsed)
}

fn finish_loaded(body: &[u8], content_type: &str, final_url: &str, status: u16, elapsed_ms: u64) -> Result<LoadedPage, String> {
    let mime = content_type.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    let text = decode_body(body, content_type);
    let is_html_mime = mime == "text/html" || mime == "application/xhtml+xml";
    let is_html = is_html_mime || looks_like_html(&text, &mime);

    if status == 204 {
        return Err("The server returned an empty response (HTTP 204).".to_string());
    }

    if is_html {
        let mut page = extract::extract_html(&text, final_url);
        page.url = final_url.to_string();
        let has_readable_text = page.blocks.iter().any(|block| {
            block.kind != BlockKind::Rule
                && block
                    .spans
                    .iter()
                    .any(|span| span.text.chars().any(|c| !c.is_whitespace()))
        });
        if !has_readable_text {
            let mut notice = Page::notice(
                final_url,
                "No readable text found",
                "This page didn't contain any article text Feather Lite could extract. The site probably builds its content with JavaScript, or the page is empty.",
            );
            notice.stats.status = status;
            notice.stats.source_bytes = body.len();
            notice.stats.load_ms = elapsed_ms;
            return Ok(LoadedPage {
                page: notice,
                note: (status >= 400).then(|| format!("HTTP {status}")),
            });
        }
        page.stats = PageStats {
            source_bytes: body.len(),
            text_bytes: page.stats.text_bytes,
            text_chars: page.stats.text_chars,
            load_ms: elapsed_ms,
            status,
        };
        return Ok(LoadedPage {
            page,
            note: (status >= 400).then(|| format!("HTTP {status}")),
        });
    }

    let is_plain = mime == "text/plain"
        || mime == "application/json"
        || mime == "application/xml"
        || mime == "text/xml"
        || mime == "application/javascript"
        || mime == "text/javascript"
        || mime == "text/css"
        || mime == "text/csv"
        || mime.ends_with("+xml");
    if is_plain {
        if text.trim().is_empty() {
            return Err(if status >= 400 {
                format!("The server returned HTTP {status} with an empty page.")
            } else {
                "The server returned an empty page.".to_string()
            });
        }
        let title = urls::display_host(final_url);
        let title = if title.is_empty() { "Plain text" } else { &title };
        let mut page = Page::plain_text(final_url, title, &text);
        page.url = final_url.to_string();
        page.stats = PageStats {
            source_bytes: body.len(),
            text_bytes: page.stats.text_bytes,
            text_chars: page.stats.text_chars,
            load_ms: elapsed_ms,
            status,
        };
        return Ok(LoadedPage {
            page,
            note: (status >= 400).then(|| format!("HTTP {status}")),
        });
    }

    if status >= 400 && body.is_empty() {
        return Err(format!("The server returned HTTP {status} with an empty page."));
    }
    let label = if mime.is_empty() { "unknown".to_string() } else { mime };
    Err(format!(
        "This address returned {label} content, which Feather Lite's reader can't display. Use Open to view it in your default browser."
    ))
}

fn looks_like_html(text: &str, mime: &str) -> bool {
    let sniffable = mime.is_empty() || mime == "text/plain" || mime == "application/octet-stream";
    if !sniffable {
        return false;
    }
    let head: String = text.chars().take(600).collect::<String>().to_ascii_lowercase();
    let trimmed = head.trim_start();
    trimmed.starts_with("<!doctype html") || trimmed.starts_with("<html") || head.contains("<body") || head.contains("<head")
}

fn decode_body(body: &[u8], content_type: &str) -> String {
    if let Some((encoding, _)) = Encoding::for_bom(body) {
        let (text, _, _) = encoding.decode(body);
        return text.into_owned();
    }
    let encoding = charset_from_content_type(content_type)
        .or_else(|| charset_from_meta(body))
        .unwrap_or(UTF_8);
    let (text, _, _) = encoding.decode(body);
    text.into_owned()
}

fn charset_from_content_type(content_type: &str) -> Option<&'static Encoding> {
    for part in content_type.split(';').skip(1) {
        if let Some((key, value)) = part.split_once('=') {
            if key.trim().eq_ignore_ascii_case("charset") {
                let label = value.trim().trim_matches(['"', '\'']);
                if let Some(encoding) = Encoding::for_label(label.as_bytes()) {
                    return Some(encoding);
                }
            }
        }
    }
    None
}

fn charset_from_meta(body: &[u8]) -> Option<&'static Encoding> {
    let prefix = &body[..body.len().min(4096)];
    let text = String::from_utf8_lossy(prefix).to_ascii_lowercase();
    let index = text.find("charset=")?;
    let rest = &text[index + "charset=".len()..];
    let label: String = rest
        .trim_start_matches(['"', '\''])
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':'))
        .collect();
    if label.is_empty() {
        return None;
    }
    Encoding::for_label(label.as_bytes())
}

fn friendly_transport_error(error: &ureq::Error) -> String {
    if std::env::var_os("FEATHER_DEBUG_NET").is_some() {
        eprintln!("feather-lite network error: {error:?}");
    }
    let lower = error.to_string().to_ascii_lowercase();
    if lower.contains("dns") || lower.contains("resolve") || lower.contains("name or service") {
        "Couldn't find that site. Check the address for typos and your internet connection, then try again.".to_string()
    } else if lower.contains("timed out") || lower.contains("timeout") {
        "The site took too long to respond. Check your connection and try again.".to_string()
    } else if lower.contains("certificate") || lower.contains("tls") || lower.contains("ssl") || lower.contains("handshake") {
        "The site's HTTPS certificate couldn't be verified, so Feather Lite stopped loading it.".to_string()
    } else if lower.contains("refused") {
        "The site refused the connection. It may be down, or the port may be wrong.".to_string()
    } else if lower.contains("redirect") {
        "The site redirected too many times and gave up.".to_string()
    } else if lower.contains("reset") || lower.contains("connection") || lower.contains("broken pipe") {
        "The connection was interrupted while the page was loading.".to_string()
    } else {
        "The page couldn't be loaded. Check your internet connection and the address, then try again.".to_string()
    }
}

/// Decode bytes for raw local previews (used by tests and future features).
#[allow(dead_code)]
pub fn decode_text_lossy(body: &[u8]) -> String {
    match std::str::from_utf8(body) {
        Ok(text) => text.to_string(),
        Err(_) => {
            let (text, _, _) = WINDOWS_1252.decode(body);
            text.into_owned()
        }
    }
}

/// Convenience constructor for a readable "local preview" placeholder block.
#[allow(dead_code)]
pub fn plain_block(text: &str) -> Block {
    Block::new(
        BlockKind::Paragraph,
        vec![Span {
            text: text.to_string(),
            style: SpanStyle::default(),
        }],
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread::{self, JoinHandle};

    fn http_response(status: &str, content_type: &str, body: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(format!("HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes());
        out.extend_from_slice(body);
        out
    }

    fn serve(responses: Vec<Vec<u8>>) -> (String, JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let handle = thread::spawn(move || {
            for response in responses {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = Vec::new();
                let mut buf = [0u8; 2048];
                loop {
                    let n = stream.read(&mut buf).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    request.extend_from_slice(&buf[..n]);
                    if request.windows(4).any(|w| w == b"\r\n\r\n") || request.len() > 16 * 1024 {
                        break;
                    }
                }
                let _ = stream.write_all(&response);
                let _ = stream.flush();
            }
        });
        (format!("http://{address}"), handle)
    }

    #[test]
    fn http_pages_are_extracted_and_relative_links_resolved() {
        let html = b"<html><head><title>Local Test</title></head><body><main><h1>Hello</h1><p>Read <a href='/next'>next</a>.</p></main></body></html>";
        let (base, server) = serve(vec![http_response("200 OK", "text/html; charset=utf-8", html)]);
        let loaded = load(&format!("{base}/page")).unwrap();
        server.join().unwrap();
        assert_eq!(loaded.page.title, "Local Test");
        assert_eq!(loaded.page.url, format!("{base}/page"));
        assert!(loaded.page.blocks.iter().any(|b| b.text() == "Hello"));
        let link_idx = loaded.page.blocks.iter().flat_map(|b| &b.spans).find_map(|s| s.style.link).unwrap();
        assert_eq!(loaded.page.links[link_idx], format!("{base}/next"));
        assert_eq!(loaded.page.stats.status, 200);
        assert_eq!(loaded.page.stats.source_bytes, html.len());
        assert!(loaded.page.stats.text_bytes > 0);
    }

    #[test]
    fn redirects_update_the_final_url() {
        let redirect = b"HTTP/1.1 302 Found\r\nLocation: /final\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec();
        let html = http_response("200 OK", "text/html", b"<html><head><title>Final</title></head><body><article><p>Arrived after a redirect with plenty of readable words so it is definitely selected as the main article.</p></article></body></html>");
        let (base, server) = serve(vec![redirect, html]);
        let loaded = load(&format!("{base}/start")).unwrap();
        server.join().unwrap();
        assert_eq!(loaded.page.url, format!("{base}/final"));
        assert_eq!(loaded.page.title, "Final");
    }

    #[test]
    fn http_error_pages_keep_their_body_and_status() {
        let (base, server) = serve(vec![http_response("404 Not Found", "text/plain; charset=utf-8", b"Nothing here")]);
        let loaded = load(&format!("{base}/missing")).unwrap();
        server.join().unwrap();
        assert_eq!(loaded.page.stats.status, 404);
        assert_eq!(loaded.note.as_deref(), Some("HTTP 404"));
        assert_eq!(loaded.page.plain_text_dump(), "Nothing here");
    }

    #[test]
    fn windows_1252_charset_is_decoded() {
        let body = b"<html><head><title>Caf\xe9</title></head><body><article><p>Cr\xe8me br\xfbl\xe9e with enough text to be selected as the main article content.</p></article></body></html>";
        let (base, server) = serve(vec![http_response("200 OK", "text/html; charset=windows-1252", body)]);
        let loaded = load(&format!("{base}/menu")).unwrap();
        server.join().unwrap();
        assert_eq!(loaded.page.title, "Café");
        assert!(loaded.page.plain_text_dump().contains("Crème brûlée"));
    }

    #[test]
    fn unsupported_content_types_are_rejected() {
        let (base, server) = serve(vec![http_response("200 OK", "application/pdf", b"%PDF-1.7 binary-ish")]);
        let error = load(&format!("{base}/file.pdf")).unwrap_err();
        server.join().unwrap();
        assert!(error.contains("application/pdf"));
        assert!(error.contains("Open"));
    }

    #[test]
    fn oversized_pages_are_rejected() {
        let mut body = vec![b'a'; MAX_BODY_BYTES + 64];
        body[..15].copy_from_slice(b"<html><body><p>");
        let (base, server) = serve(vec![http_response("200 OK", "text/html", &body)]);
        let error = load(&format!("{base}/huge")).unwrap_err();
        // The server may see a closed socket once we stop reading; either way the load must fail cleanly.
        let _ = server.join();
        assert!(error.contains("larger than"));
    }

    #[test]
    fn javascript_only_pages_get_a_helpful_notice() {
        let html = b"<html><head><title>App</title><script src='app.js'></script></head><body><div id='root'></div><noscript>Enable JavaScript</noscript></body></html>";
        let (base, server) = serve(vec![http_response("200 OK", "text/html", html)]);
        let loaded = load(&format!("{base}/app")).unwrap();
        server.join().unwrap();
        assert_eq!(loaded.page.blocks[0].text(), "No readable text found");
    }

    #[test]
    fn file_urls_load_and_resolve_relative_links() {
        let dir = std::env::temp_dir().join("opencode").join("feather-tests");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("page-{}.html", std::process::id()));
        std::fs::write(
            &path,
            "<html><head><title>Local File</title></head><body><article><h1>Offline</h1><p>See <a href='other.html'>the other page</a> and this long sentence that makes the article clearly the main content.</p></article></body></html>",
        )
        .unwrap();
        let url = Url::from_file_path(&path).unwrap().to_string();
        let loaded = load(&url).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(loaded.page.title, "Local File");
        let link_idx = loaded.page.blocks.iter().flat_map(|b| &b.spans).find_map(|s| s.style.link).unwrap();
        assert!(loaded.page.links[link_idx].ends_with("/other.html"));
        assert!(loaded.page.links[link_idx].starts_with("file:///"));
    }

    #[test]
    fn home_page_is_complete() {
        let loaded = load(urls::HOME_URL).unwrap();
        assert_eq!(loaded.page.title, "Feather Lite");
        assert!(loaded.page.links.len() >= 4);
    }
}
