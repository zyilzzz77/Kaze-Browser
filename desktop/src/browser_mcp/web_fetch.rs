//! Pure native Rust `web_fetch` (`curl`-grade HTTP/HTTPS inspection & HTML
//! extraction) with lazy `reqwest::Client` initialization (0 B idle RAM),
//! strict SSRF DNS/IP vetting, per-hop redirect validation, cross-origin
//! sensitive header stripping, and anti-decompression-bomb streaming caps.

use std::collections::HashSet;
use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use reqwest::header::{
    HeaderMap, HeaderName, HeaderValue, ACCEPT_ENCODING, CONTENT_ENCODING, CONTENT_TYPE, LOCATION,
    USER_AGENT,
};
use reqwest::redirect::Policy;
use serde_json::{json, Map, Value};
use url::Url;
use zephium_browser_mcp::{Answer, FetchMode, HttpMethod, ToolFailure, ToolOutput};
use zephium_public_fetch::{guard::public_address, DecodeCoding, DecodePipeline};

use super::say::{failure, plain, site};

pub(super) const HARD_MAX_BYTES: usize = 4 * 1024 * 1024;
pub(super) const HARD_TIMEOUT_MS: u64 = 30_000;
const MAX_REDIRECTS: usize = 5;
const MAX_LINKS: usize = 200;
const MAX_RESPONSE_HEADERS: usize = 64;
const FETCH_USER_AGENT: &str = "Zephium-Browser-MCP/1.0 (+https://zephium.app)";

const FORBIDDEN_REQUEST_HEADERS: [&str; 9] = [
    "host",
    "content-length",
    "transfer-encoding",
    "connection",
    "keep-alive",
    "upgrade",
    "proxy-connection",
    "te",
    "trailer",
];

const SENSITIVE_REDIRECT_HEADERS: [&str; 4] = [
    "authorization",
    "cookie",
    "x-api-key",
    "proxy-authorization",
];

#[derive(Clone, Debug)]
pub(super) struct FetchRequest {
    pub(super) url: String,
    pub(super) method: HttpMethod,
    pub(super) headers: Vec<(String, String)>,
    pub(super) body: Option<String>,
    pub(super) mode: FetchMode,
    pub(super) max_bytes: usize,
    pub(super) timeout_ms: u64,
    pub(super) follow_redirects: bool,
}

#[derive(Clone, Debug)]
pub(super) struct FetchOutcome {
    pub(super) status: u16,
    pub(super) final_url: String,
    pub(super) content_type: String,
    pub(super) headers: Map<String, Value>,
    pub(super) body: Vec<u8>,
    pub(super) truncated: bool,
    pub(super) redirects: usize,
    pub(super) elapsed_ms: u64,
}

/// Checks whether an IP address is strictly public (rejects loopback, RFC1918,
/// link-local, ULA, CGNAT, unspecified, multicast, broadcast, and IPv4-mapped
/// IPv6 private/loopback addresses).
pub(super) fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return public_address(IpAddr::V4(mapped));
            }
            public_address(IpAddr::V6(v6))
        }
        IpAddr::V4(_) => public_address(ip),
    }
}

/// Validates URL scheme (`http`/`https`), absence of credentials, and blocks
/// local/private hostnames and IP literals before any network I/O.
pub(super) fn validate_fetch_url(raw: &str, allow_loopback: bool) -> Result<Url, ToolFailure> {
    let url = Url::parse(raw.trim())
        .map_err(|_| failure("web_fetch requires a valid http:// or https:// URL."))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(failure(
            "web_fetch only supports http:// and https:// URLs.",
        ));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(failure(
            "web_fetch refuses URLs containing embedded credentials.",
        ));
    }
    let Some(host) = url.host() else {
        return Err(failure("web_fetch requires a URL with a host."));
    };
    if allow_loopback {
        return Ok(url);
    }
    match host {
        url::Host::Domain(domain) => {
            let lower = domain.trim_end_matches('.').to_ascii_lowercase();
            if lower.is_empty()
                || lower == "localhost"
                || lower.ends_with(".localhost")
                || lower.ends_with(".local")
                || lower.ends_with(".internal")
                || !lower.contains('.')
            {
                return Err(failure(
                    "web_fetch blocked a local or internal hostname (SSRF protection).",
                ));
            }
        }
        url::Host::Ipv4(v4) => {
            if !is_public_ip(IpAddr::V4(v4)) {
                return Err(failure(
                    "web_fetch blocked a private, loopback, or reserved IPv4 address (SSRF protection).",
                ));
            }
        }
        url::Host::Ipv6(v6) => {
            if !is_public_ip(IpAddr::V6(v6)) {
                return Err(failure(
                    "web_fetch blocked a private, loopback, or reserved IPv6 address (SSRF protection).",
                ));
            }
        }
    }
    Ok(url)
}

