use std::time::Duration;

use reqwest::header::{HeaderName, HeaderValue, CONTENT_TYPE, RETRY_AFTER};
use reqwest::redirect::Policy;
use url::Url;
use zephium_credentials::dpapi::Zeroizing;

use crate::provider::{loopback, Provider, Query, Request};
use crate::TranslateError;

const CONNECT: Duration = Duration::from_secs(5);
const MAX_BODY: usize = 1024 * 1024;
const RETRIES: usize = 2;
const WAITS: [Duration; RETRIES] = [Duration::from_secs(1), Duration::from_secs(3)];
const LONGEST_WAIT: Duration = Duration::from_secs(10);

/// How requests leave the device: the way of the Space they are for.
pub enum Route {
    System,
    Direct,
    Proxy {
        url: String,
        user: Option<String>,
        password: Option<Zeroizing<String>>,
        bypass: Vec<String>,
    },
}

impl std::fmt::Debug for Route {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::System => "System",
            Self::Direct => "Direct",
            Self::Proxy { .. } => "Proxy",
        })
    }
}

pub struct Client {
    routed: reqwest::Client,
    direct: reqwest::Client,
    bypass: Vec<String>,
}

impl Client {
    /// Fails when the route cannot be built. There is no way around a proxy:
    /// a direct connection would show an address the person meant to hide.
    pub fn new(route: &Route) -> Result<Self, TranslateError> {
        let base = || {
            reqwest::Client::builder()
                .redirect(Policy::none())
                .connect_timeout(CONNECT)
                .pool_max_idle_per_host(2)
        };
        let direct = base()
            .no_proxy()
            .build()
            .map_err(|_| TranslateError::Offline)?;
        let (routed, bypass) = match route {
            Route::System => (base(), Vec::new()),
            Route::Direct => (base().no_proxy(), Vec::new()),
            Route::Proxy {
                url,
                user,
                password,
                bypass,
            } => {
                let mut proxy = reqwest::Proxy::all(url).map_err(|_| TranslateError::Offline)?;
                if let Some(user) = user {
                    let password = password.as_ref().map_or("", |password| password.as_str());
                    proxy = proxy.basic_auth(user, password);
                }
                (base().no_proxy().proxy(proxy), bypass.clone())
            }
        };
        Ok(Self {
            routed: routed.build().map_err(|_| TranslateError::Offline)?,
            direct,
            bypass,
        })
    }

    /// One text for each of the query's, in order, or a reason. Busy and slow
    /// services get two more tries.
    pub async fn translate(
        &self,
        provider: &dyn Provider,
        query: &Query<'_>,
    ) -> Result<Vec<String>, TranslateError> {
        let refused = match self.persist(provider, query).await {
            Err(error) => error,
            done => return done,
        };
        let too_many = matches!(
            refused,
            TranslateError::Failed(400) | TranslateError::TooLong
        );
        if !(too_many && provider.halves() && query.texts.len() > 1) {
            return Err(refused);
        }
        let (first, second) = query.texts.split_at(query.texts.len() / 2);
        let half = |texts| Query {
            source: query.source,
            target: query.target,
            texts,
        };
        let mut done = self.persist(provider, &half(first)).await?;
        done.extend(self.persist(provider, &half(second)).await?);
        Ok(done)
    }

    async fn persist(
        &self,
        provider: &dyn Provider,
        query: &Query<'_>,
    ) -> Result<Vec<String>, TranslateError> {
        let mut tries = 0;
        loop {
            let error = match self.once(provider, query).await {
                Err(error) => error,
                done => return done,
            };
            let Some(wait) = WAITS.get(tries).copied().and_then(|wait| match error {
                TranslateError::Busy { after } => Some(after.unwrap_or(wait).min(LONGEST_WAIT)),
                TranslateError::TimedOut | TranslateError::Failed(500..=599) => Some(wait),
                _ => None,
            }) else {
                return Err(error);
            };
            tries += 1;
            tokio::time::sleep(wait).await;
        }
    }

