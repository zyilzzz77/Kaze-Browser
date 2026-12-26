//! The chosen service: its stored settings, the way its requests leave this
//! device, and the short memory of what it said.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use zephium_core::ids::ProfileId;
use zephium_core::network::ProxyMode;
use zephium_core::ports::store::AppSettingReadback;
use zephium_engine::OutboundProxy;
use zephium_translate::{
    address, forget, join, plan, seal, worth_sending, Cache, Client, Config, Lang, Limits,
    Provider, Query, Rejoin, Route, Segment, Service, TranslateError,
};

/// Outside the preferences the frame can read or write.
const SETTING: &str = "translate.service";
const REMEMBER: Duration = Duration::from_secs(300);
const MAX_MODEL: usize = 128;

static CACHE: Mutex<Option<(Instant, Cache)>> = Mutex::new(None);

/// Why the stored service is not known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Unknown {
    /// The store did not answer; what it holds may be fine.
    Unavailable,
    /// What it holds is no configuration. Saving a new one mends it.
    Broken,
}

fn read(stored: Option<AppSettingReadback>) -> Result<Config, Unknown> {
    match stored {
        Some(AppSettingReadback::Value(value)) => {
            Config::from_setting(Some(&value)).ok_or(Unknown::Broken)
        }
        Some(AppSettingReadback::Missing) => Ok(Config::default()),
        _ => Err(Unknown::Unavailable),
    }
}

/// The chosen service. One that is not known is never taken for the default:
/// the person may have chosen a service on this device.
pub(super) fn config() -> Result<Config, Unknown> {
    use zephium_core::ports::store::Store as _;
    read(
        crate::APP_STORE
            .get()
            .map(|store| store.app_setting_readback(SETTING)),
    )
}

/// The configuration settings show and change.
fn editable(stored: Result<Config, Unknown>) -> Option<Config> {
    match stored {
        Ok(config) => Some(config),
        Err(Unknown::Broken) => Some(Config::default()),
        Err(Unknown::Unavailable) => None,
    }
}

pub(super) fn view() -> Option<TranslateServiceView> {
    editable(config()).map(|config| (&config).into())
}

/// The chosen service's id; empty when it is not known.
pub(super) fn id() -> String {
    config().map_or_else(|_| String::new(), |config| config.service.id().to_owned())
}

/// What settings show. Whether a key is kept, never the key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub(crate) struct TranslateServiceView {
    /// `"google"` | `"deepl"` | `"libre"` | `"ollama"`
    pub provider: String,
    pub deepl_key_saved: bool,
    pub libre_url: String,
    pub libre_key_saved: bool,
    pub ollama_url: String,
    pub ollama_model: String,
}

impl From<&Config> for TranslateServiceView {
    fn from(config: &Config) -> Self {
        Self {
            provider: config.service.id().to_owned(),
            deepl_key_saved: config.deepl_key.is_some(),
            libre_url: config.libre_url.clone(),
            libre_key_saved: config.libre_key.is_some(),
            ollama_url: config.ollama_url.clone(),
            ollama_model: config.ollama_model.clone(),
        }
    }
}

/// A key left out is kept or forgotten, as `keep` says.
#[derive(Clone, Deserialize, Serialize, specta::Type)]
pub(crate) struct TranslateServiceInput {
    pub provider: String,
    pub deepl_key: Option<String>,
    pub keep_deepl_key: bool,
    pub libre_url: String,
    pub libre_key: Option<String>,
    pub keep_libre_key: bool,
    pub ollama_url: String,
    pub ollama_model: String,
}

impl std::fmt::Debug for TranslateServiceInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TranslateServiceInput")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TranslateServiceRefusal {
    /// Not an address a service can be reached at.
    Address,
    /// Not a key, or the system could not seal it.
    Key,
    Model,
    /// The settings could not be saved.
    Store,
}

/// The sealed key a save keeps: a new one typed, the stored one when asked
/// to, else none.
fn key_for_save(
    service: Service,
    previous: Option<&String>,
    typed: Option<&str>,
    keep: bool,
) -> Result<Option<String>, TranslateServiceRefusal> {
    match typed.map(str::trim).filter(|key| !key.is_empty()) {
        Some(key) => seal(service, key)
            .map(Some)
            .ok_or(TranslateServiceRefusal::Key),
        None if keep => Ok(previous.cloned()),
        None => {
            forget(service, previous.map(String::as_str));
            Ok(None)
        }
    }
}

