use serde::Deserialize;
use serde_json::json;
use url::Url;
use zephium_credentials::dpapi::Zeroizing;

use super::{may_carry_key, refusal, under, Body, Provider, Query, Request};
use crate::{Lang, Limits, TranslateError};

/// A LibreTranslate server, the person's own or one they trust.
pub struct LibreTranslate {
    base: Url,
    key: Option<Zeroizing<String>>,
}

impl LibreTranslate {
    pub fn new(base: Url, key: Option<Zeroizing<String>>) -> Self {
        Self { base, key }
    }
}

#[derive(Deserialize)]
struct Reply {
    #[serde(rename = "translatedText")]
    translated: Vec<String>,
}

/// LibreTranslate's name for a language, where it is not the tag. `zh` and
/// `zt` are its model names, which old and new servers both take.
fn code(lang: &Lang) -> &'static str {
    match lang.tag {
        "es-419" => "es",
        "fil" => "tl",
        "pt-PT" => "pt",
        "zh-CN" => "zh",
        "zh-TW" => "zt",
        tag => tag,
    }
}

impl Provider for LibreTranslate {
    fn limits(&self) -> Limits {
        Limits {
            items: 25,
            chars: 5000,
            bytes: 64 * 1024,
        }
    }

    fn request(&self, query: &Query<'_>) -> Result<Request, TranslateError> {
        let mut body = json!({
            "q": query.texts,
            "source": query.source.map_or("auto", code),
            "target": code(query.target),
            "format": "text",
        });
        if let Some(key) = self.key.as_ref().filter(|_| may_carry_key(&self.base)) {
            body["api_key"] = key.as_str().into();
        }
        Ok(Request {
            url: under(&self.base, "translate"),
            headers: Vec::new(),
            body: Body::json(&body)?,
        })
    }

    fn reply(
        &self,
        status: u16,
        body: &[u8],
        expected: usize,
    ) -> Result<Vec<String>, TranslateError> {
        if let Some(error) = refusal(status) {
            return Err(error);
        }
        let reply: Reply = serde_json::from_slice(body).map_err(|_| TranslateError::BadReply)?;
        if reply.translated.len() != expected {
            return Err(TranslateError::BadReply);
        }
        Ok(reply.translated)
    }

    fn halves(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{json, query, texts};
    use super::*;
    use crate::address;

    fn libre(base: &str, key: Option<&str>) -> LibreTranslate {
        LibreTranslate::new(
            address(base).unwrap(),
            key.map(|key| Zeroizing::new(key.to_owned())),
        )
    }

    #[test]
    fn a_request_is_an_array_with_its_key_only_where_it_is_safe() {
        let texts = texts(&["Hi", "Bye"]);
        let request = libre("https://t.example/lt", Some("k"))
            .request(&query(None, "zh-TW", &texts))
            .unwrap();
        assert_eq!(request.url.as_str(), "https://t.example/lt/translate");
        assert_eq!(
            json(&request),
            json!({ "q": ["Hi", "Bye"], "source": "auto", "target": "zt", "format": "text", "api_key": "k" })
        );
        for (base, sent) in [
            ("http://127.0.0.1:5000", true),
            ("http://192.168.1.4:5000", false),
        ] {
            let request = libre(base, Some("k"))
                .request(&query(Some("en"), "de", &texts))
                .unwrap();
            assert_eq!(json(&request).get("api_key").is_some(), sent, "{base}");
        }
    }

    #[test]
    fn an_answer_is_an_array_of_the_same_length() {
        let libre = libre("https://t.example", None);
        let body = br#"{"translatedText":["Hallo","Tschuess"]}"#;
        assert_eq!(libre.reply(200, body, 2).unwrap(), ["Hallo", "Tschuess"]);
        for (body, expected) in [
            (&body[..], 3),
            (br#"{"translatedText":"Hallo"}"#, 1),
            (b"{", 1),
        ] {
            assert_eq!(
                libre.reply(200, body, expected),
                Err(TranslateError::BadReply)
            );
        }
        assert_eq!(libre.reply(403, b"", 1), Err(TranslateError::BadKey));
        assert_eq!(libre.reply(400, b"", 1), Err(TranslateError::Failed(400)));
    }
}
