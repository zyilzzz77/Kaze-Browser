use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicU16, Ordering};

use url::{Host, Url};

const SEARCH_BASE: &str = "https://duckduckgo.com/";
/// Bounded page-navigation budget shared by native adapters. Long identity
/// redirects and deep links are distinct from small search/chrome inputs.
pub const MAX_URL_BYTES: usize = 256 * 1024;
const MAX_SEARCH_URL_BYTES: usize = 8 * 1024;
const RESERVED_HOSTS: &[&str] = &[
    "asset.localhost",
    "ipc.localhost",
    "tauri.localhost",
    "zephium-onboarding.localhost",
];

fn is_reserved_host(host: &str) -> bool {
    let host = host.trim_end_matches('.');
    RESERVED_HOSTS
        .iter()
        .any(|reserved| host.eq_ignore_ascii_case(reserved))
}

/// Turn raw omnibox text into an allowed URL. Explicit but forbidden or
/// malformed URL-like input is rejected instead of being sent to the search
/// provider: a local file path or password-bearing URL must not become a
/// network query merely because native navigation policy blocks it.
pub fn classify(input: &str) -> Option<Url> {
    let s = input.trim();
    if s.is_empty() {
        return Url::parse("about:blank").ok();
    }
    match classify_input(s) {
        InputKind::Direct(url) | InputKind::Search(url) => Some(url),
        InputKind::Rejected => None,
    }
}

/// Whether the omnibox input will be treated as a web search rather than a URL.
pub fn is_query(input: &str) -> bool {
    let s = input.trim();
    !s.is_empty() && matches!(classify_input(s), InputKind::Search(_))
}

/// Converts an explicit browser-search request into the configured provider
/// URL without reinterpreting host-shaped text as navigation. Dangerous
/// absolute schemes, credentials, and local paths retain the omnibox's
/// exfiltration guard even when supplied by an extension search API.
pub fn search_query(input: &str) -> Option<Url> {
    let value = input.trim();
    if value.is_empty() || looks_like_local_path(value) {
        return None;
    }
    if has_leading_scheme_separator(value) || Url::parse(value).is_ok() {
        let parsed = Url::parse(value).ok()?;
        if !is_allowed(&parsed) && !opaque_search_phrase(value, &parsed) {
            return None;
        }
    }
    if !embedded_web_targets_allowed(value) {
        return None;
    }
    search_url(value)
}

enum InputKind {
    Direct(Url),
    Search(Url),
    Rejected,
}

/// Chromium / Edge WebView2 built-in PDF Viewer extension ID. Only this exact
/// extension origin may mount internal frames for PDF rendering; user-installed
/// extensions remain gated by per-profile installation grants.
pub const BUILTIN_PDF_VIEWER_EXTENSION_ID: &str = "mhjfbmdgcfjbbpaeojofohoefgiehjai";

/// Local document extensions that may be opened into a tab strictly from an
/// explicit user action (OS launch/single-instance hand-off, omnibox entry,
/// drag-and-drop, or file picker). Web pages are never allowed to navigate to
/// or embed `file://` URLs.
const LOCAL_DOCUMENT_EXTENSIONS: &[&str] = &["pdf", "htm", "html"];

/// Whether `target` is an internal frame URL owned by Chromium/Edge WebView2's
/// built-in PDF viewer extension (`chrome-extension://mhjfbmdgcfjbbpaeojofohoefgiehjai/...`).
pub fn is_builtin_pdf_viewer_frame(target: &str) -> bool {
    if target.len() > MAX_URL_BYTES {
        return false;
    }
    Url::parse(target)
        .ok()
        .is_some_and(|url| extension_document_id(&url) == Some(BUILTIN_PDF_VIEWER_EXTENSION_ID))
}

/// Whether `url` is a local `file://` document URL that may be opened from an
/// explicit user action (no credentials, no remote UNC/SMB host, no parent
/// directory traversal, and an explicitly allowed document extension).
pub fn is_local_document_url(url: &Url) -> bool {
    if url.scheme() != "file"
        || url.as_str().len() > MAX_URL_BYTES
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
    {
        return false;
    }
    if let Some(host) = url.host_str() {
        if !host.is_empty() && !host.eq_ignore_ascii_case("localhost") {
            return false;
        }
    }
    let Ok(path) = url.to_file_path() else {
        return false;
    };
    if !path.is_absolute()
        || path
            .components()
            .any(|part| matches!(part, std::path::Component::ParentDir))
    {
        return false;
    }
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            LOCAL_DOCUMENT_EXTENSIONS
                .iter()
                .any(|allowed| ext.eq_ignore_ascii_case(allowed))
        })
}

/// Detects raw `..` (or percent-encoded `%2e%2e`) path traversal segments
/// before `Url::parse` dot-normalizes them away.
fn has_parent_traversal_segment(raw: &str) -> bool {
    let lower = raw.to_ascii_lowercase();
    let without_query = lower.split(['?', '#']).next().unwrap_or(&lower);
    without_query
        .split(['/', '\\'])
        .any(|seg| matches!(seg, ".." | "%2e." | ".%2e" | "%2e%2e"))
}

/// String wrapper for [`is_local_document_url`].
pub fn is_local_document_str(target: &str) -> bool {
    if target.len() > MAX_URL_BYTES || has_parent_traversal_segment(target) {
        return false;
    }
    Url::parse(target).is_ok_and(|url| is_local_document_url(&url))
}

/// Normalized base URL (fragment stripped) for an authorized local document,
/// allowing intra-document PDF page/outline `#fragment` jumps while denying
/// navigation to any other local file.
pub fn local_document_base(target: &str) -> Option<String> {
    if target.len() > MAX_URL_BYTES || has_parent_traversal_segment(target) {
        return None;
    }
    let mut url = Url::parse(target).ok()?;
    if !is_local_document_url(&url) {
        return None;
    }
    url.set_fragment(None);
    Some(url.to_string())
}