fn url_for_save(typed: &str) -> Result<String, TranslateServiceRefusal> {
    let typed = typed.trim();
    if !typed.is_empty() {
        address(typed).map_err(|_| TranslateServiceRefusal::Address)?;
    }
    Ok(typed.to_owned())
}

/// Whether a key given for the server at `old` may be kept for the one at
/// `new`: another server must not be handed it.
fn same_server(old: &str, new: &str) -> bool {
    old.is_empty()
        || matches!((address(old), address(new)), (Ok(old), Ok(new)) if old.origin() == new.origin())
}

/// `input` over what is stored. An unusable part refuses the whole, and
/// nothing changes.
fn merged(
    previous: &Config,
    input: &TranslateServiceInput,
) -> Result<Config, TranslateServiceRefusal> {
    let service = Service::from_id(&input.provider).ok_or(TranslateServiceRefusal::Store)?;
    let model = input.ollama_model.trim();
    if model.chars().count() > MAX_MODEL || model.chars().any(char::is_control) {
        return Err(TranslateServiceRefusal::Model);
    }
    let (libre_url, ollama_url) = (
        url_for_save(&input.libre_url)?,
        url_for_save(&input.ollama_url)?,
    );
    Ok(Config {
        service,
        deepl_key: key_for_save(
            Service::DeepL,
            previous.deepl_key.as_ref(),
            input.deepl_key.as_deref(),
            input.keep_deepl_key,
        )?,
        libre_key: key_for_save(
            Service::Libre,
            previous.libre_key.as_ref(),
            input.libre_key.as_deref(),
            input.keep_libre_key && same_server(&previous.libre_url, &libre_url),
        )?,
        libre_url,
        ollama_url,
        ollama_model: model.to_owned(),
    })
}

/// Saves the service. What it said before may not be what it says now, so
/// that is forgotten.
pub(super) fn save(input: &TranslateServiceInput) -> Result<(), TranslateServiceRefusal> {
    use zephium_core::ports::store::Store as _;
    let previous = editable(config()).ok_or(TranslateServiceRefusal::Store)?;
    let config = merged(&previous, input)?;
    let saved = config.to_setting().is_some_and(|value| {
        crate::APP_STORE
            .get()
            .is_some_and(|store| store.set_app_setting(SETTING.to_owned(), value))
    });
    *CACHE.lock().unwrap_or_else(|p| p.into_inner()) = None;
    saved.then_some(()).ok_or(TranslateServiceRefusal::Store)
}

fn route(outbound: &OutboundProxy) -> Result<Route, TranslateError> {
    Ok(match outbound.mode {
        ProxyMode::Direct => Route::Direct,
        // Without its proxy a Space sends nothing.
        ProxyMode::Manual => Route::Proxy {
            url: outbound.url.clone().ok_or(TranslateError::Offline)?,
            user: outbound.username.clone(),
            password: outbound.password.clone(),
            bypass: outbound.bypass.clone(),
        },
        ProxyMode::System => Route::System,
        // Nothing here reads a proxy script, and what it would have said is
        // not known, so this is no reason to go out without it.
        ProxyMode::PacUrl => return Err(TranslateError::Offline),
    })
}

/// The service as one run uses it. A change of settings is for the next.
pub(super) struct Translator {
    client: Client,
    provider: Box<dyn Provider>,
    service: Service,
    source: Option<&'static Lang>,
    target: &'static Lang,
    /// Whether answers may be remembered: never those of a private page.
    remember: bool,
}

impl Translator {
    pub fn new(
        profile: ProfileId,
        source: Option<&'static Lang>,
        target: &'static Lang,
        private: bool,
    ) -> Result<Self, TranslateError> {
        let config = config().map_err(|_| TranslateError::Offline)?;
        Ok(Self {
            client: Client::new(&route(&zephium_engine::outbound_proxy_for(profile))?)?,
            provider: config.provider()?,
            service: config.service,
            source,
            target,
            remember: !private,
        })
    }

    pub fn limits(&self) -> Limits {
        self.provider.limits()
    }

