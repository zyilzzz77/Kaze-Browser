//! A Google of our own, for tests only: signs in, keeps files in memory and
//! counts what it is asked. It gives up at the first thing it does not know.

#![allow(clippy::missing_panics_doc, clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use url::Url;

use crate::{Endpoints, Http, Route};

#[derive(Clone, Debug, Default)]
pub struct File {
    pub name: String,
    pub parent: Option<String>,
    pub folder: bool,
    pub content: Vec<u8>,
}

#[derive(Default)]
pub struct State {
    pub files: BTreeMap<String, File>,
    pub asked: Vec<String>,
    pub forms: Vec<BTreeMap<String, String>>,
    /// Answers the next requests with these, in order.
    pub refuse: Vec<(u16, Value)>,
    pub scope: Option<String>,
    pending: BTreeMap<String, (Option<String>, Value)>,
    next: u32,
}

#[derive(Clone)]
pub struct Google {
    pub state: Arc<Mutex<State>>,
    pub http: Arc<Http>,
    pub endpoints: Endpoints,
    base: String,
}

impl Google {
    pub async fn start() -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let at = |path: &str| Url::parse(&format!("{base}{path}")).unwrap();
        let endpoints = Endpoints {
            authorize: at("/auth"),
            token: at("/token"),
            revoke: at("/revoke"),
            userinfo: at("/userinfo"),
            files: at("/files"),
            upload: at("/upload/files"),
        };
        let google = Self {
            state: Arc::default(),
            http: Arc::new(Http::new(endpoints.clone(), &Route::Direct).unwrap()),
            endpoints,
            base,
        };
        let serving = google.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let google = serving.clone();
                tokio::spawn(async move { google.serve(stream).await });
            }
        });
        google
    }

    pub fn asked(&self) -> Vec<String> {
        std::mem::take(&mut self.state.lock().unwrap().asked)
    }

    /// The content of a file by its path from the top.
    pub fn at(&self, path: &str) -> Option<Vec<u8>> {
        let state = self.state.lock().unwrap();
        let mut parent: Option<String> = None;
        let mut content = None;
        for part in path.split('/') {
            let (id, file) = state
                .files
                .iter()
                .find(|(_, file)| file.name == part && file.parent == parent)?;
            parent = Some(id.clone());
            content = Some(file.content.clone());
        }
        content
    }

    async fn serve(&self, mut stream: TcpStream) {
        let mut raw = Vec::new();
        loop {
            let Some(end) = raw.windows(4).position(|end| end == b"\r\n\r\n") else {
                let mut part = [0; 65536];
                match stream.read(&mut part).await {
                    Ok(0) | Err(_) => return,
                    Ok(read) => raw.extend_from_slice(&part[..read]),
                }
                continue;
            };
            let head = String::from_utf8(raw[..end].to_vec()).unwrap();
            let header = |name: &str| {
                head.lines()
                    .filter_map(|line| line.split_once(':'))
                    .find(|(key, _)| key.eq_ignore_ascii_case(name))
                    .map(|(_, value)| value.trim().to_owned())
            };
            let length: usize = header("content-length").map_or(0, |text| text.parse().unwrap());
            while raw.len() < end + 4 + length {
                let mut part = [0; 65536];
                let read = stream.read(&mut part).await.unwrap();
                raw.extend_from_slice(&part[..read]);
            }
            let body = raw[end + 4..end + 4 + length].to_vec();
            raw.drain(..end + 4 + length);
            let mut first = head.lines().next().unwrap().split(' ');
            let (method, target) = (first.next().unwrap(), first.next().unwrap());
            let address = Url::parse(&format!("{}{target}", self.base)).unwrap();
            let kind = header("content-type").unwrap_or_default();
            let (status, extra, answer) = self.answer(method, &address, &kind, &body);
            let text = format!(
                "HTTP/1.1 {status} X\r\nContent-Length: {}\r\n{extra}\r\n",
                answer.len()
            );
            stream.write_all(text.as_bytes()).await.unwrap();
            stream.write_all(&answer).await.unwrap();
        }
    }

    fn answer(
        &self,
        method: &str,
        address: &Url,
        kind: &str,
        body: &[u8],
    ) -> (u16, String, Vec<u8>) {
        let mut state = self.state.lock().unwrap();
        state.asked.push(format!("{method} {}", address.path()));
        let say = |value: Value| (200, String::new(), value.to_string().into_bytes());
        if !state.refuse.is_empty() {
            let (status, value) = state.refuse.remove(0);
            return (status, String::new(), value.to_string().into_bytes());
        }
        let query: BTreeMap<String, String> = address.query_pairs().into_owned().collect();
        if ["/token", "/revoke"].contains(&address.path()) {
            state
                .forms
                .push(url::form_urlencoded::parse(body).into_owned().collect());
        }
        match (method, address.path()) {
            ("POST", "/token") => {
                let scope = state.scope.clone().unwrap_or_else(|| crate::SCOPES.into());
                say(
                    json!({ "access_token": "access", "refresh_token": "refresh", "expires_in": 3600, "scope": scope }),
                )
            }
            ("POST", "/revoke") => say(json!({})),
            ("GET", "/userinfo") => {
                say(json!({ "sub": "7", "name": "Lily\u{7}", "email": "lily@example.com" }))
            }
            ("GET", "/files") => say(state.search(&query["q"])),
            ("POST", "/files") => {
                let about: Value = serde_json::from_slice(body).unwrap();
                let id = state.add(&about, Vec::new());
                say(json!({ "id": id }))
            }
            ("GET", path) => match state.files.get(path.rsplit('/').next().unwrap()) {
                Some(file) => (200, String::new(), file.content.clone()),
                None => (404, String::new(), b"{}".to_vec()),
            },
            ("PUT", path) => {
                let (id, about) = state.pending.remove(path).unwrap();
                let id = state.write(id, &about, body.to_vec());
                say(json!({ "id": id }))
            }
            ("POST" | "PATCH", path) => {
                let id = (method == "PATCH").then(|| path.rsplit('/').next().unwrap().to_owned());
                if id.as_ref().is_some_and(|id| !state.files.contains_key(id)) {
                    return (404, String::new(), b"{}".to_vec());
                }
                if query["uploadType"] == "resumable" {
                    let session = format!("/session/{}", state.next);
                    let about = serde_json::from_slice(body).unwrap();
                    state.pending.insert(session.clone(), (id, about));
                    state.next += 1;
                    return (
                        200,
                        format!("Location: {}{session}\r\n", self.base),
                        Vec::new(),
                    );
                }
                let (about, content) = parts(kind, body);
                let id = state.write(id, &about, content);
                say(json!({ "id": id }))
            }
            _ => (405, String::new(), Vec::new()),
        }
    }
}