fn validate_headers(
    raw: &[(String, String)],
) -> Result<Vec<(HeaderName, HeaderValue)>, ToolFailure> {
    let mut out = Vec::with_capacity(raw.len());
    for (name, value) in raw {
        let lower = name.trim().to_ascii_lowercase();
        if FORBIDDEN_REQUEST_HEADERS.contains(&lower.as_str()) {
            return Err(failure(format!(
                "web_fetch rejected forbidden or hop-by-hop header '{lower}'."
            )));
        }
        let header_name = HeaderName::from_bytes(lower.as_bytes())
            .map_err(|_| failure("web_fetch received an invalid header name."))?;
        let header_value = HeaderValue::from_str(value)
            .map_err(|_| failure("web_fetch received an invalid header value."))?;
        out.push((header_name, header_value));
    }
    Ok(out)
}

fn same_origin(a: &Url, b: &Url) -> bool {
    a.scheme() == b.scheme()
        && a.host_str()
            .zip(b.host_str())
            .is_some_and(|(ha, hb)| ha.eq_ignore_ascii_case(hb))
        && a.port_or_known_default() == b.port_or_known_default()
}

struct SsrfResolver;

impl reqwest::dns::Resolve for SsrfResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_owned();
        Box::pin(async move {
            let addrs = tokio::task::spawn_blocking(move || -> std::io::Result<Vec<SocketAddr>> {
                let mut resolved = Vec::new();
                for addr in (host.as_str(), 0).to_socket_addrs()?.take(32) {
                    if !is_public_ip(addr.ip()) {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::PermissionDenied,
                            "resolved to non-public address",
                        ));
                    }
                    resolved.push(addr);
                }
                if resolved.is_empty() {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::NotFound,
                        "no public address resolved",
                    ));
                }
                Ok(resolved)
            })
            .await
            .map_err(|_| std::io::Error::other("DNS resolver worker failed"))??;
            Ok(Box::new(addrs.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

/// Lazily initialized on first `web_fetch` call (`0 B` RAM & `0` sockets while idle).
fn shared_client() -> Result<&'static reqwest::Client, ToolFailure> {
    static CLIENT: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();
    let res = CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .redirect(Policy::none())
            .no_proxy()
            .dns_resolver(Arc::new(SsrfResolver))
            .pool_idle_timeout(Duration::from_secs(30))
            .pool_max_idle_per_host(2)
            .connect_timeout(Duration::from_secs(10))
            .build()
            .map_err(|e| format!("Failed to initialize native HTTP client: {e}"))
    });
    res.as_ref().map_err(|e| failure(e.clone()))
}

pub(super) async fn execute(req: FetchRequest) -> Result<Answer, ToolFailure> {
    let client = shared_client()?;
    let outcome = run_fetch(client, &req, false).await?;
    format_answer(req.mode, outcome)
}

pub(super) async fn fetch_raw(req: FetchRequest) -> Result<FetchOutcome, ToolFailure> {
    let client = shared_client()?;
    run_fetch(client, &req, false).await
}

