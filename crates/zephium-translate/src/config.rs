use serde::{Deserialize, Serialize};
use zephium_credentials::dpapi::Zeroizing;

use crate::provider::{address, DeepL, Google, LibreTranslate, Ollama, Provider};
use crate::{keys, TranslateError};

/// Who translates.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Service {
    #[default]
    Google,
    DeepL,
    Libre,
    Ollama,
}

impl Service {
    pub const ALL: [Self; 4] = [Self::Google, Self::DeepL, Self::Libre, Self::Ollama];

    pub fn id(self) -> &'static str {
        match self {
            Self::Google => "google",
            Self::DeepL => "deepl",
            Self::Libre => "libre",
            Self::Ollama => "ollama",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|service| service.id() == id)
    }
}

/// The chosen service and what each one needs. Keys are held sealed.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub service: Service,
    pub deepl_key: Option<String>,
    pub libre_url: String,
    pub libre_key: Option<String>,
    pub ollama_url: String,
    pub ollama_model: String,
}

impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Config")
            .field("service", &self.service)
            .field("has_deepl_key", &self.deepl_key.is_some())
            .field("has_libre_key", &self.libre_key.is_some())
            .finish_non_exhaustive()
    }
}

/// Where Ollama listens unless told otherwise.
const OLLAMA_URL: &str = "http://127.0.0.1:11434";

impl Config {
    /// A stored configuration, the default when none is. `None` for one that
    /// cannot be read: it may have named a service on this device, and text
    /// must not go to the default instead.
    pub fn from_setting(value: Option<&str>) -> Option<Self> {
        match value {
            // An empty list would pass for a configuration with no fields.
            Some(value) => serde_json::from_str::<serde_json::Value>(value)
                .ok()
                .filter(serde_json::Value::is_object)
                .and_then(|value| serde_json::from_value(value).ok()),
            None => Some(Self::default()),
        }
    }

    pub fn to_setting(&self) -> Option<String> {
        serde_json::to_string(self).ok()
    }

    /// The chosen service, ready to use. Opens its key.
    pub fn provider(&self) -> Result<Box<dyn Provider>, TranslateError> {
        Ok(match self.service {
            Service::Google => Box::new(Google),
            Service::DeepL => {
                let key = opened(Service::DeepL, self.deepl_key.as_deref())
                    .ok_or(TranslateError::BadKey)?;
                Box::new(DeepL::new(key))
            }
            Service::Libre => {
                let base = address(&self.libre_url)?;
                let key = match self.libre_key.as_deref() {
                    Some(sealed) => {
                        Some(opened(Service::Libre, Some(sealed)).ok_or(TranslateError::BadKey)?)
                    }
                    None => None,
                };
                Box::new(LibreTranslate::new(base, key))
            }
            Service::Ollama => {
                let base = match self.ollama_url.trim() {
                    "" => OLLAMA_URL,
                    typed => typed,
                };
                if self.ollama_model.trim().is_empty() {
                    return Err(TranslateError::Unsupported);
                }
                Box::new(Ollama::new(address(base)?, self.ollama_model.trim()))
            }
        })
    }
}

fn opened(service: Service, sealed: Option<&str>) -> Option<Zeroizing<String>> {
    let key = keys::open(service, sealed?)?;
    std::str::from_utf8(&key)
        .ok()
        .map(|key| Zeroizing::new(key.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_configuration_survives_the_store_and_garbage_does_not() {
        let config = Config {
            service: Service::Libre,
            libre_url: "https://translate.example".into(),
            libre_key: Some("dpapi:AAAA".into()),
            ..Config::default()
        };
        let stored = config.to_setting().unwrap();
        assert_eq!(Config::from_setting(Some(&stored)), Some(config));
        assert_eq!(Config::from_setting(None), Some(Config::default()));
        for value in ["", "[]", "{\"service\":\"elsewhere\"}"] {
            assert_eq!(Config::from_setting(Some(value)), None);
        }
        for service in Service::ALL {
            assert_eq!(Service::from_id(service.id()), Some(service));
            let json = serde_json::to_string(&service).unwrap();
            assert_eq!(json, format!("\"{}\"", service.id()));
        }
    }

    #[test]
    fn a_service_without_what_it_needs_is_refused() {
        let with = |service| Config {
            service,
            ..Config::default()
        };
        assert!(with(Service::Google).provider().is_ok());
        assert_eq!(
            with(Service::DeepL).provider().err(),
            Some(TranslateError::BadKey)
        );
        assert_eq!(
            with(Service::Libre).provider().err(),
            Some(TranslateError::BadAddress)
        );
        assert_eq!(
            with(Service::Ollama).provider().err(),
            Some(TranslateError::Unsupported)
        );
        let unreadable = Config {
            libre_url: "https://translate.example".into(),
            libre_key: Some("dpapi:broken".into()),
            ..with(Service::Libre)
        };
        assert_eq!(unreadable.provider().err(), Some(TranslateError::BadKey));
    }

    #[test]
    fn debug_shows_neither_keys_nor_addresses() {
        let config = Config {
            deepl_key: Some("dpapi:SEALED".into()),
            libre_url: "https://hidden.example".into(),
            ..Config::default()
        };
        let shown = format!("{config:?}");
        assert!(!shown.contains("SEALED") && !shown.contains("hidden"));
    }
}
