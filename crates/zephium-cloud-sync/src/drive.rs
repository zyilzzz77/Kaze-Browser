//! The few things asked of Drive. With the scope it has, it answers only for
//! what this app itself put there.

use reqwest::header::LOCATION;
use reqwest::{RequestBuilder, StatusCode};
use serde::Deserialize;
use serde_json::json;
use url::Url;
use zeroize::Zeroizing;

use crate::http::SMALL;
use crate::{CloudError, Http};

pub(crate) const FOLDER: &str = "application/vnd.google-apps.folder";
/// Drive takes larger files only in a request of their own.
const ONE_REQUEST: usize = 4 * 1024 * 1024;
const MAX_PAGES: usize = 20;

pub(crate) struct Drive<'a> {
    pub http: &'a Http,
    pub token: &'a str,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Found {
    pub id: String,
    pub name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page {
    #[serde(default)]
    files: Vec<Found>,
    next_page_token: Option<String>,
}

#[derive(Deserialize)]
struct Made {
    id: String,
}

/// Text inside the quotes of a search.
fn quoted(text: &str) -> String {
    text.replace('\\', "\\\\").replace('\'', "\\'")
}

fn refusal(status: StatusCode, body: &[u8]) -> CloudError {
    let says = |word: &str| body.windows(word.len()).any(|part| part == word.as_bytes());
    match status {
        StatusCode::UNAUTHORIZED => CloudError::SignedOut,
        StatusCode::NOT_FOUND => CloudError::Gone,
        StatusCode::TOO_MANY_REQUESTS => CloudError::Busy,
        status if status.is_server_error() => CloudError::Busy,
        StatusCode::FORBIDDEN if says("storageQuotaExceeded") => CloudError::Full,
        StatusCode::FORBIDDEN if says("ateLimitExceeded") => CloudError::Busy,
        StatusCode::FORBIDDEN if says("insufficientPermissions") => CloudError::MissingPermission,
        _ => CloudError::Refused,
    }
}