/// Converts an explicit user-supplied `file://` URL or absolute local file path
/// (optionally wrapped in matching double quotes) into a canonical `file:///`
/// URL when it names an allowed local document (`.pdf`, `.htm`, `.html`).
pub fn local_document_from_input(input: &str) -> Option<Url> {
    let trimmed = input.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_URL_BYTES || has_parent_traversal_segment(trimmed)
    {
        return None;
    }
    let unquoted = trimmed
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .unwrap_or(trimmed)
        .trim();
    if unquoted.is_empty() {
        return None;
    }
    if let Ok(url) = Url::parse(unquoted) {
        if is_local_document_url(&url) {
            return Some(url);
        }
    }
    if !looks_like_local_path(unquoted) {
        return None;
    }
    let path = std::path::Path::new(unquoted);
    if !path.is_absolute()
        || path
            .components()
            .any(|part| matches!(part, std::path::Component::ParentDir))
    {
        return None;
    }
    let url = Url::from_file_path(path).ok()?;
    is_local_document_url(&url).then_some(url)
}

fn classify_input(s: &str) -> InputKind {
    // Explicit local document paths (`.pdf`, `.htm`, `.html`) open directly as
    // `file:///` URLs. Any other path-shaped input is rejected and never
    // disclosed to a remote search provider.
    if looks_like_local_path(s) {
        return local_document_from_input(s).map_or(InputKind::Rejected, InputKind::Direct);
    }
    if looks_like_host(s) || bare_host_with_port(s) {
        return Url::parse(&format!("https://{s}"))
            .ok()
            .filter(is_allowed)
            .map_or(InputKind::Rejected, InputKind::Direct);
    }

    // Absolute targets remain navigation intent, including file:, data: and
    // javascript:. Only explicit prose/search prefixes such as TypeError or
    // site are reconsidered as search when followed by a phrase. Arbitrary
    // custom protocols retain refusal instead of exposing their payloads.
    // A malformed leading scheme:// also remains an explicit target.
    if has_leading_scheme_separator(s) {
        if has_parent_traversal_segment(s)
            && s.get(..7)
                .is_some_and(|p| p.eq_ignore_ascii_case("file://"))
        {
            return InputKind::Rejected;
        }
        return Url::parse(s)
            .ok()
            .filter(|url| is_browser_target(url) || is_local_document_url(url))
            .map_or(InputKind::Rejected, InputKind::Direct);
    }
    if let Ok(parsed) = Url::parse(s) {
        if is_browser_target(&parsed) || is_local_document_url(&parsed) {
            return InputKind::Direct(parsed);
        }
        if !opaque_search_phrase(s, &parsed) {
            return InputKind::Rejected;
        }
    }
    if !embedded_web_targets_allowed(s) {
        return InputKind::Rejected;
    }

    search_url(s).map_or(InputKind::Rejected, InputKind::Search)
}

// These application names avoid ambiguity with a numeric host:port. Opaque
// phrases search only the explicit prose prefixes below, never arbitrary
// registered or unknown application protocols.
const EXPLICIT_APP_SCHEMES: &[&str] = &[
    "mailto",
    "tel",
    "sms",
    "facetime",
    "facetime-audio",
    "slack",
    "msteams",
    "zoommtg",
    "steam",
    "ssh",
    "git",
    "vscode",
];

fn explicit_non_search_scheme(scheme: &str) -> bool {
    NOT_FOR_APPS.contains(&scheme)
        || EXPLICIT_APP_SCHEMES.contains(&scheme)
        || scheme.starts_with("zephium")
}

const PROSE_SEARCH_PREFIXES: &[&str] = &[
    "typeerror",
    "referenceerror",
    "syntaxerror",
    "rangeerror",
    "urierror",
    "evalerror",
    "aggregateerror",
    "error",
    "site",
    "define",
    "re",
];

fn opaque_search_phrase(value: &str, parsed: &Url) -> bool {
    value.contains(char::is_whitespace)
        && parsed.cannot_be_a_base()
        && PROSE_SEARCH_PREFIXES.contains(&parsed.scheme())
}

fn bare_host_with_port(value: &str) -> bool {
    if value.contains(char::is_whitespace) {
        return false;
    }
    let authority = value.split(['/', '?', '#']).next().unwrap_or(value);
    let Some((host, port)) = authority.rsplit_once(':') else {
        return false;
    };
    !host.is_empty()
        && (!host
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte == b'.')
            || host.parse::<std::net::Ipv4Addr>().is_ok())
        && !host.contains([':', '@'])
        && !explicit_non_search_scheme(&host.to_ascii_lowercase())
        && !port.is_empty()
        && port.bytes().all(|byte| byte.is_ascii_digit())
        && port.parse::<u16>().is_ok()
        && match url::Host::parse(host) {
            Ok(url::Host::Domain(_)) => true,
            Ok(url::Host::Ipv4(_)) => host.parse::<std::net::Ipv4Addr>().is_ok(),
            _ => false,
        }
}

fn search_url(value: &str) -> Option<Url> {
    if value.len() > MAX_SEARCH_URL_BYTES {
        return None;
    }
    let mut url = Url::parse(SEARCH_BASE).ok()?;
    url.query_pairs_mut().append_pair("q", value);
    // Percent-encoding can expand an otherwise bounded input. Apply the
    // native URL ceiling to the final request.
    (url.as_str().len() <= MAX_SEARCH_URL_BYTES && is_allowed(&url)).then_some(url)
}