    async fn once(
        &self,
        provider: &dyn Provider,
        query: &Query<'_>,
    ) -> Result<Vec<String>, TranslateError> {
        let request = provider.request(query)?;
        let (status, after, body) = self.send(request, provider.patience()).await?;
        match provider.reply(status, &body, query.texts.len()) {
            Err(TranslateError::Busy { .. }) => Err(TranslateError::Busy { after }),
            answer => answer,
        }
    }

    async fn send(
        &self,
        request: Request,
        patience: Duration,
    ) -> Result<(u16, Option<Duration>, Vec<u8>), TranslateError> {
        let client = if loopback(&request.url) || bypassed(&request.url, &self.bypass) {
            &self.direct
        } else {
            &self.routed
        };
        let mut outgoing = client
            .post(request.url)
            .timeout(patience)
            .header(CONTENT_TYPE, request.body.kind)
            .body(request.body.bytes.to_vec());
        for (name, value) in &request.headers {
            let mut value = HeaderValue::from_str(value).map_err(|_| TranslateError::BadKey)?;
            value.set_sensitive(true);
            outgoing = outgoing.header(HeaderName::from_static(name), value);
        }
        let mut response = outgoing.send().await.map_err(|error| reason(&error))?;
        let status = response.status().as_u16();
        let after = response
            .headers()
            .get(RETRY_AFTER)
            .and_then(|value| value.to_str().ok()?.trim().parse().ok())
            .map(Duration::from_secs);
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|error| reason(&error))? {
            if body.len() + chunk.len() > MAX_BODY {
                return Err(TranslateError::BadReply);
            }
            body.extend_from_slice(&chunk);
        }
        Ok((status, after, body))
    }
}

fn reason(error: &reqwest::Error) -> TranslateError {
    if error.is_timeout() {
        TranslateError::TimedOut
    } else {
        TranslateError::Offline
    }
}