async fn run_fetch(
    client: &reqwest::Client,
    req: &FetchRequest,
    allow_loopback: bool,
) -> Result<FetchOutcome, ToolFailure> {
    let started = Instant::now();
    let timeout = Duration::from_millis(req.timeout_ms.clamp(1_000, HARD_TIMEOUT_MS));
    let max_bytes = req.max_bytes.clamp(1_024, HARD_MAX_BYTES);
    let mut current_url = validate_fetch_url(&req.url, allow_loopback)?;
    let mut headers = validate_headers(&req.headers)?;
    let mut method = to_reqwest_method(req.method);
    let mut body = req.body.clone();
    let mut redirects = 0usize;

    loop {
        let remaining = timeout
            .checked_sub(started.elapsed())
            .ok_or_else(|| failure("web_fetch timed out."))?;
        let mut header_map = HeaderMap::new();
        let mut has_ua = false;
        let mut has_ae = false;
        for (name, val) in &headers {
            if name == USER_AGENT {
                has_ua = true;
            }
            if name == ACCEPT_ENCODING {
                has_ae = true;
            }
            header_map.append(name.clone(), val.clone());
        }
        if !has_ua {
            header_map.insert(USER_AGENT, HeaderValue::from_static(FETCH_USER_AGENT));
        }
        if !has_ae {
            header_map.insert(ACCEPT_ENCODING, HeaderValue::from_static("gzip, br"));
        }

        let mut builder = client
            .request(method.clone(), current_url.clone())
            .headers(header_map)
            .timeout(remaining);
        if let Some(ref payload) = body {
            if !matches!(method, reqwest::Method::GET | reqwest::Method::HEAD) {
                builder = builder.body(payload.clone());
            }
        }

        let mut response = builder.send().await.map_err(|err| {
            if err.is_timeout() {
                failure("web_fetch timed out waiting for the server.")
            } else {
                failure(format!("web_fetch request failed: {err}"))
            }
        })?;

        let status = response.status();
        if req.follow_redirects && status.is_redirection() {
            let Some(location) = response
                .headers()
                .get(LOCATION)
                .and_then(|v| v.to_str().ok())
            else {
                break;
            };
            if redirects >= MAX_REDIRECTS {
                return Err(failure("web_fetch stopped after 5 redirects."));
            }
            let next_url = current_url
                .join(location.trim())
                .map_err(|_| failure("web_fetch received an invalid redirect location."))?;
            let next_url = validate_fetch_url(next_url.as_str(), allow_loopback)?;
            if !same_origin(&current_url, &next_url) {
                headers.retain(|(name, _)| !SENSITIVE_REDIRECT_HEADERS.contains(&name.as_str()));
            }
            if matches!(status.as_u16(), 301 | 302 | 303)
                && !matches!(method, reqwest::Method::GET | reqwest::Method::HEAD)
            {
                method = reqwest::Method::GET;
                body = None;
            }
            current_url = next_url;
            redirects += 1;
            continue;
        }

        let content_type = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_owned();
        let coding = parse_content_encoding(
            response
                .headers()
                .get(CONTENT_ENCODING)
                .and_then(|v| v.to_str().ok()),
        )?;
        let resp_headers = collect_response_headers(response.headers());

        let (bytes, truncated) = if method == reqwest::Method::HEAD {
            (Vec::new(), false)
        } else {
            let mut pipeline = DecodePipeline::new(coding, false, max_bytes);
            loop {
                let left = timeout
                    .checked_sub(started.elapsed())
                    .ok_or_else(|| failure("web_fetch timed out while reading response body."))?;
                let chunk = tokio::time::timeout(left, response.chunk())
                    .await
                    .map_err(|_| failure("web_fetch timed out while reading response body."))?
                    .map_err(|err| failure(format!("web_fetch failed reading body: {err}")))?;
                let Some(chunk) = chunk else {
                    break;
                };
                match pipeline.push(&chunk) {
                    Ok(true) => {}
                    Ok(false) => break,
                    Err(_) => {
                        return Err(failure(
                            "web_fetch could not decode compressed response body.",
                        ));
                    }
                }
            }
            pipeline.finish().map_err(|_| {
                failure("web_fetch received a truncated or invalid compressed body.")
            })?
        };

        return Ok(FetchOutcome {
            status: status.as_u16(),
            final_url: current_url.into(),
            content_type,
            headers: resp_headers,
            body: bytes,
            truncated,
            redirects,
            elapsed_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        });
    }

    Err(failure("web_fetch could not complete the request."))
}

fn to_reqwest_method(method: HttpMethod) -> reqwest::Method {
    match method {
        HttpMethod::Get => reqwest::Method::GET,
        HttpMethod::Post => reqwest::Method::POST,
        HttpMethod::Head => reqwest::Method::HEAD,
        HttpMethod::Put => reqwest::Method::PUT,
        HttpMethod::Delete => reqwest::Method::DELETE,
    }
}

fn parse_content_encoding(raw: Option<&str>) -> Result<DecodeCoding, ToolFailure> {
    let Some(raw) = raw else {
        return Ok(DecodeCoding::Identity);
    };
    let lower = raw.trim().to_ascii_lowercase();
    match lower.as_str() {
        "" | "identity" => Ok(DecodeCoding::Identity),
        "gzip" | "x-gzip" => Ok(DecodeCoding::Gzip),
        "br" => Ok(DecodeCoding::Brotli),
        _ => Err(failure(format!(
            "web_fetch does not support Content-Encoding '{lower}'."
        ))),
    }
}