/// A malformed absolute URL can fail `Url::parse` but still be target-shaped.
/// Only a valid scheme at the start counts; `compare https://example.com` is
/// prose and can remain a search query after its embedded target is checked.
fn has_leading_scheme_separator(value: &str) -> bool {
    let Some((scheme, _)) = value.split_once("://") else {
        return false;
    };
    valid_scheme(scheme)
}

fn valid_scheme(value: &str) -> bool {
    let mut bytes = value.bytes();
    matches!(bytes.next(), Some(first) if first.is_ascii_alphabetic())
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'-' | b'.'))
}

/// Search prose may contain ordinary HTTP(S) links, but must not turn a
/// password-bearing URL, local-file URL, app link, or malformed absolute target
/// into a remote search query. This keeps the original exfiltration boundary
/// while allowing normal text such as `compare https://a.example with ...`.
fn embedded_web_targets_allowed(value: &str) -> bool {
    let bytes = value.as_bytes();
    let mut offset = 0;
    while let Some(relative) = value[offset..].find("://") {
        let separator = offset + relative;
        let mut start = separator;
        while start > 0 {
            let byte = bytes[start - 1];
            if byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'-' | b'.') {
                start -= 1;
            } else {
                break;
            }
        }
        if start == separator || !bytes[start].is_ascii_alphabetic() {
            offset = separator + 3;
            continue;
        }
        let scheme = &value[start..separator];
        let end = value[separator + 3..]
            .find(char::is_whitespace)
            .map_or(value.len(), |relative| separator + 3 + relative);
        let candidate = value[start..end].trim_end_matches(|ch: char| {
            matches!(ch, ',' | ';' | '.' | '!' | ')' | ']' | '}' | '"' | '\'')
        });
        if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
            return false;
        }
        let Ok(url) = Url::parse(candidate) else {
            return false;
        };
        if !is_allowed(&url) {
            return false;
        }
        offset = separator + 3;
    }
    true
}

fn looks_like_local_path(s: &str) -> bool {
    s.starts_with('/')
        || s.starts_with("~/")
        || s.starts_with("./")
        || s.starts_with("../")
        || s.starts_with('\\')
        || matches!(
            s.as_bytes(),
            [drive, b':', b'\\' | b'/', ..] if drive.is_ascii_alphabetic()
        )
}

/// Whether a URL may commit. Blocks file, javascript, internal and external app
/// schemes; only http(s) and exact `about:blank` pass. Internal pseudo-hosts
/// and credentials are rejected even if a platform happens to expose them as
/// http(s).
pub fn is_allowed(url: &Url) -> bool {
    if url.as_str() == "about:blank" {
        return true;
    }
    matches!(url.scheme(), "http" | "https")
        && url.as_str().len() <= MAX_URL_BYTES
        && url.username().is_empty()
        && url.password().is_none()
        && url.host_str().is_some_and(|host| !is_reserved_host(host))
}

/// Whether an outside agent, such as a coding tool on this computer, may read
/// or drive the page at `url`: an ordinary web page, a developer's own
/// `localhost` included, and never one of the hosts the browser serves itself.
/// Wider than [`is_allowed`] only in that an address holding a user name is
/// still a page; it must not be shown with one.
pub fn outside_agent_may_see(url: &Url) -> bool {
    agent_may_see(url, OWN_SERVER_PORT.load(Ordering::Acquire))
}

/// Where the browser's own server for outside agents listens, or 0.
static OWN_SERVER_PORT: AtomicU16 = AtomicU16::new(0);

/// Keeps outside agents away from the browser's own server on this computer:
/// an app signs in there with a code meant for the person alone. 0 for none.
pub fn set_own_server_port(port: u16) {
    OWN_SERVER_PORT.store(port, Ordering::Release);
}

fn agent_may_see(url: &Url, own_port: u16) -> bool {
    matches!(url.scheme(), "http" | "https")
        && url.host_str().is_some_and(|host| !is_internal_host(host))
        && (own_port == 0
            || url.port_or_known_default() != Some(own_port)
            || !is_this_computer(url))
}

/// Every address that leads to a server on 127.0.0.1. The parser has already
/// brought numbers such as `0x7f.1` into their usual form.
fn is_this_computer(url: &Url) -> bool {
    let is_local = |ip: Ipv4Addr| ip.is_loopback() || ip.is_unspecified();
    match url.host() {
        Some(Host::Ipv4(ip)) => is_local(ip),
        Some(Host::Ipv6(ip)) => {
            ip.is_loopback() || ip.is_unspecified() || ip.to_ipv4_mapped().is_some_and(is_local)
        }
        Some(Host::Domain(name)) => {
            let name = name.trim_end_matches('.').to_ascii_lowercase();
            name == "localhost" || name.ends_with(".localhost")
        }
        None => false,
    }
}

/// The pseudo-hosts native schemes answer on, such as `kaze-media.localhost`
/// or legacy `zephium-media.localhost` on Windows. A new scheme of the
/// browser's own needs no entry here.
fn is_internal_host(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    is_reserved_host(&host)
        || host.strip_suffix(".localhost").is_some_and(|name| {
            name.split('.').any(|label| {
                label.starts_with("kaze")
                    || label.starts_with("zephium")
                    || matches!(label, "tauri" | "ipc")
            })
        })
}

/// Gate for page-initiated navigations (the engine hands us a resolved URL).
pub fn is_allowed_str(url: &str) -> bool {
    Url::parse(url).map(|u| is_allowed(&u)).unwrap_or(false)
}

/// Typed text read only as a web address, as when bookmarking one by hand:
/// `example.com/docs` is the page, while words that would be searched for in
/// the address field are not an address at all.
pub fn web_address(input: &str) -> Option<Url> {
    let input = input.trim();
    if input.is_empty() || input.len() > MAX_URL_BYTES {
        return None;
    }
    match classify_input(input) {
        InputKind::Direct(url) if matches!(url.scheme(), "http" | "https") && is_allowed(&url) => {
            Some(url)
        }
        _ => None,
    }
}