/// Whether a Space's proxy leaves this host alone: `*`, `<local>` for a name
/// without a dot, `*.lan`, `192.168.*`, or a domain with its subdomains.
fn bypassed(url: &Url, bypass: &[String]) -> bool {
    let Some(host) = url.host_str() else {
        return false;
    };
    let host = host.trim_matches(['[', ']']).to_ascii_lowercase();
    bypass.iter().any(|entry| {
        let entry = entry.trim().to_ascii_lowercase();
        if entry == "*" {
            return true;
        }
        if entry == "<local>" {
            return !host.contains(['.', ':']);
        }
        if let Some(head) = entry.strip_suffix('*') {
            return !head.is_empty() && !head.contains('*') && host.starts_with(head);
        }
        if let Some(domain) = entry.strip_prefix("*.") {
            return host.ends_with(&format!(".{domain}"));
        }
        let domain = entry.trim_start_matches('.').trim_matches(['[', ']']);
        !domain.is_empty()
            && (host == domain
                || host
                    .strip_suffix(domain)
                    .is_some_and(|rest| rest.ends_with('.')))
    })
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};
    use std::time::Instant;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;
    use crate::{address, find, Google, LibreTranslate, Limits};

    /// Answers each connection with the next reply; an empty one never comes.
    /// Returns its address and what it was sent.
    async fn server(replies: Vec<Vec<u8>>) -> (String, Arc<Mutex<Vec<Vec<u8>>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = listener.local_addr().unwrap().to_string();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        tokio::spawn(async move {
            for reply in replies {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut got = vec![0; 16 * 1024];
                let mut held = 0;
                loop {
                    let read = socket.read(&mut got[held..]).await.unwrap_or(0);
                    held += read;
                    let text = String::from_utf8_lossy(&got[..held]).to_ascii_lowercase();
                    let whole = text.split_once("\r\n\r\n").is_none_or(|(head, body)| {
                        let length = head
                            .split_once("content-length: ")
                            .and_then(|(_, rest)| rest.lines().next()?.parse().ok())
                            .unwrap_or(0);
                        body.len() >= length
                    });
                    if read == 0 || (whole && text.contains("\r\n\r\n")) || got[0] == 5 {
                        break;
                    }
                }
                got.truncate(held);
                log.lock().unwrap().push(got);
                if reply.is_empty() {
                    tokio::time::sleep(Duration::from_secs(30)).await;
                }
                let _ = socket.write_all(&reply).await;
                let _ = socket.shutdown().await;
            }
        });
        (at, seen)
    }

    fn answer(status: &str, extra: &str, body: &str) -> Vec<u8> {
        format!(
            "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n{extra}\r\n{body}",
            body.len()
        )
        .into_bytes()
    }

    fn libre(at: &str) -> LibreTranslate {
        LibreTranslate::new(address(&format!("http://{at}")).unwrap(), None)
    }

    async fn ask(
        client: &Client,
        provider: &dyn Provider,
        texts: &[&str],
    ) -> Result<Vec<String>, TranslateError> {
        let texts: Vec<String> = texts.iter().map(|text| (*text).to_owned()).collect();
        client
            .translate(
                provider,
                &Query {
                    source: find("en"),
                    target: find("de").unwrap(),
                    texts: &texts,
                },
            )
            .await
    }

    /// A provider that loses patience at once.
    struct Hasty(LibreTranslate);

    impl Provider for Hasty {
        fn limits(&self) -> Limits {
            self.0.limits()
        }
        fn request(&self, query: &Query<'_>) -> Result<Request, TranslateError> {
            self.0.request(query)
        }
        fn reply(&self, s: u16, b: &[u8], n: usize) -> Result<Vec<String>, TranslateError> {
            self.0.reply(s, b, n)
        }
        fn patience(&self) -> Duration {
            Duration::from_millis(100)
        }
    }

    #[tokio::test]
    async fn an_answer_comes_back_and_a_loopback_server_needs_no_proxy() {
        let (at, seen) = server(vec![answer(
            "200 OK",
            "",
            r#"{"translatedText":["Hallo"]}"#,
        )])
        .await;
        let client = Client::new(&Route::Proxy {
            url: "http://127.0.0.1:1".into(),
            user: None,
            password: None,
            bypass: vec![],
        })
        .unwrap();
        assert_eq!(ask(&client, &libre(&at), &["Hi"]).await.unwrap(), ["Hallo"]);
        let sent = String::from_utf8(seen.lock().unwrap()[0].clone()).unwrap();
        assert!(sent.starts_with("POST /translate HTTP/1.1"));
        let lower = sent.to_ascii_lowercase();
        assert!(!lower.contains("zephium") && !lower.contains("user-agent"));
    }

    #[tokio::test]
    async fn a_redirect_is_not_followed() {
        let (at, seen) = server(vec![
            answer("302 Found", "location: /elsewhere\r\n", ""),
            answer("200 OK", "", r#"{"translatedText":["Hallo"]}"#),
        ])
        .await;
        let client = Client::new(&Route::Direct).unwrap();
        assert_eq!(
            ask(&client, &libre(&at), &["Hi"]).await,
            Err(TranslateError::Failed(302))
        );
        assert_eq!(seen.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn an_endless_answer_is_cut_off() {
        let (at, _) = server(vec![answer("200 OK", "", &"x".repeat(MAX_BODY + 1))]).await;
        let client = Client::new(&Route::Direct).unwrap();
        assert_eq!(
            ask(&client, &libre(&at), &["Hi"]).await,
            Err(TranslateError::BadReply)
        );
    }

    #[tokio::test]
    async fn a_busy_service_is_asked_again_after_the_time_it_names() {
        let (at, seen) = server(vec![
            answer("429 Too Many Requests", "retry-after: 0\r\n", "<html>"),
            answer("429 Too Many Requests", "retry-after: 0\r\n", "<html>"),
            answer("200 OK", "", r#"{"translatedText":["Hallo"]}"#),
        ])
        .await;
        let client = Client::new(&Route::Direct).unwrap();
        assert_eq!(ask(&client, &libre(&at), &["Hi"]).await.unwrap(), ["Hallo"]);
        assert_eq!(seen.lock().unwrap().len(), 3);
    }

    #[tokio::test]
    async fn a_silent_service_times_out_after_three_tries() {
        let (at, _) = server(vec![Vec::new()]).await;
        let client = Client::new(&Route::Direct).unwrap();
        let start = Instant::now();
        assert_eq!(
            ask(&client, &Hasty(libre(&at)), &["Hi"]).await,
            Err(TranslateError::TimedOut)
        );
        assert!(start.elapsed() >= WAITS[0] + WAITS[1]);
    }

    #[tokio::test]
    async fn a_batch_a_server_finds_too_large_goes_as_two_halves_once() {
        let (at, seen) = server(vec![
            answer("400 Bad Request", "", "{}"),
            answer("200 OK", "", r#"{"translatedText":["A"]}"#),
            answer("200 OK", "", r#"{"translatedText":["B","C"]}"#),
        ])
        .await;
        let client = Client::new(&Route::Direct).unwrap();
        assert_eq!(
            ask(&client, &libre(&at), &["a", "b", "c"]).await.unwrap(),
            ["A", "B", "C"]
        );
        assert_eq!(seen.lock().unwrap().len(), 3);
        let (at, seen) = server(vec![
            answer("400 Bad Request", "", "{}"),
            answer("400 Bad Request", "", "{}"),
        ])
        .await;
        assert_eq!(
            ask(&client, &libre(&at), &["a", "b"]).await,
            Err(TranslateError::Failed(400))
        );
        assert_eq!(seen.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn a_spaces_proxy_carries_every_request_or_nothing_goes() {
        for (scheme, first) in [
            ("http", &b"CONNECT translate.googleapis.com:443"[..]),
            ("socks5h", &[5u8][..]),
        ] {
            let (at, seen) = server(vec![answer("502 Bad Gateway", "", "")]).await;
            let client = Client::new(&Route::Proxy {
                url: format!("{scheme}://{at}"),
                user: None,
                password: None,
                bypass: vec!["example.com".into()],
            })
            .unwrap();
            assert_eq!(
                ask(&client, &Google, &["Hi"]).await,
                Err(TranslateError::Offline)
            );
            assert!(seen.lock().unwrap()[0].starts_with(first), "{scheme}");
        }
        let broken = Route::Proxy {
            url: "not a proxy".into(),
            user: None,
            password: None,
            bypass: vec![],
        };
        assert!(Client::new(&broken).is_err());
    }

    #[test]
    fn a_bypass_list_reads_as_it_does_for_pages() {
        let skips = |host: &str, entry: &str| {
            bypassed(
                &Url::parse(&format!("https://{host}")).unwrap(),
                &[entry.to_owned()],
            )
        };
        for (host, entry) in [
            ("a.example", "*"),
            ("nas", "<local>"),
            ("nas.lan", "*.lan"),
            ("cdn.example.com", "example.com"),
            ("example.com", ".example.com"),
            ("192.168.1.20", "192.168.*"),
        ] {
            assert!(skips(host, entry), "{host} {entry}");
        }
        for (host, entry) in [
            ("notexample.com", "example.com"),
            ("lan.example.com", "*.lan"),
            ("nas.lan", "<local>"),
            ("a.example", ""),
        ] {
            assert!(!skips(host, entry), "{host} {entry}");
        }
    }

    #[test]
    fn debug_of_a_route_shows_no_credentials() {
        let route = Route::Proxy {
            url: "http://proxy.example:1".into(),
            user: Some("me".into()),
            password: Some(Zeroizing::new("hidden".into())),
            bypass: vec![],
        };
        assert_eq!(format!("{route:?}"), "Proxy");
    }
}