fn collect_response_headers(headers: &HeaderMap) -> Map<String, Value> {
    let mut map = Map::new();
    for (name, value) in headers.iter().take(MAX_RESPONSE_HEADERS) {
        let key = name.as_str().to_owned();
        if let Ok(val) = value.to_str() {
            map.insert(key, Value::String(plain(val, 512)));
        }
    }
    map
}

fn format_answer(mode: FetchMode, outcome: FetchOutcome) -> Result<Answer, ToolFailure> {
    let host = site(Some(&outcome.final_url));
    let raw_text = String::from_utf8_lossy(&outcome.body).into_owned();
    let is_html =
        outcome.content_type.to_ascii_lowercase().contains("html") || looks_like_html(&raw_text);
    let base_url = Url::parse(&outcome.final_url).ok();

    let payload = match mode {
        FetchMode::Raw => json!({
            "untrusted_content": true,
            "status": outcome.status,
            "final_url": outcome.final_url,
            "content_type": outcome.content_type,
            "headers": outcome.headers,
            "redirects": outcome.redirects,
            "elapsed_ms": outcome.elapsed_ms,
            "bytes": outcome.body.len(),
            "truncated": outcome.truncated,
            "content": raw_text,
        }),
        FetchMode::Json => {
            let parsed: Value = serde_json::from_str(&raw_text).map_err(|err| {
                failure(format!(
                    "web_fetch mode 'json' failed to parse response as JSON: {err}"
                ))
            })?;
            json!({
                "untrusted_content": true,
                "status": outcome.status,
                "final_url": outcome.final_url,
                "content_type": outcome.content_type,
                "headers": outcome.headers,
                "redirects": outcome.redirects,
                "elapsed_ms": outcome.elapsed_ms,
                "truncated": outcome.truncated,
                "json": parsed,
            })
        }
        FetchMode::Metadata => {
            let extracted = extract_html(&raw_text, base_url.as_ref());
            json!({
                "untrusted_content": true,
                "status": outcome.status,
                "final_url": outcome.final_url,
                "content_type": outcome.content_type,
                "headers": outcome.headers,
                "redirects": outcome.redirects,
                "elapsed_ms": outcome.elapsed_ms,
                "bytes": outcome.body.len(),
                "truncated": outcome.truncated,
                "metadata": extracted.metadata,
            })
        }
        FetchMode::Links => {
            let extracted = extract_html(&raw_text, base_url.as_ref());
            json!({
                "untrusted_content": true,
                "status": outcome.status,
                "final_url": outcome.final_url,
                "content_type": outcome.content_type,
                "redirects": outcome.redirects,
                "elapsed_ms": outcome.elapsed_ms,
                "truncated": outcome.truncated,
                "links": extracted.links,
            })
        }
        FetchMode::Text => {
            let text = if is_html {
                extract_html(&raw_text, base_url.as_ref()).text
            } else {
                raw_text
            };
            json!({
                "untrusted_content": true,
                "status": outcome.status,
                "final_url": outcome.final_url,
                "content_type": outcome.content_type,
                "headers": outcome.headers,
                "redirects": outcome.redirects,
                "elapsed_ms": outcome.elapsed_ms,
                "truncated": outcome.truncated,
                "text": text,
            })
        }
        FetchMode::Markdown => {
            let content = if is_html {
                extract_html(&raw_text, base_url.as_ref()).markdown
            } else {
                raw_text
            };
            json!({
                "untrusted_content": true,
                "status": outcome.status,
                "final_url": outcome.final_url,
                "content_type": outcome.content_type,
                "headers": outcome.headers,
                "redirects": outcome.redirects,
                "elapsed_ms": outcome.elapsed_ms,
                "truncated": outcome.truncated,
                "markdown": content,
            })
        }
    };

    Ok(Answer {
        output: ToolOutput::Json(payload),
        site: host,
    })
}

fn looks_like_html(text: &str) -> bool {
    let sample = text.trim_start();
    let prefix: String = sample.chars().take(64).collect();
    let lower = prefix.to_ascii_lowercase();
    lower.starts_with("<!doctype html") || lower.starts_with("<html") || lower.contains("<body")
}

// ---- Pure-Rust HTML Extractor ----

pub(super) struct ExtractedHtml {
    pub(super) markdown: String,
    pub(super) text: String,
    pub(super) links: Vec<Value>,
    pub(super) metadata: Value,
}