/// The two halves of a multipart upload.
fn parts(kind: &str, body: &[u8]) -> (Value, Vec<u8>) {
    let boundary = format!("--{}", kind.split("boundary=").nth(1).unwrap());
    let find = |from: usize, what: &[u8]| {
        from + body[from..]
            .windows(what.len())
            .position(|part| part == what)
            .unwrap()
    };
    let first = find(0, b"\r\n\r\n") + 4;
    let between = find(first, boundary.as_bytes());
    let second = find(between, b"\r\n\r\n") + 4;
    let end = find(second, format!("\r\n{boundary}--").as_bytes());
    (
        serde_json::from_slice(&body[first..between - 2]).unwrap(),
        body[second..end].to_vec(),
    )
}

impl State {
    fn add(&mut self, about: &Value, content: Vec<u8>) -> String {
        self.next += 1;
        let id = format!("id-{}", self.next);
        self.files.insert(
            id.clone(),
            File {
                name: about["name"].as_str().unwrap().into(),
                parent: about["parents"][0].as_str().map(Into::into),
                folder: about["mimeType"] == crate::drive::FOLDER,
                content,
            },
        );
        id
    }

    fn write(&mut self, id: Option<String>, about: &Value, content: Vec<u8>) -> String {
        match id {
            Some(id) => {
                self.files.get_mut(&id).unwrap().content = content;
                id
            }
            None => self.add(about, content),
        }
    }

    fn search(&self, query: &str) -> Value {
        let quoted = |after: &str| {
            query
                .split_once(after)
                .map(|(_, rest)| rest.split('\'').next().unwrap().to_owned())
        };
        let parent = query
            .split_once("' in parents")
            .map(|(before, _)| before.rsplit('\'').next().unwrap().to_owned());
        let files: Vec<Value> = self
            .files
            .iter()
            .filter(|(_, file)| {
                quoted("name = '").is_none_or(|name| file.name.eq_ignore_ascii_case(&name))
                    && quoted("name contains '").is_none_or(|part| file.name.contains(&part))
                    && parent
                        .as_ref()
                        .is_none_or(|parent| file.parent.as_ref() == Some(parent))
                    && (!query.contains("mimeType") || file.folder)
            })
            .map(|(id, file)| json!({ "id": id, "name": file.name }))
            .collect();
        json!({ "files": files })
    }
}
