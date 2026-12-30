//! Native MCP Resources (`resources/list` & `resources/read`) exposing read-only
//! browser context and the embedded `SKILL.md` guide.

use serde_json::{json, Value};
use url::Url;

use crate::prompts::SKILL_MARKDOWN;

/// Standard MCP JSON-RPC error code when a requested resource URI is unknown.
pub(crate) const RESOURCE_NOT_FOUND: i64 = -32002;

pub const URI_SKILLS_GUIDE: &str = "kaze://skills/guide";
pub const URI_TABS_OPEN: &str = "kaze://tabs/open";
pub const URI_TAB_ACTIVE: &str = "kaze://tab/active";
pub const URI_DOWNLOADS_RECENT: &str = "kaze://downloads/recent";

/// Live resources that require querying the running Zephium browser.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LiveResource {
    TabsOpen,
    TabActive,
    DownloadsRecent,
}

impl LiveResource {
    pub fn uri(self) -> &'static str {
        match self {
            Self::TabsOpen => URI_TABS_OPEN,
            Self::TabActive => URI_TAB_ACTIVE,
            Self::DownloadsRecent => URI_DOWNLOADS_RECENT,
        }
    }

    pub fn mime_type(self) -> &'static str {
        "application/json"
    }
}

/// Resolution of a `resources/read` URI.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ResolvedResource {
    StaticGuide,
    Live(LiveResource),
}

pub(crate) fn resolve(uri: &str) -> Option<ResolvedResource> {
    match uri {
        URI_SKILLS_GUIDE => Some(ResolvedResource::StaticGuide),
        URI_TABS_OPEN => Some(ResolvedResource::Live(LiveResource::TabsOpen)),
        URI_TAB_ACTIVE => Some(ResolvedResource::Live(LiveResource::TabActive)),
        URI_DOWNLOADS_RECENT => Some(ResolvedResource::Live(LiveResource::DownloadsRecent)),
        _ => None,
    }
}

/// Returns the JSON array for `resources/list`.
pub(crate) fn listing() -> Vec<Value> {
    vec![
        json!({
            "uri": URI_SKILLS_GUIDE,
            "name": "Zephium Browser MCP Skill Guide",
            "description": "Complete SKILL.md manual covering all 34 Zephium MCP tools, workflows, and security guardrails.",
            "mimeType": "text/markdown",
        }),
        json!({
            "uri": URI_TABS_OPEN,
            "name": "Open Tabs",
            "description": "Read-only JSON list of non-private open tabs in the active Space (sensitive URL fragments and tokens stripped).",
            "mimeType": "application/json",
        }),
        json!({
            "uri": URI_TAB_ACTIVE,
            "name": "Active Tab",
            "description": "Read-only JSON metadata of the active non-private tab (null if private or internal Zephium page).",
            "mimeType": "application/json",
        }),
        json!({
            "uri": URI_DOWNLOADS_RECENT,
            "name": "Recent Downloads",
            "description": "Read-only JSON list of recent completed downloads in the active non-private Space (filename, size_bytes, mime, completed_at).",
            "mimeType": "application/json",
        }),
    ]
}

/// Formats the static `zephium://skills/guide` resource response.
pub(crate) fn guide_result() -> Value {
    text_result(URI_SKILLS_GUIDE, "text/markdown", SKILL_MARKDOWN)
}

/// Formats a `resources/read` text result payload.
pub(crate) fn text_result(uri: &str, mime_type: &str, text: &str) -> Value {
    json!({
        "contents": [
            {
                "uri": uri,
                "mimeType": mime_type,
                "text": text,
            }
        ]
    })
}

/// Query parameter keys that may carry credentials or session tokens.
const SENSITIVE_QUERY_KEYS: &[&str] = &[
    "token",
    "access_token",
    "id_token",
    "refresh_token",
    "key",
    "api_key",
    "apikey",
    "secret",
    "auth",
    "authorization",
    "code",
    "password",
    "passwd",
    "pwd",
    "session",
    "session_id",
    "sid",
    "sig",
    "signature",
    "jwt",
    "cookie",
    "otp",
];

/// Sanitizes a tab URL for read-only MCP resources:
/// - Returns `None` for non-web/internal schemes (`zephium://`, `about:`, `file:`, etc.).
/// - Strips `#fragment` and any sensitive query parameters.
pub fn sanitize_resource_url(raw: &str) -> Option<String> {
    let mut parsed = Url::parse(raw).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    parsed.set_fragment(None);
    if !parsed.username().is_empty() {
        let _ = parsed.set_username("");
    }
    if parsed.password().is_some() {
        let _ = parsed.set_password(None);
    }
    if parsed.query().is_some() {
        let kept: Vec<(String, String)> = parsed
            .query_pairs()
            .filter(|(k, _)| {
                let lower = k.to_ascii_lowercase();
                !SENSITIVE_QUERY_KEYS
                    .iter()
                    .any(|secret| lower == *secret || lower.ends_with(&format!("_{secret}")))
            })
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        if kept.is_empty() {
            parsed.set_query(None);
        } else {
            let mut pairs = parsed.query_pairs_mut();
            pairs.clear();
            for (k, v) in kept {
                pairs.append_pair(&k, &v);
            }
        }
    }
    Some(parsed.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resource_listing_and_resolution_cover_all_four_uris() {
        let list = listing();
        assert_eq!(list.len(), 4);
        assert_eq!(
            resolve(URI_SKILLS_GUIDE),
            Some(ResolvedResource::StaticGuide)
        );
        assert_eq!(
            resolve(URI_TABS_OPEN),
            Some(ResolvedResource::Live(LiveResource::TabsOpen))
        );
        assert_eq!(
            resolve(URI_TAB_ACTIVE),
            Some(ResolvedResource::Live(LiveResource::TabActive))
        );
        assert_eq!(
            resolve(URI_DOWNLOADS_RECENT),
            Some(ResolvedResource::Live(LiveResource::DownloadsRecent))
        );
        assert_eq!(resolve("kaze://unknown"), None);
        assert_eq!(resolve("zephium://unknown"), None);
    }

    #[test]
    fn sanitize_url_blocks_internal_schemes_and_strips_secrets() {
        assert_eq!(sanitize_resource_url("kaze://settings"), None);
        assert_eq!(sanitize_resource_url("zephium://settings"), None);
        assert_eq!(sanitize_resource_url("about:blank"), None);
        assert_eq!(sanitize_resource_url("file:///C:/secret.txt"), None);
        assert_eq!(
            sanitize_resource_url(
                "https://user:pass@example.com/path?q=rust&access_token=abc&client_secret=xyz#frag"
            ),
            Some("https://example.com/path?q=rust".into())
        );
        assert_eq!(
            sanitize_resource_url("https://example.com/cb?code=123456#state=abc"),
            Some("https://example.com/cb".into())
        );
    }
}
