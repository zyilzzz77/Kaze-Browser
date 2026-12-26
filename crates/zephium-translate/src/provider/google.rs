use url::{form_urlencoded, Url};
use zephium_credentials::dpapi::Zeroizing;

use super::{refusal, Body, Provider, Query, Request};
use crate::{Lang, Limits, TranslateError};

/// Google's public endpoint, the one its own page widgets use. It has no
/// contract: it may slow down, change or leave.
pub struct Google;

/// Google's name for a language, where it is not the tag.
fn code(lang: &Lang) -> &'static str {
    match lang.tag {
        "es-419" => "es",
        "fil" => "tl",
        "nb" => "no",
        "pt-BR" => "pt",
        tag => tag,
    }
}

impl Provider for Google {
    fn limits(&self) -> Limits {
        Limits {
            items: 100,
            chars: 4500,
            bytes: 64 * 1024,
        }
    }

    fn request(&self, query: &Query<'_>) -> Result<Request, TranslateError> {
        let mut url = Url::parse("https://translate.googleapis.com/translate_a/t")
            .map_err(|_| TranslateError::BadAddress)?;
        url.query_pairs_mut()
            .append_pair("client", "gtx")
            .append_pair("sl", query.source.map_or("auto", code))
            .append_pair("tl", code(query.target))
            .append_pair("format", "text");
        let mut form = form_urlencoded::Serializer::new(String::new());
        for text in query.texts {
            form.append_pair("q", text);
        }
        Ok(Request {
            url,
            headers: Vec::new(),
            body: Body {
                kind: "application/x-www-form-urlencoded;charset=UTF-8",
                bytes: Zeroizing::new(form.finish().into_bytes()),
            },
        })
    }

    /// `["…"]` for a named source, `[["…", "en"]]` for a guessed one.
    fn reply(
        &self,
        status: u16,
        body: &[u8],
        expected: usize,
    ) -> Result<Vec<String>, TranslateError> {
        match refusal(status) {
            // It takes no key; this is how it turns a client away.
            Some(TranslateError::BadKey) => return Err(TranslateError::Failed(status)),
            Some(error) => return Err(error),
            None => {}
        }
        let items: Vec<serde_json::Value> =
            serde_json::from_slice(body).map_err(|_| TranslateError::BadReply)?;
        if items.len() != expected {
            return Err(TranslateError::BadReply);
        }
        items
            .iter()
            .map(|item| {
                item.as_str()
                    .or_else(|| item.get(0)?.as_str())
                    .map(str::to_owned)
                    .ok_or(TranslateError::BadReply)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{query, texts};
    use super::*;

    #[test]
    fn a_request_names_the_languages_and_repeats_q() {
        let texts = texts(&["a & b", "日本"]);
        let request = Google.request(&query(Some("en"), "pt-BR", &texts)).unwrap();
        assert_eq!(
            request.url.query(),
            Some("client=gtx&sl=en&tl=pt&format=text")
        );
        let sent: Vec<_> = form_urlencoded::parse(&request.body.bytes)
            .into_owned()
            .collect();
        assert_eq!(
            sent,
            [("q".into(), "a & b".into()), ("q".into(), "日本".into())]
        );
        let request = Google.request(&query(None, "zh-TW", &texts)).unwrap();
        assert!(request.url.query().unwrap().contains("sl=auto&tl=zh-TW"));
    }

    #[test]
    fn both_answer_shapes_are_read() {
        assert_eq!(
            Google.reply(200, br#"["Halo","<b>x</b>"]"#, 2).unwrap(),
            ["Halo", "<b>x</b>"]
        );
        assert_eq!(
            Google.reply(200, br#"[["Halo","en"]]"#, 1).unwrap(),
            ["Halo"]
        );
    }

    #[test]
    fn anything_else_is_a_reason() {
        for body in [
            &b"<html>"[..],
            b"",
            b"{}",
            b"[]",
            b"[\"a\",\"b\"]",
            b"[1]",
            b"[[]]",
            b"[null]",
        ] {
            assert_eq!(Google.reply(200, body, 1), Err(TranslateError::BadReply));
        }
        assert_eq!(
            Google.reply(429, b"<html>Sorry</html>", 1),
            Err(TranslateError::Busy { after: None })
        );
        assert_eq!(Google.reply(403, b"", 1), Err(TranslateError::Failed(403)));
        assert_eq!(Google.reply(302, b"", 1), Err(TranslateError::Failed(302)));
    }
}