/// Addresses one hand-off from another application may carry.
pub const MAX_EXTERNAL_TARGETS: usize = 16;

/// An address handed to Zephium by another application: a clicked link, or
/// the command line of a launch (including an OS-launched local `.pdf`,
/// `.htm`, or `.html` document). Internal pages, scripts, and arbitrary files
/// remain strictly refused.
pub fn external_target(argument: &str) -> Option<Url> {
    if argument.len() > MAX_URL_BYTES {
        return None;
    }
    if let Some(url) = Url::parse(argument.trim())
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https") && is_allowed(url))
    {
        return Some(url);
    }
    local_document_from_input(argument)
}

/// A document a page builds for one of its own frames: an `about:srcdoc` or
/// `about:blank` frame, or one from `data:` or `blob:`. The engine keeps
/// these in the page's own origin rules; they are never a top-level page.
pub fn is_subframe_document(target: &str) -> bool {
    if target.len() > MAX_URL_BYTES {
        return false;
    }
    Url::parse(target).is_ok_and(|url| match url.scheme() {
        "about" => matches!(url.path(), "blank" | "srcdoc"),
        "data" | "blob" => true,
        _ => false,
    })
}

/// Schemes a page never hands to another application: they load browser
/// content, run script, reach files or shares, or reach Windows handlers
/// that have been used to run code from a link.
const NOT_FOR_APPS: &[&str] = &[
    "about",
    "afp",
    "asset",
    "blob",
    "chrome",
    "chrome-extension",
    "data",
    "disk",
    "disks",
    "edge",
    "file",
    "filesystem",
    "ftp",
    "hcp",
    "http",
    "https",
    "ie.http",
    "intent",
    "ipc",
    "javascript",
    "kaze",
    "mk",
    "ms-appinstaller",
    "ms-cxh",
    "ms-cxh-full",
    "ms-help",
    "ms-its",
    "ms-msdt",
    "ms-officecmd",
    "ms-search",
    "ms-settings",
    "nfs",
    "nntp",
    "res",
    "safari-web-extension",
    "search",
    "search-ms",
    "shell",
    "smb",
    "tauri",
    "vbscript",
    "view-source",
    "vnd.ms.radio",
    "webkit-extension",
    "ws",
    "wss",
    "x-apple-systempreferences",
    "x-apple.systempreferences",
    "zephium",
];

/// Application link grants one profile keeps.
pub const MAX_APP_LINK_SITES: usize = 512;

/// A scheme an application link grant may name: one `external_app_link`
/// itself would hand on.
pub fn app_link_scheme(scheme: &str) -> bool {
    scheme.len() <= 64
        && scheme
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_lowercase())
        && scheme.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'+' | b'-' | b'.')
        })
        && !NOT_FOR_APPS.contains(&scheme)
        && !scheme.starts_with("kaze")
        && !scheme.starts_with("zephium")
}

/// The https address an `http` page is first tried at, as Chrome's HTTPS
/// upgrades do: a public DNS name on the default port. Addresses on the
/// person's own network, IP literals and other ports stay as asked.
pub fn https_upgrade(url: &Url) -> Option<Url> {
    if url.scheme() != "http" || url.port().is_some() || !url.username().is_empty() {
        return None;
    }
    let url::Host::Domain(host) = url.host()? else {
        return None;
    };
    if !host.contains('.') || crate::certificates::is_local_host(host) {
        return None;
    }
    let mut upgraded = url.clone();
    upgraded.set_scheme("https").ok()?;
    // One byte longer can pass what a page may be opened at; it then loads as
    // asked.
    (upgraded.as_str().len() <= MAX_URL_BYTES).then_some(upgraded)
}

/// A link meant for an application on this computer, such as `zoommtg:`,
/// `mailto:` or `slack:`. It never loads in a tab; the person decides
/// whether the application it names may open it.
pub fn external_app_link(target: &str) -> Option<Url> {
    if target.len() > MAX_URL_BYTES {
        return None;
    }
    let url = Url::parse(target).ok()?;
    let scheme = url.scheme();
    (scheme.len() <= 64
        && !NOT_FOR_APPS.contains(&scheme)
        && !scheme.starts_with("kaze")
        && !scheme.starts_with("zephium")
        && url.username().is_empty()
        && url.password().is_none())
    .then_some(url)
}

/// What a link for another application leads to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppLinkOutcome {
    /// An app is registered: the person is asked before it opens.
    Ask,
    /// No app is registered but the person clicked: say so quietly.
    Show,
    /// No app is registered and the page acted by itself: do nothing, as
    /// other browsers do, so a script redirect never nags.
    Silent,
}

pub fn app_link_outcome(app_known: bool, user_gesture: bool) -> AppLinkOutcome {
    match (app_known, user_gesture) {
        (true, _) => AppLinkOutcome::Ask,
        (false, true) => AppLinkOutcome::Show,
        (false, false) => AppLinkOutcome::Silent,
    }
}

/// Which document asked to open an application link.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AppLinkSource {
    /// The tab's own document.
    Page,
    /// A frame from another site; it is named on the card and its own
    /// answers are kept apart from the tab's.
    Frame(crate::permissions::PageOrigin),
    /// The engine cannot say which document asked, as for a link opened
    /// into a new tab. A kept answer never opens it, and the card names no
    /// site.
    Unknown,
}