pub(super) fn extract_html(html: &str, base: Option<&Url>) -> ExtractedHtml {
    let mut md = String::with_capacity(html.len() / 2);
    let mut plain_text = String::with_capacity(html.len() / 2);
    let mut links = Vec::new();
    let mut seen_links = HashSet::new();

    let mut title = String::new();
    let mut description = String::new();
    let mut canonical = String::new();
    let mut og = Map::new();

    let mut skip_depth: usize = 0;
    let mut in_title = false;
    let mut in_pre = false;
    let mut current_link_href: Option<String> = None;
    let mut current_link_text = String::new();

    let bytes = html.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            // HTML comment <!-- ... -->
            if html[i..].starts_with("<!--") {
                if let Some(end) = html[i + 4..].find("-->") {
                    i = i + 4 + end + 3;
                } else {
                    break;
                }
                continue;
            }
            let Some(close_rel) = find_tag_end(&html[i..]) else {
                break;
            };
            let tag_raw = &html[i + 1..i + close_rel];
            i += close_rel + 1;
            let trimmed = tag_raw.trim();
            if trimmed.is_empty() || trimmed.starts_with('!') || trimmed.starts_with('?') {
                continue;
            }
            let closing = trimmed.starts_with('/');
            let body = if closing {
                trimmed[1..].trim()
            } else {
                trimmed.trim_end_matches('/').trim()
            };
            let tag_name: String = body
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == ':')
                .collect::<String>()
                .to_ascii_lowercase();
            let attrs = &body[tag_name.len()..];

            if matches!(
                tag_name.as_str(),
                "script" | "style" | "noscript" | "template" | "svg"
            ) {
                if closing {
                    skip_depth = skip_depth.saturating_sub(1);
                } else if !trimmed.ends_with('/') {
                    skip_depth += 1;
                }
                continue;
            }
            if tag_name == "title" {
                in_title = !closing;
                continue;
            }
            if !closing && tag_name == "meta" {
                let name_attr = get_attr(attrs, "name")
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                let prop_attr = get_attr(attrs, "property")
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                let content_attr = get_attr(attrs, "content")
                    .map(|v| decode_entities(&v))
                    .unwrap_or_default();
                if name_attr == "description" && description.is_empty() {
                    description = plain(&content_attr, 400);
                }
                if prop_attr.starts_with("og:") && !content_attr.is_empty() && og.len() < 16 {
                    og.insert(prop_attr, Value::String(plain(&content_attr, 400)));
                }
                continue;
            }
            if !closing && tag_name == "link" {
                let rel = get_attr(attrs, "rel")
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                if rel.split_whitespace().any(|r| r == "canonical") && canonical.is_empty() {
                    if let Some(href) = get_attr(attrs, "href") {
                        canonical = resolve_href(&href, base);
                    }
                }
                continue;
            }
            if skip_depth > 0 {
                continue;
            }

            match tag_name.as_str() {
                "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                    if !closing {
                        let level = tag_name.as_bytes()[1].saturating_sub(b'0') as usize;
                        ensure_blank_line(&mut md);
                        for _ in 0..level.clamp(1, 6) {
                            md.push('#');
                        }
                        md.push(' ');
                        ensure_newline(&mut plain_text);
                    } else {
                        ensure_blank_line(&mut md);
                        ensure_newline(&mut plain_text);
                    }
                }
                "p" | "div" | "section" | "article" | "header" | "footer" | "main" => {
                    if !closing {
                        ensure_blank_line(&mut md);
                        ensure_newline(&mut plain_text);
                    } else {
                        ensure_blank_line(&mut md);
                        ensure_newline(&mut plain_text);
                    }
                }
                "br" => {
                    md.push('\n');
                    plain_text.push('\n');
                }
                "li" => {
                    if !closing {
                        ensure_newline(&mut md);
                        md.push_str("- ");
                        ensure_newline(&mut plain_text);
                    } else {
                        ensure_newline(&mut md);
                        ensure_newline(&mut plain_text);
                    }
                }
                "blockquote" => {
                    if !closing {
                        ensure_blank_line(&mut md);
                        md.push_str("> ");
                    } else {
                        ensure_blank_line(&mut md);
                    }
                }
                "pre" => {
                    if !closing {
                        in_pre = true;
                        ensure_blank_line(&mut md);
                        md.push_str("```\n");
                    } else {
                        in_pre = false;
                        ensure_newline(&mut md);
                        md.push_str("```\n\n");
                    }
                }
                "code" if !in_pre => {
                    md.push('`');
                }
                "td" | "th" => {
                    if closing {
                        md.push_str(" | ");
                        plain_text.push(' ');
                    }
                }
                "tr" => {
                    if closing {
                        ensure_newline(&mut md);
                        ensure_newline(&mut plain_text);
                    }
                }
                "a" => {
                    if !closing {
                        if let Some(href) = get_attr(attrs, "href") {
                            let resolved = resolve_href(&href, base);
                            if resolved.starts_with("http://") || resolved.starts_with("https://") {
                                current_link_href = Some(resolved);
                                current_link_text.clear();
                            }
                        }
                    } else if let Some(href) = current_link_href.take() {
                        let label = plain(&current_link_text, 160);
                        if !label.is_empty() {
                            md.push_str(&format!("[{label}]({href})"));
                        }
                        if links.len() < MAX_LINKS && seen_links.insert(href.clone()) {
                            links.push(json!({ "text": label, "url": href }));
                        }
                        current_link_text.clear();
                    }
                }
                _ => {}
            }
        } else {
            let next_tag = html[i..].find('<').map_or(bytes.len(), |pos| i + pos);
            let chunk = &html[i..next_tag];
            i = next_tag;
            if in_title {
                title.push_str(&decode_entities(chunk));
                continue;
            }
            if skip_depth > 0 {
                continue;
            }
            let decoded = decode_entities(chunk);
            if in_pre {
                md.push_str(&decoded);
                plain_text.push_str(&decoded);
                continue;
            }
            let collapsed = collapse_ws(&decoded);
            if collapsed.is_empty() {
                continue;
            }
            if current_link_href.is_some() {
                if !current_link_text.is_empty() {
                    current_link_text.push(' ');
                }
                current_link_text.push_str(&collapsed);
            } else {
                append_inline(&mut md, &collapsed);
            }
            append_inline(&mut plain_text, &collapsed);
        }
    }

    let metadata = json!({
        "title": plain(&title, 200),
        "description": description,
        "canonical": canonical,
        "og": og,
    });

    ExtractedHtml {
        markdown: normalize_lines(&md),
        text: normalize_lines(&plain_text),
        links,
        metadata,
    }
}

