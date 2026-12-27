//! The way to Google: no redirects, bounded answers, bounded time.

use std::time::Duration;

use reqwest::header::HeaderMap;
use reqwest::redirect::Policy;
use reqwest::{RequestBuilder, StatusCode};
use url::Url;
use zeroize::Zeroizing;

use crate::CloudError;

const CONNECT: Duration = Duration::from_secs(10);
const ANSWER: Duration = Duration::from_secs(60);
/// An answer that is not a file.
pub(crate) const SMALL: usize = 1024 * 1024;

/// How requests leave the device: the way the person chose for their Space.
#[derive(Default)]
pub enum Route {
    #[default]
    System,
    Direct,
    Proxy {
        url: String,
        user: Option<String>,
        password: Option<Zeroizing<String>>,
    },
}

/// Where Google answers. Only a test names others.
#[derive(Clone, Debug)]
pub struct Endpoints {
    pub authorize: Url,
    pub token: Url,
    pub revoke: Url,
    pub userinfo: Url,
    pub files: Url,
    pub upload: Url,
}

impl Endpoints {
    pub fn google() -> Result<Self, CloudError> {
        let at = |text: &str| Url::parse(text).map_err(|_| CloudError::Malformed);
        Ok(Self {
            authorize: at("https://accounts.google.com/o/oauth2/v2/auth")?,
            token: at("https://oauth2.googleapis.com/token")?,
            revoke: at("https://oauth2.googleapis.com/revoke")?,
            userinfo: at("https://openidconnect.googleapis.com/v1/userinfo")?,
            files: at("https://www.googleapis.com/drive/v3/files")?,
            upload: at("https://www.googleapis.com/upload/drive/v3/files")?,
        })
    }
}

pub struct Http {
    pub(crate) client: reqwest::Client,
    pub(crate) endpoints: Endpoints,
}

impl Http {
    /// Fails when the route cannot be built. There is no way around a proxy:
    /// a direct connection would show an address the person meant to hide.
    pub fn new(endpoints: Endpoints, route: &Route) -> Result<Self, CloudError> {
        let base = reqwest::Client::builder()
            .redirect(Policy::none())
            .connect_timeout(CONNECT)
            .timeout(ANSWER)
            .pool_max_idle_per_host(1)
            .pool_idle_timeout(Duration::from_secs(20));
        let routed = match route {
            Route::System => base,
            Route::Direct => base.no_proxy(),
            Route::Proxy {
                url,
                user,
                password,
            } => {
                let mut proxy = reqwest::Proxy::all(url).map_err(|_| CloudError::Offline)?;
                if let Some(user) = user {
                    let password = password.as_ref().map_or("", |password| password.as_str());
                    proxy = proxy.basic_auth(user, password);
                }
                base.no_proxy().proxy(proxy)
            }
        };
        Ok(Self {
            client: routed.build().map_err(|_| CloudError::Offline)?,
            endpoints,
        })
    }

    /// Sends one request and reads the whole answer, if it fits in `most`.
    pub(crate) async fn send(
        &self,
        request: RequestBuilder,
        most: usize,
    ) -> Result<(StatusCode, HeaderMap, Zeroizing<Vec<u8>>), CloudError> {
        let mut answer = request.send().await.map_err(|_| CloudError::Offline)?;
        let (status, headers) = (answer.status(), answer.headers().clone());
        let mut body = Zeroizing::new(Vec::new());
        while let Some(chunk) = answer.chunk().await.map_err(|_| CloudError::Offline)? {
            if body.len() + chunk.len() > most {
                return Err(CloudError::TooLarge);
            }
            body.extend_from_slice(&chunk);
        }
        Ok((status, headers, body))
    }
}