/// Syntactic browser-tab target. Windows extension documents additionally
/// require the engine's live, profile-specific installation grant. This is not
/// permission to load an extension or to expose its resources to web pages.
pub fn is_browser_target(url: &Url) -> bool {
    is_allowed(url) || (cfg!(target_os = "windows") && extension_document_id(url).is_some())
}

pub fn is_browser_target_str(target: &str) -> bool {
    Url::parse(target).is_ok_and(|url| is_browser_target(&url))
}

pub fn extension_document_id(url: &Url) -> Option<&str> {
    let id = url.host_str()?;
    (url.scheme() == "chrome-extension"
        && id.len() == 32
        && id.bytes().all(|byte| (b'a'..=b'p').contains(&byte))
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && url.as_str().len() <= MAX_URL_BYTES)
        .then_some(id)
}

fn looks_like_host(s: &str) -> bool {
    if s.contains(char::is_whitespace) {
        return false;
    }
    if s == "localhost" || s.starts_with("localhost:") || s.starts_with("localhost/") {
        return true;
    }
    let authority = s.split(['/', '?', '#']).next().unwrap_or(s);
    // `user@host` in bare input is an email or a `trusted.com@evil.com`
    // spoof; both belong in search, never in the address.
    if authority.contains('@') {
        return false;
    }
    if authority
        .strip_prefix('[')
        .and_then(|value| value.split_once(']'))
        .is_some_and(|(host, _)| host.parse::<std::net::Ipv6Addr>().is_ok())
    {
        return true;
    }
    let host = authority.split(':').next().unwrap_or(authority);
    if host.parse::<std::net::Ipv4Addr>().is_ok() {
        return true;
    }
    // WHATWG host parsing accepts abbreviated/numeric IPv4 forms. A bare
    // decimal-looking token must not become a network address by expansion.
    if host
        .bytes()
        .all(|byte| byte.is_ascii_digit() || byte == b'.')
    {
        return false;
    }
    let Ok(url::Host::Domain(host)) = url::Host::parse(host) else {
        return false;
    };
    let host = host.trim_end_matches('.');
    // Reserved/local input is intentional host syntax even without a public
    // suffix. Keep these names off the search provider as before.
    if host == "localhost"
        || is_reserved_host(host)
        || host.ends_with(".example")
        || host.ends_with(".invalid")
    {
        return true;
    }
    if host.contains('.') && crate::certificates::is_local_host(host) {
        return true;
    }
    psl::domain(host.as_bytes()).is_some_and(|domain| domain.suffix().is_known())
}

#[cfg(test)]
mod tests {
    use super::{app_link_outcome, AppLinkOutcome};

    #[test]
    fn an_outside_agent_sees_web_pages_and_never_the_browsers_own_hosts() {
        for seen in [
            "https://example.com/",
            "http://localhost:5173/app",
            "http://127.0.0.1:8080/",
            "http://app.localhost/",
            "https://zephium.example/",
            "https://tauri.localhost.example/",
            "https://person@example.com/",
        ] {
            assert!(outside_agent_may_see(&Url::parse(seen).unwrap()), "{seen}");
        }
        for hidden in [
            "about:blank",
            "file:///C:/secret.txt",
            "data:text/html,x",
            "chrome-extension://abcdefghijklmnopabcdefghijklmnop/page.html",
            "http://tauri.localhost/index.html",
            "https://TAURI.localhost./",
            "http://ipc.localhost/",
            "http://asset.localhost/",
            "http://kaze-media.localhost/a",
            "http://kaze-preview.localhost:8080/",
            "http://a.kaze-media.localhost/",
            "http://zephium-media.localhost/a",
            "http://zephium-preview.localhost:8080/",
            "http://zephium-onboarding.localhost/onboarding.html",
            "http://zephium-later.localhost/",
            "http://a.zephium-media.localhost/",
        ] {
            assert!(
                !outside_agent_may_see(&Url::parse(hidden).unwrap()),
                "{hidden}"
            );
        }
    }

    #[test]
    fn an_outside_agent_never_sees_the_browsers_own_server() {
        let own = 47831;
        let sees = |address: &str, own| agent_may_see(&Url::parse(address).unwrap(), own);
        for host in [
            "127.0.0.1",
            "127.1.2.3",
            "0.0.0.0",
            "0",
            "127.1",
            "0x7f.0.0.1",
            "2130706433",
            "localhost",
            "LOCALHOST.",
            "a.localhost",
            "a.b.LocalHost.",
            "[::1]",
            "[::]",
            "[::ffff:127.0.0.1]",
            "[::ffff:7f00:1]",
            "[::ffff:0.0.0.0]",
            "person:secret@127.0.0.1",
        ] {
            for scheme in ["http", "https"] {
                let address = format!("{scheme}://{host}:{own}/authorize?client_id=a");
                assert!(!sees(&address, own), "{address}");
                // The port of a developer's own server, and no server at all.
                assert!(sees(&address, own + 1), "{address}");
                assert!(sees(&address, 0), "{address}");
            }
        }
        for other in [
            "http://127.0.0.1:19223/",
            "http://localhost/",
            "http://192.168.1.2:47831/",
            "http://example.com:47831/",
            "http://localhost.example.com:47831/",
            "http://[2001:db8::1]:47831/",
        ] {
            assert!(sees(other, own), "{other}");
        }
        // Also where the address does not name the port.
        assert!(!sees("https://localhost/", 443));
    }