fn find_tag_end(slice: &str) -> Option<usize> {
    let mut quote: Option<u8> = None;
    for (idx, b) in slice.bytes().enumerate().skip(1) {
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None if b == b'"' || b == b'\'' => quote = Some(b),
            None if b == b'>' => return Some(idx),
            None => {}
        }
    }
    None
}

fn get_attr(attrs: &str, wanted: &str) -> Option<String> {
    let bytes = attrs.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'/'
        {
            i += 1;
        }
        let name = &attrs[start..i];
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let value = if i < bytes.len() && bytes[i] == b'=' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
                let q = bytes[i];
                i += 1;
                let v_start = i;
                while i < bytes.len() && bytes[i] != q {
                    i += 1;
                }
                let v = &attrs[v_start..i];
                if i < bytes.len() {
                    i += 1;
                }
                Some(v)
            } else {
                let v_start = i;
                while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                Some(&attrs[v_start..i])
            }
        } else {
            None
        };
        if name.eq_ignore_ascii_case(wanted) {
            return value.map(str::to_owned);
        }
    }
    None
}

fn resolve_href(raw: &str, base: Option<&Url>) -> String {
    let trimmed = raw.trim();
    if let Ok(url) = Url::parse(trimmed) {
        return url.into();
    }
    if let Some(base) = base {
        if let Ok(joined) = base.join(trimmed) {
            return joined.into();
        }
    }
    trimmed.to_owned()
}

fn decode_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_owned();
    }
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        if let Some(semi) = after.find(';').filter(|&pos| pos <= 10) {
            let entity = &after[..semi];
            let decoded = match entity {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" | "#39" | "#x27" => Some('\''),
                "nbsp" => Some(' '),
                _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                    u32::from_str_radix(&entity[2..], 16)
                        .ok()
                        .and_then(char::from_u32)
                }
                _ if entity.starts_with('#') => {
                    entity[1..].parse::<u32>().ok().and_then(char::from_u32)
                }
                _ => None,
            };
            if let Some(ch) = decoded {
                out.push(ch);
                rest = &after[semi + 1..];
                continue;
            }
        }
        out.push('&');
        rest = after;
    }
    out.push_str(rest);
    out
}

