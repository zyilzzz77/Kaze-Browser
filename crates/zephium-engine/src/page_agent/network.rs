//! What a page asked of the network while an agent had it recorded: kept only
//! in memory, bounded, for one site, and told without what opens accounts.

use std::collections::VecDeque;

use serde_json::{json, Value};

use super::veil;

const MAX_ENTRIES: usize = 300;
/// The events a record is made of. None of them has the cookies in it that
/// the browser adds or takes by itself.
pub(crate) const NETWORK_EVENTS: [&str; 5] = [
    "Network.requestWillBeSent",
    "Network.responseReceived",
    "Network.loadingFinished",
    "Network.loadingFailed",
    "Page.frameNavigated",
];

struct Entry {
    id: u32,
    request: String,
    method: String,
    url: String,
    kind: String,
    asked: Value,
    sent: Option<(String, bool)>,
    began: f64,
    status: Option<u64>,
    mime: String,
    answered: Value,
    cached: bool,
    size: Option<u64>,
    took: Option<f64>,
    failure: Option<String>,
    /// Sent on elsewhere: its answer has no body.
    moved: bool,
}

impl Entry {
    fn failed(&self) -> bool {
        self.failure.is_some() || self.status.is_some_and(|status| status >= 400)
    }

    fn told(&self) -> Value {
        let mut told = json!({
            "id": self.id, "method": self.method, "url": self.url, "type": self.kind,
            "cached": self.cached,
        });
        let facts = [
            ("status", self.status.map(Value::from)),
            (
                "mime",
                (!self.mime.is_empty()).then(|| self.mime.as_str().into()),
            ),
            ("size", self.size.map(Value::from)),
            (
                "ms",
                self.took
                    .map(|took| ((took * 1_000.0).round().max(0.0) as u64).into()),
            ),
            ("failure", self.failure.as_deref().map(Value::from)),
        ];
        for (name, fact) in facts {
            if let Some(fact) = fact {
                told[name] = fact;
            }
        }
        told
    }
}

/// Where the body of an entry's answer is to be had, or why it is not.
pub(crate) enum BodyAt {
    Request(String, String),
    None(&'static str),
}

pub(crate) struct NetworkLog {
    /// The host the page had when the record began; it holds nothing of what
    /// the tab does elsewhere.
    site: String,
    /// The page's own frame.
    frame: String,
    entries: VecDeque<Entry>,
    next: u32,
    dropped: usize,
}

fn host(url: &str) -> Option<String> {
    let url = url::Url::parse(url).ok()?;
    matches!(url.scheme(), "http" | "https")
        .then(|| url.host_str().map(ToOwned::to_owned))
        .flatten()
}

fn text(value: Option<&Value>, most: usize) -> String {
    let text = value.and_then(Value::as_str).unwrap_or_default();
    super::shortened(text, most)
}

impl NetworkLog {
    pub(crate) fn new(page: &str, frame: String) -> Option<Self> {
        Some(Self {
            site: host(page)?,
            frame,
            entries: VecDeque::new(),
            next: 1,
            dropped: 0,
        })
    }

    pub(crate) fn site(&self) -> &str {
        &self.site
    }

    /// Notes one event; false once the page is on its way to another site,
    /// of which nothing is noted.
    #[must_use]
    pub(crate) fn note(&mut self, event: &str, body: &Value) -> bool {
        match event {
            "Network.requestWillBeSent" => return self.asked(body),
            "Page.frameNavigated" => {
                let frame = body.get("frame");
                let main = frame.is_some_and(|frame| frame.get("parentId").is_none());
                let url = frame
                    .and_then(|frame| frame.get("url"))
                    .and_then(Value::as_str);
                return !main || self.own(url.unwrap_or_default());
            }
            "Network.responseReceived" => {
                if let Some(entry) = self.entry(body) {
                    entry.answered(body.get("response"));
                }
            }
            "Network.loadingFinished" => {
                let size = body.get("encodedDataLength").and_then(Value::as_f64);
                if let Some(entry) = self.entry(body) {
                    entry.size = size.map(|size| size.max(0.0) as u64);
                    entry.ended(body);
                }
            }
            "Network.loadingFailed" => {
                let blocked = body.get("blockedReason").and_then(Value::as_str);
                if let Some(entry) = self.entry(body) {
                    let said = text(body.get("errorText"), 100);
                    entry.failure = Some(match blocked {
                        Some(reason) => format!("blocked: {}", super::shortened(reason, 60)),
                        None if said.is_empty() => "failed".into(),
                        None => said,
                    });
                    entry.ended(body);
                }
            }
            _ => {}
        }
        true
    }

    fn own(&self, url: &str) -> bool {
        host(url).is_some_and(|host| host == self.site)
    }

    /// The newest entry of the event's request: one that was sent on is
    /// followed by another of the same name.
    fn entry(&mut self, body: &Value) -> Option<&mut Entry> {
        let request = body.get("requestId")?.as_str()?;
        let mut entries = self.entries.iter_mut().rev();
        entries.find(|entry| entry.request == request)
    }