    pub fn target(&self) -> &'static Lang {
        self.target
    }

    /// Adds a translation of each segment to `done`. On an error `done` holds
    /// what was made before it.
    pub async fn translate(
        &self,
        segments: Vec<Segment>,
        done: &mut Vec<Segment>,
    ) -> Result<(), TranslateError> {
        let mut missing = Vec::new();
        for segment in segments {
            if !worth_sending(&segment.text) {
                done.push(segment);
            } else if let Some(text) = self.remembered(&segment.text) {
                done.push(Segment {
                    id: segment.id,
                    text,
                });
            } else {
                missing.push(segment);
            }
        }
        let batches = plan(&missing, &self.provider.limits());
        let mut rejoin = Rejoin::default();
        for pair in batches.chunks(2) {
            let ask = |index: usize| async move {
                let Some(batch) = pair.get(index) else {
                    return Ok(Vec::new());
                };
                let texts = batch.texts();
                let query = Query {
                    source: self.source,
                    target: self.target,
                    texts: &texts,
                };
                let answer = self
                    .client
                    .translate(self.provider.as_ref(), &query)
                    .await?;
                join(batch, answer)
            };
            let (first, second) = tokio::join!(ask(0), ask(1));
            let mut failed = None;
            for answer in [first, second] {
                match answer {
                    Ok(pieces) => {
                        for made in rejoin.add(pieces) {
                            self.remember(&missing, &made);
                            done.push(made);
                        }
                    }
                    Err(error) => failed = failed.or(Some(error)),
                }
            }
            if let Some(error) = failed {
                return Err(error);
            }
        }
        Ok(())
    }

    fn remembered(&self, text: &str) -> Option<String> {
        if !self.remember {
            return None;
        }
        let mut held = CACHE.lock().unwrap_or_else(|p| p.into_inner());
        let (used, cache) = held.as_mut()?;
        *used = Instant::now();
        cache.get(self.service, self.source, self.target, text)
    }

    fn remember(&self, asked: &[Segment], made: &Segment) {
        let original = asked.iter().find(|segment| segment.id == made.id);
        let Some(original) = original.filter(|_| self.remember) else {
            return;
        };
        let mut held = CACHE.lock().unwrap_or_else(|p| p.into_inner());
        if held.is_none() {
            tauri::async_runtime::spawn(forget_when_idle());
        }
        let (used, cache) = held.get_or_insert_with(|| (Instant::now(), Cache::default()));
        *used = Instant::now();
        cache.put(
            self.service,
            self.source,
            self.target,
            &original.text,
            &made.text,
        );
    }
}