    #[test]
    fn bare_file_names_and_abbreviated_numeric_hosts_search_without_network_navigation() {
        for input in [
            "index.html",
            "node.js",
            "report.pdf",
            "1.25",
            "127.1",
            "1.25:8080",
            "0x7f000001:8080",
            "0177.0.0.1:8080",
        ] {
            assert!(is_query(input), "{input}");
            assert_eq!(classify(input).unwrap().host_str(), Some("duckduckgo.com"));
        }
        for input in [
            "example.com",
            "example.co.uk",
            "127.0.0.1",
            "127.0.0.1:8080",
            "printer.local",
            "router.lan",
            "localhost:8080",
            "localhost.",
            "LOCALHOST.",
            "mail.example",
            "private.invalid",
        ] {
            assert!(!is_query(input), "{input}");
            assert!(classify(input).is_some(), "{input}");
        }
        assert!(!is_query("tauri.localhost/index.html"));
        assert!(classify("tauri.localhost/index.html").is_none());
        assert_eq!(
            classify("https://index.html/").unwrap().as_str(),
            "https://index.html/"
        );
        assert_eq!(
            classify("http://127.1/").unwrap().as_str(),
            "http://127.0.0.1/"
        );
    }

    #[test]
    fn opaque_prose_with_colons_searches_while_explicit_protocols_stay_refused() {
        for input in [
            "TypeError: Cannot read properties of undefined",
            "ERROR: relation users does not exist",
            "site:reddit.com laptops",
            "define: serendipity",
            "Re: meeting notes",
        ] {
            assert!(is_query(input), "{input}");
            assert_eq!(
                classify(input)
                    .unwrap()
                    .query_pairs()
                    .find(|(key, _)| key == "q")
                    .unwrap()
                    .1,
                input
            );
            assert!(search_query(input).is_some());
        }
        assert_eq!(
            classify("myrouter:8080").unwrap().as_str(),
            "https://myrouter:8080/"
        );
        for input in [
            "javascript: alert(1)",
            "file: /private/document",
            "data: text/plain,secret",
            "mailto: private@example.test",
            "slack: secret channel",
            "custom:payload",
            "custom: payload with spaces",
            "steam://run/123 text",
        ] {
            assert!(classify(input).is_none(), "{input}");
            assert!(search_query(input).is_none(), "{input}");
        }
    }

    #[test]
    fn system_settings_links_never_reach_external_app_admission() {
        for scheme in ["x-apple.systempreferences", "x-apple-systempreferences"] {
            let target = format!("{scheme}:com.apple.preference.security?Privacy_AllFiles");
            assert!(external_app_link(&target).is_none());
            assert!(!app_link_scheme(scheme));
            assert!(classify(&target).is_none());
        }
    }

    #[test]
    fn long_web_redirects_keep_a_finite_navigation_bound_without_expanding_search_inputs() {
        let long = format!(
            "https://sso.example.test/callback?state={}",
            "a".repeat(32 * 1024)
        );
        assert!(is_allowed_str(&long));
        assert_eq!(classify(&long).unwrap().as_str(), long);
        let prefix = "https://example.test/";
        let exact = format!("{prefix}{}", "a".repeat(MAX_URL_BYTES - prefix.len()));
        assert!(is_allowed_str(&exact));
        assert!(!is_allowed_str(&(exact + "a")));
        assert!(search_query(&"x".repeat(8 * 1024)).is_none());
    }

    #[test]
    fn builtin_pdf_viewer_frame_allows_only_exact_chromium_pdf_extension() {
        assert!(is_builtin_pdf_viewer_frame(
            "chrome-extension://mhjfbmdgcfjbbpaeojofohoefgiehjai/index.html"
        ));
        assert!(is_builtin_pdf_viewer_frame(
            "chrome-extension://mhjfbmdgcfjbbpaeojofohoefgiehjai/index.html?src=https%3A%2F%2Fexample.com%2Fa.pdf"
        ));
        for forbidden in [
            "chrome-extension://abcdefghijklmnopabcdefghijklmnop/index.html",
            "chrome-extension://mhjfbmdgcfjbbpaeojofohoefgiehjai:8080/index.html",
            "chrome-extension://user@mhjfbmdgcfjbbpaeojofohoefgiehjai/index.html",
            "file:///C:/Users/USER/doc.pdf",
            "edge://pdf/index.html",
            "javascript:alert(1)",
        ] {
            assert!(!is_builtin_pdf_viewer_frame(forbidden), "{forbidden}");
        }
    }

    #[test]
    fn local_document_policy_admits_explicit_pdfs_and_rejects_unsafe_paths() {
        assert!(is_local_document_str("file:///C:/Users/USER/report.pdf"));
        assert!(is_local_document_str(
            "file:///C:/Users/USER/Laporan%202026.PDF#page=3"
        ));
        assert_eq!(
            local_document_base("file:///C:/Users/USER/report.pdf#page=2").as_deref(),
            Some("file:///C:/Users/USER/report.pdf")
        );
        // `is_allowed` and `outside_agent_may_see` never admit `file://`.
        let pdf_url = Url::parse("file:///C:/Users/USER/report.pdf").unwrap();
        assert!(!is_allowed(&pdf_url));
        assert!(!outside_agent_may_see(&pdf_url));
        assert!(search_query("file:///C:/Users/USER/report.pdf").is_none());
        assert!(classify("file:///C:/Users/USER/report.pdf").is_some());
        for rejected in [
            "file:///C:/Users/USER/secret.txt",
            "file:///C:/Windows/win.ini",
            "file:///C:/Users/USER/../secret.pdf",
            "file://evil.example/share/doc.pdf",
            "file://user@localhost/C:/doc.pdf",
            "file:///etc/passwd",
        ] {
            assert!(!is_local_document_str(rejected), "{rejected}");
            assert!(classify(rejected).is_none(), "{rejected}");
        }
        assert!(search_query(&"word ".repeat(2000)).is_none());
    }

