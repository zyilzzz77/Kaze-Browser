//! What an app says about itself. Nothing is kept: the client id holds the
//! app's name and its addresses, and is checked again every time it comes
//! back, because anybody could have written it.
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde_json::{json, Value};
use url::Url;

use crate::text::clean_line;

const MAX_NAME_CHARS: usize = 40;
const NAMELESS: &str = "An app";
const MAX_REDIRECTS: usize = 5;
const MAX_REDIRECT_BYTES: usize = 200;
const MAX_CLIENT_ID_BYTES: usize = 4 * 1024;

/// An app that wants to sign in. The name is its own claim.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Client {
    pub(super) name: String,
    redirects: Vec<Url>,
}

impl Client {
    /// Reads a registration. `None` when no address is left that an app on
    /// this computer could be waiting at.
    pub(super) fn register(name: Option<&str>, redirects: &[Value], port: u16) -> Option<Self> {
        let redirects: Vec<_> = redirects
            .iter()
            .filter_map(Value::as_str)
            .filter_map(|redirect| read_redirect(redirect, port))
            .take(MAX_REDIRECTS)
            .collect();
        (!redirects.is_empty()).then(|| Self {
            name: clean_name(name.unwrap_or_default()),
            redirects,
        })
    }

    pub(super) fn redirects(&self) -> Vec<&str> {
        self.redirects.iter().map(Url::as_str).collect()
    }

    pub(super) fn id(&self) -> String {
        let claims = json!({"name": self.name, "redirects": self.redirects()});
        URL_SAFE_NO_PAD.encode(claims.to_string())
    }

    pub(super) fn read(id: &str, port: u16) -> Option<Self> {
        if id.len() > MAX_CLIENT_ID_BYTES {
            return None;
        }
        let claims: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(id).ok()?).ok()?;
        let redirects = claims.get("redirects")?.as_array()?;
        if redirects.len() > MAX_REDIRECTS {
            return None;
        }
        Self::register(claims.get("name")?.as_str(), redirects, port)
    }

    /// The address to go back to, if the app registered it. An app picks a
    /// free port each time, so that may differ.
    pub(super) fn redirect(&self, wanted: &str, port: u16) -> Option<Url> {
        let wanted = read_redirect(wanted, port)?;
        let anywhere = without_port(&wanted)?;
        self.redirects
            .iter()
            .any(|known| without_port(known).as_ref() == Some(&anywhere))
            .then_some(wanted)
    }
}

fn clean_name(name: &str) -> String {
    let name = clean_line(name, MAX_NAME_CHARS);
    if name.is_empty() {
        NAMELESS.to_owned()
    } else {
        name
    }
}

/// Only an app on this computer can be waiting at such an address, and never
/// Zephium itself.
fn read_redirect(text: &str, own_port: u16) -> Option<Url> {
    if text.len() > MAX_REDIRECT_BYTES || !text.bytes().all(|byte| byte.is_ascii_graphic()) {
        return None;
    }
    // Before the parser smooths out other spellings.
    let after_host = ["http://127.0.0.1", "http://localhost"]
        .iter()
        .find_map(|start| text.strip_prefix(start))?;
    if !(after_host.is_empty() || after_host.starts_with([':', '/', '?'])) {
        return None;
    }
    let url = Url::parse(text).ok()?;
    let port = url.port_or_known_default()?;
    let ours = url.scheme() == "http"
        && matches!(url.host_str(), Some("127.0.0.1" | "localhost"))
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
        && port != 0
        && port != own_port;
    ours.then_some(url)
}

fn without_port(url: &Url) -> Option<Url> {
    let mut url = url.clone();
    url.set_port(None).ok()?;
    Some(url)
}

