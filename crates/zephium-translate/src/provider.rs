//! What a translation service is asked and how its answer is read. Both are
//! pure, so every shape is tested without a network.

use std::net::IpAddr;
use std::time::Duration;

use url::{Host, Url};
use zephium_credentials::dpapi::Zeroizing;

use crate::{Lang, Limits, TranslateError};

mod deepl;
mod google;
mod libre;
mod ollama;

pub use deepl::DeepL;
pub use google::Google;
pub use libre::LibreTranslate;
pub use ollama::Ollama;

pub trait Provider: Send + Sync {
    fn limits(&self) -> Limits;

    fn request(&self, query: &Query<'_>) -> Result<Request, TranslateError>;

    /// Exactly `expected` texts, in order, or an error.
    fn reply(
        &self,
        status: u16,
        body: &[u8],
        expected: usize,
    ) -> Result<Vec<String>, TranslateError>;

    /// How long one request may take.
    fn patience(&self) -> Duration {
        Duration::from_secs(15)
    }

    /// Whether a refused request may be tried again as two halves: some
    /// servers cap a batch below what they document.
    fn halves(&self) -> bool {
        false
    }
}

/// `source` is what the detector found; without it the service guesses.
pub struct Query<'a> {
    pub source: Option<&'static Lang>,
    pub target: &'static Lang,
    pub texts: &'a [String],
}

pub struct Request {
    pub url: Url,
    pub headers: Vec<(&'static str, Zeroizing<String>)>,
    pub body: Body,
}

pub struct Body {
    pub kind: &'static str,
    pub bytes: Zeroizing<Vec<u8>>,
}

impl Body {
    fn json(value: &serde_json::Value) -> Result<Self, TranslateError> {
        Ok(Self {
            kind: "application/json",
            bytes: Zeroizing::new(serde_json::to_vec(value).map_err(|_| TranslateError::BadReply)?),
        })
    }
}

impl std::fmt::Debug for Request {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Request")
            .field("method", &"POST")
            .field("host", &self.url.host_str())
            .finish_non_exhaustive()
    }
}

/// The reason in a status any service may give, unless it is a success.
fn refusal(status: u16) -> Option<TranslateError> {
    Some(match status {
        200..=299 => return None,
        401 | 403 => TranslateError::BadKey,
        408 | 504 => TranslateError::TimedOut,
        413 => TranslateError::TooLong,
        429 => TranslateError::Busy { after: None },
        other => TranslateError::Failed(other),
    })
}

/// The address of a service the person runs or chose: `https` anywhere, plain
/// `http` only on this device or a private address, and nothing hidden in it.
pub fn address(typed: &str) -> Result<Url, TranslateError> {
    let typed = typed.trim();
    if typed.is_empty() || typed.len() > 2048 {
        return Err(TranslateError::BadAddress);
    }
    let url = Url::parse(typed).map_err(|_| TranslateError::BadAddress)?;
    let plain = !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some();
    let reachable = match url.scheme() {
        "https" => url.host().is_some(),
        "http" => loopback(&url) || private(&url),
        _ => false,
    };
    if plain || !reachable {
        return Err(TranslateError::BadAddress);
    }
    Ok(url)
}

/// `path` under a base address, whatever path the base has already.
fn under(base: &Url, path: &str) -> Url {
    let mut url = base.clone();
    url.set_path(&format!("{}/{path}", base.path().trim_end_matches('/')));
    url
}

pub(crate) fn loopback(url: &Url) -> bool {
    match url.host() {
        Some(Host::Domain(name)) => name.eq_ignore_ascii_case("localhost"),
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

fn private(url: &Url) -> bool {
    let ip = match url.host() {
        Some(Host::Ipv4(ip)) => IpAddr::V4(ip),
        Some(Host::Ipv6(ip)) => IpAddr::V6(ip),
        _ => return false,
    };
    match ip {
        IpAddr::V4(ip) => ip.is_private(),
        IpAddr::V6(ip) => ip.is_unique_local(),
    }
}

/// Whether a key may travel to `url`: never in the clear over a network.
fn may_carry_key(url: &Url) -> bool {
    url.scheme() == "https" || loopback(url)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::find;

    pub(super) fn query<'a>(source: Option<&str>, target: &str, texts: &'a [String]) -> Query<'a> {
        Query {
            source: source.and_then(find),
            target: find(target).unwrap(),
            texts,
        }
    }

    pub(super) fn texts(texts: &[&str]) -> Vec<String> {
        texts.iter().map(|text| (*text).to_owned()).collect()
    }

    pub(super) fn json(request: &Request) -> serde_json::Value {
        serde_json::from_slice(&request.body.bytes).unwrap()
    }

    #[test]
    fn plain_http_stays_on_this_device_or_a_private_address() {
        for typed in [
            "https://translate.example",
            "https://translate.example/base/",
            "http://localhost:5000",
            "http://127.0.0.1:11434",
            "http://[::1]:5000",
            "http://192.168.1.4:5000",
            "http://10.0.0.2",
            "http://[fd00::1]",
        ] {
            assert!(address(typed).is_ok(), "{typed}");
        }
        for typed in [
            "",
            "translate.example",
            "http://translate.example",
            "http://8.8.8.8",
            "http://nas.local:5000",
            "http://localhost.example",
            "https://user@translate.example",
            "https://user:pass@translate.example",
            "https://translate.example/?key=1",
            "https://translate.example/#a",
            "file:///etc/passwd",
            "ftp://127.0.0.1",
        ] {
            assert_eq!(address(typed), Err(TranslateError::BadAddress), "{typed}");
        }
    }

    #[test]
    fn a_path_joins_any_base() {
        for (base, expected) in [
            ("https://a.example", "https://a.example/translate"),
            ("https://a.example/lt/", "https://a.example/lt/translate"),
        ] {
            let url = under(&address(base).unwrap(), "translate");
            assert_eq!(url.as_str(), expected);
        }
    }

    #[test]
    fn debug_shows_only_the_method_and_the_host() {
        let texts = texts(&["private words"]);
        let provider = DeepL::new(Zeroizing::new("secret-key".to_owned()));
        let request = provider.request(&query(None, "de", &texts)).unwrap();
        let shown = format!("{request:?}");
        assert!(shown.contains("api.deepl.com") && shown.contains("POST"));
        assert!(!shown.contains("secret") && !shown.contains("private"));
    }
}