impl Drive<'_> {
    fn at(&self, id: &str) -> Result<Url, CloudError> {
        under(&self.http.endpoints.files, id)
    }

    async fn ask(
        &self,
        request: RequestBuilder,
        most: usize,
    ) -> Result<Zeroizing<Vec<u8>>, CloudError> {
        let (status, _, body) = self
            .http
            .send(request.bearer_auth(self.token), most)
            .await?;
        if status.is_success() {
            Ok(body)
        } else {
            Err(refusal(status, &body))
        }
    }

    async fn search(&self, query: &str) -> Result<Vec<Found>, CloudError> {
        let mut found = Vec::new();
        let mut next: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let mut address = self.http.endpoints.files.clone();
            address
                .query_pairs_mut()
                .append_pair("q", query)
                .append_pair("spaces", "drive")
                .append_pair("orderBy", "createdTime")
                .append_pair("pageSize", "100")
                .append_pair("fields", "nextPageToken,files(id,name)");
            if let Some(token) = &next {
                address.query_pairs_mut().append_pair("pageToken", token);
            }
            let body = self.ask(self.http.client.get(address), SMALL).await?;
            let page: Page = serde_json::from_slice(&body).map_err(|_| CloudError::Malformed)?;
            found.extend(page.files);
            next = page.next_page_token;
            if next.is_none() {
                break;
            }
        }
        Ok(found)
    }

    /// Folders of this app whose name holds `part`.
    pub async fn folders(&self, part: &str) -> Result<Vec<Found>, CloudError> {
        self.search(&format!(
            "mimeType = '{FOLDER}' and name contains '{}' and trashed = false",
            quoted(part)
        ))
        .await
    }

    /// The oldest child of `parent` with exactly this name.
    pub async fn child(&self, parent: &str, name: &str) -> Result<Option<String>, CloudError> {
        let found = self
            .search(&format!(
                "name = '{}' and '{}' in parents and trashed = false",
                quoted(name),
                quoted(parent)
            ))
            .await?;
        // Drive's search does not mind upper and lower case.
        Ok(found
            .into_iter()
            .find(|found| found.name == name)
            .map(|found| found.id))
    }

    /// Folders directly inside `parent`.
    pub async fn sub_folders(&self, parent: &str) -> Result<Vec<Found>, CloudError> {
        self.search(&format!(
            "mimeType = '{FOLDER}' and '{}' in parents and trashed = false",
            quoted(parent)
        ))
        .await
    }

    /// Creates a new folder without looking first.
    pub async fn make_folder(
        &self,
        parent: Option<&str>,
        name: &str,
    ) -> Result<String, CloudError> {
        let mut about = json!({ "name": name, "mimeType": FOLDER });
        if let Some(parent) = parent {
            about["parents"] = json!([parent]);
        }
        let mut address = self.http.endpoints.files.clone();
        address.query_pairs_mut().append_pair("fields", "id");
        let request = self
            .http
            .client
            .post(address)
            .header("content-type", "application/json")
            .body(about.to_string());
        made(&self.ask(request, SMALL).await?)
    }

    /// Top-level folder of this name, made only when missing (`true` if made).
    pub async fn root_folder(&self, name: &str) -> Result<(String, bool), CloudError> {
        let there = self
            .search(&format!(
                "name = '{}' and mimeType = '{FOLDER}' and trashed = false",
                quoted(name)
            ))
            .await?
            .into_iter()
            .find(|found| found.name == name)
            .map(|found| found.id);
        match there {
            Some(id) => Ok((id, false)),
            None => Ok((self.make_folder(None, name).await?, true)),
        }
    }

    /// Writes a file: over the one with `id`, or a new one in `parent`.
    pub async fn write(
        &self,
        parent: &str,
        id: Option<&str>,
        name: &str,
        content: &[u8],
    ) -> Result<String, CloudError> {
        let kind = if name.ends_with(".json") {
            "application/json"
        } else {
            "application/octet-stream"
        };
        let about = match id {
            Some(_) => json!({ "name": name }),
            None => json!({ "name": name, "parents": [parent] }),
        };
        let mut address = match id {
            Some(id) => under(&self.http.endpoints.upload, id)?,
            None => self.http.endpoints.upload.clone(),
        };
        let large = content.len() > ONE_REQUEST;
        address
            .query_pairs_mut()
            .append_pair("uploadType", if large { "resumable" } else { "multipart" })
            .append_pair("fields", "id");
        let request = match id {
            Some(_) => self.http.client.patch(address),
            None => self.http.client.post(address),
        };
        if large {
            return self
                .write_large(request, &about.to_string(), kind, content)
                .await;
        }
        // Long enough that no content holds it by chance, and checked anyway.
        let mut boundary = format!("zephium-{}", crate::digest(content));
        while content
            .windows(boundary.len())
            .any(|part| part == boundary.as_bytes())
        {
            boundary = format!("zephium-{}", crate::digest(boundary.as_bytes()));
        }
        let mut body = format!(
            "--{boundary}\r\nContent-Type: application/json; charset=UTF-8\r\n\r\n{about}\r\n--{boundary}\r\nContent-Type: {kind}\r\n\r\n"
        )
        .into_bytes();
        body.extend_from_slice(content);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        let request = request
            .header(
                "content-type",
                format!("multipart/related; boundary={boundary}"),
            )
            .body(body);
        made(&self.ask(request, SMALL).await?)
    }

    async fn write_large(
        &self,
        request: RequestBuilder,
        about: &str,
        kind: &str,
        content: &[u8],
    ) -> Result<String, CloudError> {
        let begun = request
            .bearer_auth(self.token)
            .header("content-type", "application/json; charset=UTF-8")
            .header("x-upload-content-type", kind)
            .body(about.to_owned());
        let (status, headers, body) = self.http.send(begun, SMALL).await?;
        if !status.is_success() {
            return Err(refusal(status, &body));
        }
        // The content goes only where the rest does.
        let address = headers
            .get(LOCATION)
            .and_then(|at| at.to_str().ok())
            .and_then(|at| Url::parse(at).ok())
            .filter(|at| at.origin() == self.http.endpoints.upload.origin())
            .ok_or(CloudError::Malformed)?;
        let request = self
            .http
            .client
            .put(address)
            .header("content-type", kind)
            .body(content.to_vec());
        made(&self.ask(request, SMALL).await?)
    }

    pub async fn read(&self, id: &str, most: usize) -> Result<Zeroizing<Vec<u8>>, CloudError> {
        let mut address = self.at(id)?;
        address.query_pairs_mut().append_pair("alt", "media");
        self.ask(self.http.client.get(address), most).await
    }
}

fn under(base: &Url, id: &str) -> Result<Url, CloudError> {
    // An id is a word of Drive's own, never a path.
    if id.is_empty()
        || id.len() > 256
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(CloudError::Malformed);
    }
    let mut address = base.clone();
    address
        .path_segments_mut()
        .map_err(|()| CloudError::Malformed)?
        .push(id);
    Ok(address)
}

fn made(body: &[u8]) -> Result<String, CloudError> {
    serde_json::from_slice::<Made>(body)
        .map(|made| made.id)
        .map_err(|_| CloudError::Malformed)
}