    #[test]
    fn bracketed_ipv6_input_is_a_web_address_not_a_search() {
        for (input, expected) in [
            ("[::1]:7474/path", "https://[::1]:7474/path"),
            ("[2001:db8::1]", "https://[2001:db8::1]/"),
        ] {
            assert!(!super::is_query(input));
            assert_eq!(super::classify(input).unwrap().as_str(), expected);
        }
        assert!(super::classify("[::1]:99999").is_none());
        assert!(super::classify("https://user:password@[::1]/").is_none());
    }

    #[test]
    fn only_a_page_acting_alone_with_no_app_stays_silent() {
        assert_eq!(app_link_outcome(true, true), AppLinkOutcome::Ask);
        assert_eq!(app_link_outcome(true, false), AppLinkOutcome::Ask);
        assert_eq!(app_link_outcome(false, true), AppLinkOutcome::Show);
        assert_eq!(app_link_outcome(false, false), AppLinkOutcome::Silent);
    }

    #[test]
    fn frames_may_hold_documents_their_page_builds() {
        for frame in [
            "about:srcdoc",
            "about:blank#top",
            "data:text/html,<p>hi</p>",
            "blob:https://challenges.example/0f1e",
        ] {
            assert!(super::is_subframe_document(frame), "{frame}");
        }
        for frame in [
            "about:settings",
            "javascript:alert(1)",
            "file:///etc/passwd",
            "zoommtg://x",
        ] {
            assert!(!super::is_subframe_document(frame), "{frame}");
        }
    }

    #[test]
    fn only_public_names_on_the_default_port_are_tried_over_https_first() {
        for (from, to) in [
            (
                "http://example.com/a?b#c",
                Some("https://example.com/a?b#c"),
            ),
            (
                "http://www.example.co.uk/",
                Some("https://www.example.co.uk/"),
            ),
            ("https://example.com/", None),
            ("http://example.com:8080/", None),
            ("http://93.184.216.34/", None),
            ("http://[2001:db8::1]/", None),
            ("http://router.lan/", None),
            ("http://printer.local/", None),
            ("http://intranet/", None),
            ("http://localhost/", None),
        ] {
            let url = Url::parse(from).unwrap();
            assert_eq!(
                super::https_upgrade(&url).map(|url| url.to_string()),
                to.map(str::to_owned),
                "{from}"
            );
        }
        // An address at the limit is not pushed past it by the extra "s".
        let longest = format!("http://example.com/{}", "a".repeat(MAX_URL_BYTES - 19));
        assert_eq!(longest.len(), MAX_URL_BYTES);
        assert_eq!(super::https_upgrade(&Url::parse(&longest).unwrap()), None);
    }

    #[test]
    fn only_application_links_are_handed_to_applications() {
        for link in [
            "zoommtg://zoom.us/join?confno=123",
            "mailto:someone@example.com",
            "msteams:/l/meetup-join/1",
            "slack://open",
            "tel:+15551234",
        ] {
            assert!(super::external_app_link(link).is_some(), "{link}");
        }
        for link in [
            "https://zoom.us/j/1",
            "http://example.com/",
            "about:blank",
            "javascript:alert(1)",
            "data:text/html,hi",
            "file:///etc/passwd",
            "blob:https://example.com/1",
            "ms-msdt:/id PCWDiagnostic",
            "search-ms:query=x",
            "smb://host/share",
            "kaze://settings",
            "zephium://settings",
            "chrome-extension://abc/page.html",
            "mailto://user:secret@example.com",
            "not a url",
        ] {
            assert!(super::external_app_link(link).is_none(), "{link}");
        }
    }

    use super::*;
    use proptest::prelude::*;

    #[test]
    fn bare_host_gets_https() {
        assert_eq!(
            classify("example.com").unwrap().as_str(),
            "https://example.com/"
        );
        assert_eq!(
            classify("  github.com  ").unwrap().as_str(),
            "https://github.com/"
        );
        assert_eq!(
            classify("sub.example.com:8080/x").unwrap().scheme(),
            "https"
        );
    }

    #[test]
    fn explicit_url_passes_through() {
        assert_eq!(
            classify("https://x.com/a").unwrap().as_str(),
            "https://x.com/a"
        );
    }

    #[test]
    fn is_query_splits_urls_from_text() {
        assert!(is_query("hello world"));
        assert!(!is_query("example.com"));
        assert!(!is_query("https://x.com/a"));
        assert!(!is_query("file:///etc/passwd"));
        assert!(!is_query("tauri.localhost/index.html"));
        assert!(!is_query(""));
    }

    #[test]
    fn text_becomes_search() {
        let u = classify("hello world").unwrap();
        assert_eq!(u.host_str(), Some("duckduckgo.com"));
        assert_eq!(u.query(), Some("q=hello+world"));
    }

    #[test]
    fn search_text_may_contain_web_urls() {
        let query = "compare (https://example.com/a?x=1), with https://example.org/b#two";
        assert!(is_query(query));
        let u = classify(query).expect("embedded URLs are search text");
        assert_eq!(u.host_str(), Some("duckduckgo.com"));
        assert!(u
            .query_pairs()
            .any(|(key, value)| key == "q" && value == query));
        assert!(search_query(query).is_some());
    }

    #[test]
    fn embedded_targets_keep_the_search_exfiltration_guard() {
        for query in [
            "compare https://user:secret@example.com with docs",
            "find file:///private.txt online",
            "open steam://run/123 in docs",
            "compare https:// with docs",
            "compare http://tauri.localhost/index.html with docs",
            "compare https://example.com/path,steam://run/123 with docs",
            "compare https://example.com/path?next=file:///private with docs",
        ] {
            assert!(!is_query(query), "searched {query}");
            assert!(classify(query).is_none(), "classified {query}");
            assert!(search_query(query).is_none(), "sent {query}");
        }
    }