fn collapse_ws(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut prev_space = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            if !prev_space && !out.is_empty() {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

fn append_inline(target: &mut String, text: &str) {
    if !target.is_empty()
        && !target.ends_with('\n')
        && !target.ends_with(' ')
        && !target.ends_with('`')
    {
        target.push(' ');
    }
    target.push_str(text);
}

fn ensure_newline(target: &mut String) {
    if !target.is_empty() && !target.ends_with('\n') {
        target.push('\n');
    }
}

fn ensure_blank_line(target: &mut String) {
    if target.is_empty() {
        return;
    }
    if target.ends_with("\n\n") {
        return;
    }
    if target.ends_with('\n') {
        target.push('\n');
    } else {
        target.push_str("\n\n");
    }
}

fn normalize_lines(text: &str) -> String {
    let mut lines = Vec::new();
    let mut blank_run = 0usize;
    for raw in text.lines() {
        let trimmed = raw.trim_end();
        if trimmed.is_empty() {
            blank_run += 1;
            if blank_run <= 1 && !lines.is_empty() {
                lines.push("");
            }
        } else {
            blank_run = 0;
            lines.push(trimmed);
        }
    }
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn ssrf_blocks_private_loopback_link_local_and_ipv6_mapped_addresses() {
        for bad in [
            "http://127.0.0.1/admin",
            "http://10.0.0.5/secret",
            "http://172.16.0.1/",
            "http://192.168.1.1/",
            "http://169.254.169.254/latest/meta-data/",
            "http://0.0.0.0/",
            "http://[::1]/",
            "http://[fe80::1]/",
            "http://[fc00::1]/",
            "http://[::ffff:127.0.0.1]/",
            "http://localhost:8080/",
            "http://api.localhost/",
            "http://printer.local/",
            "http://metadata.internal/",
            "file:///C:/Windows/win.ini",
            "https://user:pass@example.com/",
        ] {
            assert!(
                validate_fetch_url(bad, false).is_err(),
                "expected SSRF block for {bad}"
            );
        }
        assert!(validate_fetch_url("https://example.com/docs", false).is_ok());
        assert!(validate_fetch_url("http://93.184.216.34/", false).is_ok());
    }

    #[test]
    fn forbidden_hop_by_hop_headers_are_rejected() {
        for h in FORBIDDEN_REQUEST_HEADERS {
            let err = validate_headers(&[(h.to_owned(), "x".to_owned())]);
            assert!(err.is_err(), "header {h} should be rejected");
        }
        assert!(validate_headers(&[("Accept".to_owned(), "application/json".to_owned())]).is_ok());
    }

    #[test]
    fn html_extractor_produces_clean_markdown_links_and_metadata() {
        let html = r#"<!doctype html>
        <html>
          <head>
            <title>Kopi &amp; Bakmi Jakarta</title>
            <meta name="description" content="Rekomendasi kuliner Sudirman">
            <meta property="og:title" content="Kuliner Sudirman">
            <link rel="canonical" href="https://example.com/kuliner">
            <style>.ad { display: none; }</style>
            <script>alert('xss')</script>
          </head>
          <body>
            <h1>Tempat Makan</h1>
            <p>Kunjungi <a href="/warung-a">Warung A</a> di dekat stasiun.</p>
            <ul><li>Bakmi Ayam</li><li>Es Kopi</li></ul>
          </body>
        </html>"#;
        let base = Url::parse("https://example.com/list").unwrap();
        let extracted = extract_html(html, Some(&base));
        assert!(extracted.markdown.contains("# Tempat Makan"));
        assert!(extracted
            .markdown
            .contains("[Warung A](https://example.com/warung-a)"));
        assert!(extracted.markdown.contains("- Bakmi Ayam"));
        assert!(!extracted.markdown.contains("alert('xss')"));
        assert_eq!(extracted.links.len(), 1);
        assert_eq!(
            extracted.metadata["title"].as_str(),
            Some("Kopi & Bakmi Jakarta")
        );
        assert_eq!(
            extracted.metadata["canonical"].as_str(),
            Some("https://example.com/kuliner")
        );
    }

    async fn spawn_mock_http(
        responses: Vec<Vec<u8>>,
    ) -> (u16, tokio::sync::oneshot::Receiver<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let mut recorded = Vec::new();
            for resp in responses {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = vec![0u8; 4096];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                recorded.push(String::from_utf8_lossy(&buf[..n]).into_owned());
                let _ = stream.write_all(&resp).await;
                let _ = stream.shutdown().await;
            }
            let _ = tx.send(recorded);
        });
        (port, rx)
    }

    #[tokio::test]
    async fn mock_http_supports_get_post_json_truncation_and_cross_origin_header_strip() {
        let client = reqwest::Client::builder()
            .redirect(Policy::none())
            .no_proxy()
            .build()
            .unwrap();

        // 1. JSON POST + response
        let body_json = r#"{"ok":true,"count":42}"#;
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body_json.len(),
            body_json
        );
        let (port, rx) = spawn_mock_http(vec![resp.into_bytes()]).await;
        let req = FetchRequest {
            url: format!("http://127.0.0.1:{port}/api"),
            method: HttpMethod::Post,
            headers: vec![("X-Custom".into(), "demo".into())],
            body: Some(r#"{"ping":1}"#.into()),
            mode: FetchMode::Json,
            max_bytes: 8192,
            timeout_ms: 5_000,
            follow_redirects: true,
        };
        let outcome = run_fetch(&client, &req, true).await.unwrap();
        let ans = format_answer(FetchMode::Json, outcome).unwrap();
        let ToolOutput::Json(val) = ans.output else {
            panic!("expected json");
        };
        assert_eq!(val["status"], 200);
        assert_eq!(val["json"]["count"], 42);
        let seen = rx.await.unwrap();
        assert!(seen[0].starts_with("POST /api"));
        assert!(seen[0].to_ascii_lowercase().contains("x-custom: demo"));

        // 2. Cross-origin redirect strips Authorization, Cookie, X-API-Key
        let (target_port, target_rx) = spawn_mock_http(vec![
            b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 4\r\nConnection: close\r\n\r\ndone".to_vec(),
        ])
        .await;
        let redir_resp = format!(
            "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{target_port}/final\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        let (redir_port, redir_rx) = spawn_mock_http(vec![redir_resp.into_bytes()]).await;
        let redir_req = FetchRequest {
            url: format!("http://127.0.0.1:{redir_port}/start"),
            method: HttpMethod::Get,
            headers: vec![
                ("Authorization".into(), "Bearer secret".into()),
                ("Cookie".into(), "sid=abc".into()),
                ("X-API-Key".into(), "key123".into()),
                ("Accept".into(), "text/plain".into()),
            ],
            body: None,
            mode: FetchMode::Text,
            max_bytes: 4096,
            timeout_ms: 5_000,
            follow_redirects: true,
        };
        let outcome = run_fetch(&client, &redir_req, true).await.unwrap();
        assert_eq!(outcome.redirects, 1);
        assert_eq!(String::from_utf8_lossy(&outcome.body), "done");
        let first_req = redir_rx.await.unwrap();
        assert!(first_req[0]
            .to_ascii_lowercase()
            .contains("authorization: bearer secret"));
        let second_req = target_rx.await.unwrap();
        let second_lower = second_req[0].to_ascii_lowercase();
        assert!(!second_lower.contains("authorization:"));
        assert!(!second_lower.contains("cookie:"));
        assert!(!second_lower.contains("x-api-key:"));
        assert!(second_lower.contains("accept: text/plain"));

        // 3. Body size cap truncation
        let big = "A".repeat(4096);
        let big_resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            big.len(),
            big
        );
        let (cap_port, _cap_rx) = spawn_mock_http(vec![big_resp.into_bytes()]).await;
        let cap_req = FetchRequest {
            url: format!("http://127.0.0.1:{cap_port}/big"),
            method: HttpMethod::Get,
            headers: Vec::new(),
            body: None,
            mode: FetchMode::Raw,
            max_bytes: 1_024,
            timeout_ms: 5_000,
            follow_redirects: false,
        };
        let outcome = run_fetch(&client, &cap_req, true).await.unwrap();
        assert!(outcome.truncated);
        assert_eq!(outcome.body.len(), 1_024);
    }

    #[tokio::test]
    async fn per_hop_redirect_to_loopback_is_blocked_in_production_mode() {
        // Production SSRF validation rejects redirect target to 127.0.0.1 / 169.254.169.254
        let origin = Url::parse("https://public.example.com/start").unwrap();
        let hop = origin
            .join("http://169.254.169.254/latest/meta-data/")
            .unwrap();
        assert!(validate_fetch_url(hop.as_str(), false).is_err());
        let hop2 = origin.join("http://127.0.0.1:47831/mcp").unwrap();
        assert!(validate_fetch_url(hop2.as_str(), false).is_err());
    }
}