    fn asked(&mut self, body: &Value) -> bool {
        let (Some(request), Some(id)) = (
            body.get("request"),
            body.get("requestId").and_then(Value::as_str),
        ) else {
            return true;
        };
        let url = request
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let kind = text(body.get("type"), 20);
        let main = body.get("frameId").and_then(Value::as_str) == Some(self.frame.as_str());
        if kind == "Document" && main && !self.own(url) {
            return false;
        }
        if let Some(redirect) = body.get("redirectResponse") {
            if let Some(entry) = self.entry(body) {
                entry.answered(Some(redirect));
                entry.moved = true;
                entry.ended(body);
            }
        }
        if self.entries.len() >= MAX_ENTRIES {
            self.entries.pop_front();
            self.dropped += 1;
        }
        let headers = request.get("headers");
        let sent = request.get("postData").and_then(Value::as_str).map(|sent| {
            let mime = header(headers, "content-type");
            if mime.is_empty() || veil::is_text(&mime) {
                veil::body(sent, &mime)
            } else {
                (
                    format!("[{}, not shown]", super::shortened(&mime, 60)),
                    false,
                )
            }
        });
        let entry = Entry {
            id: self.next,
            request: super::shortened(id, 200),
            method: text(request.get("method"), 20),
            url: veil::address(url),
            kind,
            asked: veil::headers(headers),
            sent,
            began: body.get("timestamp").and_then(Value::as_f64).unwrap_or(0.0),
            status: None,
            mime: String::new(),
            answered: Value::Null,
            cached: false,
            size: None,
            took: None,
            failure: None,
            moved: false,
        };
        self.next = self.next.saturating_add(1);
        self.entries.push_back(entry);
        true
    }

    pub(crate) fn list(&self, limit: usize, only_failed: bool) -> Value {
        let wanted: Vec<&Entry> = self
            .entries
            .iter()
            .filter(|entry| !only_failed || entry.failed())
            .collect();
        let over = wanted.len().saturating_sub(limit.clamp(1, MAX_ENTRIES));
        let entries: Vec<Value> = wanted[over..].iter().map(|entry| entry.told()).collect();
        json!({ "site": self.site, "entries": entries, "dropped": self.dropped + over })
    }

    pub(crate) fn detail(&self, id: u32) -> Option<(Value, BodyAt)> {
        let entry = self.entries.iter().find(|entry| entry.id == id)?;
        let mut told = entry.told();
        told["site"] = self.site.as_str().into();
        told["request_headers"] = entry.asked.clone();
        told["response_headers"] = entry.answered.clone();
        if let Some((sent, cut)) = &entry.sent {
            told["request_body"] = sent.as_str().into();
            told["request_body_truncated"] = (*cut).into();
        }
        let body = if entry.moved {
            BodyAt::None("It was sent on to another address.")
        } else if entry.took.is_none() {
            BodyAt::None("The answer is not complete yet.")
        } else if entry.failure.is_some() {
            BodyAt::None("It failed.")
        } else if !veil::is_text(&entry.mime) {
            BodyAt::None("The answer is no text.")
        } else {
            BodyAt::Request(entry.request.clone(), entry.mime.clone())
        };
        Some((told, body))
    }
}

fn header(headers: Option<&Value>, wanted: &str) -> String {
    headers
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .find(|(name, _)| name.eq_ignore_ascii_case(wanted))
        .and_then(|(_, value)| value.as_str())
        .unwrap_or_default()
        .to_owned()
}

impl Entry {
    fn answered(&mut self, response: Option<&Value>) {
        let Some(response) = response else {
            return;
        };
        self.status = response.get("status").and_then(Value::as_u64);
        self.mime = text(response.get("mimeType"), 100);
        self.answered = veil::headers(response.get("headers"));
        self.cached = ["fromDiskCache", "fromServiceWorker", "fromPrefetchCache"]
            .iter()
            .any(|key| response.get(*key) == Some(&Value::Bool(true)));
    }