/// Drops the memory once nobody has used it for a while.
async fn forget_when_idle() {
    let mut wait = REMEMBER;
    loop {
        tokio::time::sleep(wait).await;
        let mut held = CACHE.lock().unwrap_or_else(|p| p.into_inner());
        let Some(idle) = held.as_ref().map(|(used, _)| used.elapsed()) else {
            return;
        };
        if idle >= REMEMBER {
            *held = None;
            return;
        }
        wait = REMEMBER - idle;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(provider: &str) -> TranslateServiceInput {
        TranslateServiceInput {
            provider: provider.into(),
            deepl_key: None,
            keep_deepl_key: true,
            libre_url: String::new(),
            libre_key: None,
            keep_libre_key: true,
            ollama_url: String::new(),
            ollama_model: String::new(),
        }
    }

    #[test]
    fn a_key_is_kept_forgotten_or_refused_as_asked() {
        let stored = Config {
            deepl_key: Some("dpapi:b2xk".into()),
            ..Config::default()
        };
        assert_eq!(
            merged(&stored, &input("deepl")).unwrap().deepl_key,
            stored.deepl_key
        );
        let gone = TranslateServiceInput {
            keep_deepl_key: false,
            ..input("deepl")
        };
        assert_eq!(merged(&stored, &gone).unwrap().deepl_key, None);
        let odd = TranslateServiceInput {
            deepl_key: Some("a\nb".into()),
            ..input("deepl")
        };
        assert_eq!(merged(&stored, &odd), Err(TranslateServiceRefusal::Key));
    }

    #[cfg(windows)]
    #[test]
    fn no_plain_key_reaches_the_store_or_the_frame() {
        let typed = TranslateServiceInput {
            deepl_key: Some("plain-key-123:fx".into()),
            libre_key: Some("plain-key-456".into()),
            libre_url: "https://translate.example".into(),
            ..input("libre")
        };
        let config = merged(&Config::default(), &typed).unwrap();
        let stored = config.to_setting().unwrap();
        let shown = serde_json::to_string(&TranslateServiceView::from(&config)).unwrap();
        let debug = format!("{typed:?} {config:?}");
        for text in [&stored, &shown, &debug] {
            assert!(!text.contains("plain-key"), "{text}");
        }
        assert!(!shown.contains("dpapi:"));
        assert!(shown.contains(r#""deepl_key_saved":true"#));
        assert_eq!(Config::from_setting(Some(&stored)), Some(config));
    }

    #[test]
    fn a_key_stays_with_the_server_it_was_given_for() {
        let stored = Config {
            libre_url: "https://mine.example/lt".into(),
            libre_key: Some("dpapi:b2xk".into()),
            ..Config::default()
        };
        let kept = |url: &str| {
            let input = TranslateServiceInput {
                libre_url: url.into(),
                ..input("libre")
            };
            merged(&stored, &input).unwrap().libre_key.is_some()
        };
        assert!(kept("https://mine.example/lt"));
        assert!(kept("https://mine.example/other"));
        for url in [
            "https://other.example/lt",
            "https://mine.example:8443/lt",
            "http://127.0.0.1:5000",
            "",
        ] {
            assert!(!kept(url), "{url}");
        }
    }

    #[test]
    fn a_service_that_cannot_be_read_is_not_taken_for_the_default() {
        let value = |text: &str| Some(AppSettingReadback::Value(text.into()));
        assert_eq!(
            read(Some(AppSettingReadback::Missing)),
            Ok(Config::default())
        );
        assert_eq!(
            read(value(r#"{"service":"ollama"}"#)).unwrap().service,
            Service::Ollama
        );
        assert_eq!(read(value("{")), Err(Unknown::Broken));
        for silent in [None, Some(AppSettingReadback::Unavailable)] {
            assert_eq!(read(silent), Err(Unknown::Unavailable));
        }
        // A broken one can be chosen anew; a silent store changes nothing.
        assert!(editable(Err(Unknown::Broken)).is_some());
        assert!(editable(Err(Unknown::Unavailable)).is_none());
    }

    #[test]
    fn an_unusable_address_model_or_service_changes_nothing() {
        let with = |change: fn(&mut TranslateServiceInput)| {
            let mut input = input("ollama");
            change(&mut input);
            merged(&Config::default(), &input)
        };
        assert!(with(|_| {}).is_ok());
        assert_eq!(
            with(|input| input.libre_url = "http://translate.example".into()),
            Err(TranslateServiceRefusal::Address)
        );
        assert_eq!(
            with(|input| input.ollama_url = "nowhere".into()),
            Err(TranslateServiceRefusal::Address)
        );
        assert_eq!(
            with(|input| input.ollama_model = "m".repeat(MAX_MODEL + 1)),
            Err(TranslateServiceRefusal::Model)
        );
        assert_eq!(
            with(|input| input.provider = "elsewhere".into()),
            Err(TranslateServiceRefusal::Store)
        );
    }

    #[test]
    fn a_spaces_proxy_is_never_gone_around() {
        let proxy = |mode, url: Option<&str>| OutboundProxy {
            mode,
            url: url.map(Into::into),
            socks: false,
            username: None,
            password: None,
            bypass: vec![],
        };
        assert!(matches!(
            route(&proxy(ProxyMode::Direct, None)),
            Ok(Route::Direct)
        ));
        assert!(matches!(
            route(&proxy(ProxyMode::System, None)),
            Ok(Route::System)
        ));
        assert!(matches!(
            route(&proxy(ProxyMode::Manual, Some("http://127.0.0.1:8080"))),
            Ok(Route::Proxy { .. })
        ));
        for mode in [ProxyMode::Manual, ProxyMode::PacUrl] {
            assert_eq!(
                route(&proxy(mode, None)).err(),
                Some(TranslateError::Offline)
            );
        }
    }
}
