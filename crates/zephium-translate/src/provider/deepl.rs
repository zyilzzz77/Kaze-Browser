use serde::Deserialize;
use serde_json::json;
use url::Url;
use zephium_credentials::dpapi::Zeroizing;

use super::{refusal, Body, Provider, Query, Request};
use crate::{Limits, TranslateError};

pub struct DeepL {
    key: Zeroizing<String>,
}

impl DeepL {
    pub fn new(key: Zeroizing<String>) -> Self {
        Self { key }
    }
}

#[derive(Deserialize)]
struct Reply {
    translations: Vec<Translation>,
}

#[derive(Deserialize)]
struct Translation {
    text: String,
}

impl Provider for DeepL {
    fn limits(&self) -> Limits {
        Limits {
            items: 50,
            chars: 100 * 1024,
            bytes: 100 * 1024,
        }
    }

    fn request(&self, query: &Query<'_>) -> Result<Request, TranslateError> {
        // A free plan's key says so, and only its own host takes it.
        let host = if self.key.ends_with(":fx") {
            "https://api-free.deepl.com/v2/translate"
        } else {
            "https://api.deepl.com/v2/translate"
        };
        let target = query
            .target
            .deepl_target
            .ok_or(TranslateError::Unsupported)?;
        let mut body = json!({ "text": query.texts, "target_lang": target });
        if let Some(source) = query.source.and_then(|lang| lang.deepl_source) {
            body["source_lang"] = source.into();
        }
        Ok(Request {
            url: Url::parse(host).map_err(|_| TranslateError::BadAddress)?,
            headers: vec![(
                "authorization",
                Zeroizing::new(format!("DeepL-Auth-Key {}", self.key.as_str())),
            )],
            body: Body::json(&body)?,
        })
    }

    fn reply(
        &self,
        status: u16,
        body: &[u8],
        expected: usize,
    ) -> Result<Vec<String>, TranslateError> {
        match status {
            // The request's shape is fixed, so what is left is the language.
            400 => return Err(TranslateError::Unsupported),
            456 => return Err(TranslateError::Quota),
            529 => return Err(TranslateError::Busy { after: None }),
            _ => {}
        }
        if let Some(error) = refusal(status) {
            return Err(error);
        }
        let reply: Reply = serde_json::from_slice(body).map_err(|_| TranslateError::BadReply)?;
        if reply.translations.len() != expected {
            return Err(TranslateError::BadReply);
        }
        Ok(reply.translations.into_iter().map(|t| t.text).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{json, query, texts};
    use super::*;

    fn deepl(key: &str) -> DeepL {
        DeepL::new(Zeroizing::new(key.to_owned()))
    }

    #[test]
    fn the_key_picks_the_host_and_stays_in_its_header() {
        let texts = texts(&["Hi"]);
        for (key, host) in [("abc:fx", "api-free.deepl.com"), ("abc", "api.deepl.com")] {
            let request = deepl(key)
                .request(&query(Some("en-GB"), "en", &texts))
                .unwrap();
            assert_eq!(request.url.host_str(), Some(host));
            assert_eq!(request.url.query(), None);
            assert_eq!(
                request.headers[0].1.as_str(),
                format!("DeepL-Auth-Key {key}")
            );
            assert_eq!(
                json(&request),
                json!({ "text": ["Hi"], "source_lang": "EN", "target_lang": "EN-US" })
            );
        }
        let request = deepl("k").request(&query(None, "zh-TW", &texts)).unwrap();
        assert_eq!(
            json(&request),
            json!({ "text": ["Hi"], "target_lang": "ZH-HANT" })
        );
    }

    #[test]
    fn answers_and_refusals_are_told_apart() {
        let body = br#"{"translations":[{"detected_source_language":"EN","text":"Hallo"}]}"#;
        let deepl = deepl("k");
        assert_eq!(deepl.reply(200, body, 1).unwrap(), ["Hallo"]);
        assert_eq!(deepl.reply(200, body, 2), Err(TranslateError::BadReply));
        assert_eq!(deepl.reply(200, b"{}", 1), Err(TranslateError::BadReply));
        for (status, error) in [
            (400, TranslateError::Unsupported),
            (403, TranslateError::BadKey),
            (413, TranslateError::TooLong),
            (429, TranslateError::Busy { after: None }),
            (456, TranslateError::Quota),
            (500, TranslateError::Failed(500)),
            (529, TranslateError::Busy { after: None }),
        ] {
            assert_eq!(deepl.reply(status, b"", 1), Err(error));
        }
    }
}