    fn ended(&mut self, body: &Value) {
        let at = body.get("timestamp").and_then(Value::as_f64);
        self.took = Some(at.map_or(0.0, |at| at - self.began));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sent(id: &str, url: &str, kind: &str) -> Value {
        json!({
            "requestId": id, "frameId": "MAIN", "type": kind, "timestamp": 10.0,
            "request": { "url": url, "method": "GET", "headers": { "Cookie": "sid=hush" } },
        })
    }

    fn log() -> NetworkLog {
        NetworkLog::new("http://localhost:3000/", "MAIN".into()).unwrap()
    }

    #[test]
    fn a_request_is_told_from_its_beginning_to_its_end() {
        let mut log = log();
        let mut post = sent("1", "http://localhost:3000/api?token=hush", "Fetch");
        post["request"]["method"] = "POST".into();
        post["request"]["headers"]["Content-Type"] = "application/json".into();
        post["request"]["postData"] = r#"{"name":"Budi","password":"hush"}"#.into();
        assert!(log.note("Network.requestWillBeSent", &post));
        assert!(matches!(log.detail(1), Some((_, BodyAt::None(_)))));
        let answer = json!({ "requestId": "1", "response": {
            "status": 500, "mimeType": "application/json", "headers": { "Set-Cookie": "hush", "Server": "x" },
        }});
        assert!(log.note("Network.responseReceived", &answer));
        let end = json!({ "requestId": "1", "timestamp": 10.25, "encodedDataLength": 90.0 });
        assert!(log.note("Network.loadingFinished", &end));
        let (told, body) = log.detail(1).unwrap();
        assert!(matches!(body, BodyAt::Request(id, _) if id == "1"));
        assert_eq!(
            (&told["status"], &told["ms"], &told["size"]),
            (&json!(500), &json!(250), &json!(90))
        );
        assert!(!told.to_string().contains("hush"), "{told}");
        assert!(told["request_body"].as_str().unwrap().contains("Budi"));
        assert_eq!(told["response_headers"]["Server"], "x");
        assert_eq!(
            told["site"], "localhost",
            "whose it is, for the check of it"
        );
        assert!(log.detail(2).is_none());

        assert!(log.note(
            "Network.requestWillBeSent",
            &sent("2", "http://localhost:3000/gone", "Fetch")
        ));
        let failed = json!({ "requestId": "2", "timestamp": 11.0, "errorText": "net::ERR_FAILED", "blockedReason": "inspector" });
        assert!(log.note("Network.loadingFailed", &failed));
        assert!(log.note(
            "Network.requestWillBeSent",
            &sent("3", "http://localhost:3000/fine", "Fetch")
        ));
        let bad = log.list(50, true);
        assert_eq!(bad["entries"].as_array().unwrap().len(), 2);
        assert_eq!(bad["entries"][1]["failure"], "blocked: inspector");
        assert_eq!(log.list(1, false)["entries"][0]["id"], 3);
        assert_eq!(log.list(1, false)["dropped"], 2);
    }

    #[test]
    fn a_request_that_is_sent_on_is_two() {
        let mut log = log();
        assert!(log.note(
            "Network.requestWillBeSent",
            &sent("1", "http://localhost:3000/a", "Fetch")
        ));
        let mut on = sent("1", "http://localhost:3000/b", "Fetch");
        on["redirectResponse"] =
            json!({ "status": 302, "headers": { "Location": "/b?code=hush" } });
        assert!(log.note("Network.requestWillBeSent", &on));
        let all = log.list(9, false);
        assert_eq!(
            (&all["entries"][0]["status"], &all["entries"][1]["id"]),
            (&json!(302), &json!(2))
        );
        assert!(!log.detail(1).unwrap().0.to_string().contains("hush"));
    }

    #[test]
    fn nothing_is_noted_of_another_site() {
        let away = "https://bank.test/account/9";
        let mut log = log();
        // A part of the page may come from anywhere.
        assert!(log.note(
            "Network.requestWillBeSent",
            &sent("1", "https://cdn.test/a.js", "Script")
        ));
        let mut inner = sent("2", away, "Document");
        inner["frameId"] = "INNER".into();
        assert!(log.note("Network.requestWillBeSent", &inner));
        assert!(!log.note("Network.requestWillBeSent", &sent("3", away, "Document")));
        assert_eq!(log.list(9, false)["entries"].as_array().unwrap().len(), 2);
        let moved = |frame: Value| json!({ "frame": frame });
        assert!(!log.note(
            "Page.frameNavigated",
            &moved(json!({ "id": "MAIN", "url": away }))
        ));
        assert!(!log.note(
            "Page.frameNavigated",
            &moved(json!({ "id": "MAIN", "url": "about:blank" }))
        ));
        assert!(log.note(
            "Page.frameNavigated",
            &moved(json!({ "id": "MAIN", "url": "http://localhost:8080/" }))
        ));
        assert!(log.note(
            "Page.frameNavigated",
            &moved(json!({ "id": "X", "parentId": "MAIN", "url": away }))
        ));
        assert!(NetworkLog::new("about:blank", String::new()).is_none());
    }

    #[test]
    fn a_busy_page_keeps_its_newest_requests() {
        let mut log = log();
        for at in 0..MAX_ENTRIES + 5 {
            assert!(log.note(
                "Network.requestWillBeSent",
                &sent(&at.to_string(), "http://localhost:3000/", "Fetch")
            ));
        }
        let all = log.list(usize::MAX, false);
        assert_eq!(all["entries"].as_array().unwrap().len(), MAX_ENTRIES);
        assert_eq!(all["dropped"], 5);
        for odd in [
            json!(null),
            json!({}),
            json!({ "requestId": 1, "request": [] }),
        ] {
            for event in NETWORK_EVENTS {
                let _ = log.note(event, &odd);
            }
        }
    }
}