    #[test]
    fn explicit_search_never_turns_host_shaped_text_into_navigation() {
        assert_eq!(
            search_query("example.com").unwrap().as_str(),
            "https://duckduckgo.com/?q=example.com"
        );
        assert!(search_query("https://user:secret@example.com/").is_none());
        assert!(search_query("file:///private.txt").is_none());
        assert!(search_query("https://").is_none());
        assert!(search_query("/Users/alice/private.txt").is_none());
    }

    #[test]
    fn percent_expanded_search_must_fit_the_native_url_ceiling() {
        assert!(classify(&"x".repeat(MAX_URL_BYTES)).is_none());
        assert!(classify(&"💣".repeat(MAX_URL_BYTES / 4)).is_none());

        let accepted = classify(&"x".repeat(1024)).expect("small search");
        assert!(accepted.as_str().len() <= MAX_URL_BYTES);
        assert!(is_allowed(&accepted));
    }

    #[test]
    fn scheme_gate_blocks_dangerous() {
        assert!(!is_allowed(&Url::parse("javascript:alert(1)").unwrap()));
        assert!(!is_allowed(&Url::parse("file:///etc/passwd").unwrap()));
        assert!(!is_allowed(&Url::parse("about:config").unwrap()));
        assert!(!is_allowed(&Url::parse("about:srcdoc").unwrap()));
        assert!(!is_allowed(
            &Url::parse("https://user:secret@example.com/").unwrap()
        ));
        assert!(!is_allowed(
            &Url::parse("http://tauri.localhost/index.html").unwrap()
        ));
        for reserved in [
            "http://tauri.localhost./index.html",
            "https://tauri.localhost./browser.html",
            "http://tauri.localhost../index.html",
            "HTTP://TAURI.LOCALHOST./index.html",
            "http://ipc.localhost./",
            "https://asset.localhost./app.js",
            "http://zephium-onboarding.localhost./onboarding.html",
        ] {
            assert!(!is_allowed(&Url::parse(reserved).unwrap()), "{reserved}");
            assert!(!is_allowed_str(reserved), "{reserved}");
            assert_eq!(external_target(reserved), None, "{reserved}");
        }
        assert!(is_allowed(&Url::parse("https://localhost./").unwrap()));
        assert!(is_allowed(&Url::parse("https://example.com").unwrap()));
        assert!(is_allowed(&Url::parse("about:blank").unwrap()));
        assert!(is_allowed_str("https://x.com/"));
        assert!(!is_allowed_str("javascript:1"));
        assert!(!is_allowed_str("not a url"));
    }

    #[test]
    fn omnibox_rejects_explicit_forbidden_targets_without_searching() {
        for input in [
            "javascript:alert(1)",
            "file:///etc/passwd",
            "data:text/html,secret",
            "about:config",
            "tauri.localhost/index.html",
            "tauri.localhost./index.html",
            "ipc.localhost./",
            "asset.localhost./",
            "zephium-onboarding.localhost/onboarding.html",
            "zephium-onboarding.localhost./onboarding.html",
            "compare http://tauri.localhost./index.html with docs",
            "https://user:secret@example.com/",
            "https://",
            "/home/alice/private.txt",
            "~/private.txt",
            "./private.txt",
            "../private.txt",
            r"C:\Users\alice\private.txt",
            r"C:/Users/alice/private.txt",
            r"\\server\share\private.txt",
        ] {
            assert!(classify(input).is_none(), "accepted {input}");
            assert!(!is_query(input), "searched {input}");
        }
    }

    #[test]
    fn userinfo_input_searches_instead_of_spoofing() {
        assert_eq!(
            classify("paypal.com@evil.com").unwrap().host_str(),
            Some("duckduckgo.com")
        );
        assert_eq!(
            classify("someone@example.com").unwrap().host_str(),
            Some("duckduckgo.com")
        );
        assert!(is_query("paypal.com@evil.com"));
        assert!(classify("https://user:secret@example.com/").is_none());
    }

    #[test]
    fn ipv4_literals_navigate() {
        assert_eq!(
            classify("192.168.1.1").unwrap().as_str(),
            "https://192.168.1.1/"
        );
        assert_eq!(
            classify("192.168.1.1:8080/admin").unwrap().as_str(),
            "https://192.168.1.1:8080/admin"
        );
        // not a valid address: searched, not navigated
        assert!(is_query("999.1.1.1"));
    }

    proptest! {
        #[test]
        fn classify_never_panics(s in "\\PC*") {
            let _ = classify(&s);
        }
    }

    #[test]
    fn hand_offs_admit_only_ordinary_web_pages() {
        assert_eq!(
            external_target(" https://example.com/a?b=1 ").map(|url| url.to_string()),
            Some("https://example.com/a?b=1".into())
        );
        assert!(external_target("http://example.com").is_some());
        for refused in [
            "javascript:alert(1)",
            "data:text/html,hi",
            "file:///etc/passwd",
            "about:blank",
            "kaze://settings",
            "zephium://settings",
            "https://user:pass@example.com/",
            "/Applications/Zephium.app",
            "--flag",
            "",
        ] {
            assert_eq!(external_target(refused), None, "{refused}");
        }
        assert_eq!(
            external_target(&format!(
                "https://example.com/{}",
                "a".repeat(MAX_URL_BYTES)
            )),
            None
        );
    }

    #[test]
    fn a_typed_web_address_is_never_a_search() {
        assert_eq!(
            web_address(" example.com/docs ").map(|url| url.to_string()),
            Some("https://example.com/docs".into())
        );
        assert!(web_address("https://a.example/").is_some());
        for refused in [
            "",
            "what is rust",
            "about:blank",
            "file:///etc/hosts",
            "javascript:1",
        ] {
            assert!(web_address(refused).is_none(), "{refused}");
        }
    }
}
