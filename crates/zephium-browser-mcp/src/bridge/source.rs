//! Where the bridge finds the running server.
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;

use url::{Host, Url};

use crate::Token;

/// How to reach the server.
#[derive(Clone, Debug)]
pub struct Connection {
    /// Such as `http://127.0.0.1:47831/mcp`.
    pub url: String,
    pub token: Token,
}

/// Why there is no server to reach.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Problem {
    /// The person has not turned the server on.
    Disabled,
    NotRunning,
    /// The connection details are missing or damaged.
    Unreadable,
    /// The person has not connected this app, or has disconnected it.
    Disconnected,
}

/// What came of asking for Zephium to be started.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Wake {
    Started,
    /// It was already on its way.
    Starting,
    /// The person closed it a moment ago.
    JustClosed,
    /// The person does not want it started, or this source cannot do it.
    No,
    Failed,
}

/// Asked at the start, and again when the server cannot be reached or does
/// not accept the token. It may read files.
pub trait Source: Send + Sync {
    fn connection(&self) -> Result<Connection, Problem>;

    /// Starts Zephium, because an agent wants to use it and it is closed. It
    /// may take a while, but not longer than starting a program does.
    fn wake(&self) -> Wake {
        Wake::No
    }
}

/// A server address the bridge may send the token to.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Address {
    pub(super) socket: SocketAddr,
    /// For the `Host` header.
    pub(super) host: String,
    pub(super) path: String,
}

impl Address {
    /// Only plain HTTP to this computer: anything else would carry the token,
    /// and with it the person's logins, over the network.
    pub(super) fn read(url: &str) -> Option<Self> {
        let url = Url::parse(url).ok()?;
        let plain = url.scheme() == "http"
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none();
        if !plain {
            return None;
        }
        let ip = match url.host()? {
            // Not looked up, so that no name server and no hosts file has a say.
            Host::Domain(name) if name.eq_ignore_ascii_case("localhost") => {
                IpAddr::V4(Ipv4Addr::LOCALHOST)
            }
            Host::Domain(_) => return None,
            Host::Ipv4(ip) => IpAddr::V4(ip),
            Host::Ipv6(ip) => IpAddr::V6(ip),
        };
        let port = url.port_or_known_default()?;
        ip.is_loopback().then(|| Self {
            socket: SocketAddr::new(ip, port),
            host: format!("{}:{port}", url.host_str().unwrap_or("localhost")),
            path: url.path().to_owned(),
        })
    }
}

/// Lets the environment replace the address, the token or both. A value that
/// is set but not usable is a problem, never a reason to use another one.
pub fn from_environment(
    url: Option<String>,
    token: Option<String>,
    else_: Arc<dyn Source>,
) -> Arc<dyn Source> {
    let set = |value: Option<String>| {
        value
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
    };
    let (url, token) = (set(url), set(token));
    if url.is_none() && token.is_none() {
        return else_;
    }
    Arc::new(Override {
        url: url.map(|url| Address::read(&url).map(|_| url)),
        token: token.map(|token| Token::parse(&token)),
        else_,
    })
}

struct Override {
    /// The inner `None` stands for a value that is set but not usable.
    url: Option<Option<String>>,
    token: Option<Option<Token>>,
    else_: Arc<dyn Source>,
}

impl Source for Override {
    fn connection(&self) -> Result<Connection, Problem> {
        if matches!(self.url, Some(None)) || matches!(self.token, Some(None)) {
            return Err(Problem::Unreadable);
        }
        if let (Some(Some(url)), Some(Some(token))) = (&self.url, &self.token) {
            return Ok(Connection {
                url: url.clone(),
                token: token.clone(),
            });
        }
        let mut connection = self.else_.connection()?;
        if let Some(Some(url)) = &self.url {
            connection.url.clone_from(url);
        }
        if let Some(Some(token)) = &self.token {
            connection.token = token.clone();
        }
        Ok(connection)
    }

    fn wake(&self) -> Wake {
        // Starting Zephium brings nothing to another address.
        if self.url.is_some() {
            Wake::No
        } else {
            self.else_.wake()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixed(Result<Connection, Problem>);

    impl Source for Fixed {
        fn connection(&self) -> Result<Connection, Problem> {
            self.0.clone()
        }

        fn wake(&self) -> Wake {
            Wake::Started
        }
    }

    fn stored() -> (Arc<dyn Source>, Token) {
        let token = Token::generate().unwrap();
        let connection = Connection {
            url: "http://127.0.0.1:47831/mcp".into(),
            token: token.clone(),
        };
        (Arc::new(Fixed(Ok(connection))), token)
    }

    #[test]
    fn only_plain_http_to_this_computer_is_an_address() {
        for good in [
            "http://127.0.0.1:47831/mcp",
            "http://localhost:47831/mcp",
            "http://LOCALHOST:47831/mcp",
            "http://[::1]:47831/mcp",
        ] {
            assert!(Address::read(good).is_some(), "{good}");
        }
        for bad in [
            "https://127.0.0.1:47831/mcp",
            "http://example.com/mcp",
            "http://localhost.example.com/mcp",
            "http://127.0.0.1.example.com/mcp",
            "http://192.168.1.2:47831/mcp",
            "http://0.0.0.0:47831/mcp",
            "http://user@127.0.0.1:47831/mcp",
            "http://127.0.0.1:47831/mcp?x=1",
            "127.0.0.1:47831",
            "file:///etc/passwd",
        ] {
            assert!(Address::read(bad).is_none(), "{bad}");
        }
        let address = Address::read("http://localhost:47831/mcp").unwrap();
        assert_eq!(address.host, "localhost:47831");
        assert_eq!(address.socket.to_string(), "127.0.0.1:47831");
        assert_eq!(address.path, "/mcp");
    }

    #[test]
    fn the_environment_replaces_what_it_sets() {
        let (source, token) = stored();
        let other = Token::generate().unwrap();
        let read = |url: Option<&str>, token: Option<&str>| {
            from_environment(url.map(Into::into), token.map(Into::into), source.clone())
                .connection()
        };
        let same = read(None, Some("  ")).unwrap();
        assert_eq!(same.token.expose(), token.expose());
        let moved = read(Some("http://localhost:5000/mcp"), None).unwrap();
        assert_eq!(moved.url, "http://localhost:5000/mcp");
        assert_eq!(moved.token.expose(), token.expose());
        let both = read(Some("http://localhost:5000/mcp"), Some(other.expose())).unwrap();
        assert_eq!(both.token.expose(), other.expose());
    }

    #[test]
    fn only_the_stored_address_is_worth_a_start() {
        let (source, token) = stored();
        let with = |url: Option<&str>, token: Option<&str>| {
            from_environment(url.map(Into::into), token.map(Into::into), source.clone()).wake()
        };
        assert_eq!(with(None, None), Wake::Started);
        assert_eq!(with(None, Some(token.expose())), Wake::Started);
        assert_eq!(with(Some("http://127.0.0.1:1/mcp"), None), Wake::No);
    }

    #[test]
    fn an_unusable_value_never_falls_back() {
        let (source, token) = stored();
        for (url, token) in [
            (Some("http://example.com/mcp"), None),
            (Some("http://example.com/mcp"), Some(token.expose())),
            (None, Some("zph_mcp_short")),
        ] {
            let source =
                from_environment(url.map(Into::into), token.map(Into::into), source.clone());
            assert_eq!(source.connection().err(), Some(Problem::Unreadable));
        }
    }
}