/// Such as `127.0.0.1:51004`, for the person and for the page's policy.
pub(super) fn host_and_port(url: &Url) -> String {
    format!(
        "{}:{}",
        url.host_str().unwrap_or_default(),
        url.port_or_known_default().unwrap_or_default()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const PORT: u16 = 47831;

    #[test]
    fn redirects_to_our_port_https_a_scheme_or_a_name_with_userinfo_are_refused() {
        for good in [
            "http://127.0.0.1:51004/callback",
            "http://localhost:51004/callback?from=x",
            "http://localhost",
            "http://127.0.0.1?x",
        ] {
            assert!(read_redirect(good, PORT).is_some(), "{good}");
        }
        for bad in [
            "http://127.0.0.1:47831/authorize",
            "http://localhost:47831/",
            "http://localhost:0/",
            "https://127.0.0.1:51004/callback",
            "HTTP://127.0.0.1:51004/callback",
            "myapp://callback",
            "javascript:alert(1)",
            "http://user@127.0.0.1:51004/",
            "http://127.0.0.1:51004@evil.example/",
            "http://127.0.0.1@evil.example/",
            "http://@127.0.0.1:51004/",
            "http://localhost.evil.example/",
            "http://127.0.0.1.evil.example/",
            "http://127.1:51004/",
            "http://2130706433/",
            "http://[::1]:51004/",
            "http://192.168.1.2/",
            "http://127.0.0.1:51004/#here",
            "http://127.0.0.1:51004/#",
            "http://127.0.0.1\\@evil.example/",
            "http://127.0.0.1:51004/a b",
            "http://127.0.0.1:51004/\r\nX: y",
            " http://127.0.0.1:51004/",
            "http://127.0.0.1:99999/",
            "",
            &format!("http://127.0.0.1/{}", "x".repeat(200)),
        ] {
            assert!(read_redirect(bad, PORT).is_none(), "{bad}");
        }
    }

    #[test]
    fn a_client_id_reads_back_and_only_the_port_may_change() {
        let redirects = [
            json!("https://claude.ai/callback"),
            json!(5),
            json!("http://localhost:1000/callback"),
        ];
        let client = Client::register(Some("Codex"), &redirects, PORT).unwrap();
        assert_eq!(client.redirects(), ["http://localhost:1000/callback"]);
        assert_eq!(Client::read(&client.id(), PORT).as_ref(), Some(&client));
        let back = client.redirect("http://localhost:2000/callback", PORT);
        assert_eq!(host_and_port(&back.unwrap()), "localhost:2000");
        for other in [
            "http://127.0.0.1:1000/callback",
            "http://localhost:1000/callback/",
            "http://localhost:1000/callback?x=1",
            "http://localhost:1000/",
            "http://localhost:47831/callback",
        ] {
            assert!(client.redirect(other, PORT).is_none(), "{other}");
        }
        assert!(Client::register(Some("x"), &redirects[..2], PORT).is_none());
        assert!(Client::register(Some("x"), &[], PORT).is_none());
    }

    #[test]
    fn a_client_id_from_a_stranger_gets_no_further() {
        let encode = |claims: Value| URL_SAFE_NO_PAD.encode(claims.to_string());
        let home = "http://localhost:1000/";
        let named = |name: &str| encode(json!({"name": name, "redirects": [home]}));
        assert_eq!(
            Client::read(&named("Zeph\u{202e}ium\n\u{200b}"), PORT)
                .unwrap()
                .name,
            "Zephium"
        );
        assert_eq!(Client::read(&named(" \u{0}"), PORT).unwrap().name, NAMELESS);
        let long = Client::read(&named(&"x".repeat(90)), PORT).unwrap();
        assert_eq!(long.name.len(), MAX_NAME_CHARS);
        for bad in [
            String::new(),
            "not base64!".into(),
            encode(json!([])),
            encode(json!({"name": "x"})),
            encode(json!({"name": 5, "redirects": home})),
            encode(json!({"name": "x", "redirects": []})),
            encode(json!({"name": "x", "redirects": ["https://evil.example/"]})),
            encode(json!({"name": "x", "redirects": vec![home; 6]})),
            named(&"x".repeat(5_000)),
        ] {
            assert!(Client::read(&bad, PORT).is_none(), "{bad}");
        }
    }
}
