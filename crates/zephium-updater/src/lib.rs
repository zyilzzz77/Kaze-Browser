//! Pure-Rust personal GitHub Releases auto-updater for Zephium.
//!
//! Designed for zero idle RAM: no background timers, no persistent HTTP client,
//! and strictly streaming disk I/O with mandatory SHA-256 verification against
//! `SHA256SUMS.txt` before any installer is staged.

use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use tokio::io::AsyncWriteExt;
use url::Url;

/// Default personal GitHub repository for Kaze Browser releases.
pub const DEFAULT_UPDATE_REPO: &str = match option_env!("KAZE_UPDATE_REPO") {
    Some(repo) => repo,
    None => match option_env!("ZEPHIUM_UPDATE_REPO") {
        Some(repo) => repo,
        None => "zyilzzz77/Kaze-Browser",
    },
};

const UPSTREAM_FORBIDDEN_REPO: &str = "zephium-browser/zephium";
const GITHUB_API_BASE: &str = "https://api.github.com";
const MAX_CHECKSUMS_BYTES: usize = 256 * 1024;
const PROGRESS_EMIT_STEP_BYTES: u64 = 128 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

const TRUSTED_DOWNLOAD_HOSTS: &[&str] = &[
    "github.com",
    "api.github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];

#[derive(Debug, Error)]
pub enum UpdateError {
    #[error("update repository is invalid or forbidden: {0}")]
    InvalidRepository(String),
    #[error("invalid version string: {0}")]
    InvalidVersion(String),
    #[error("untrusted download URL: {0}")]
    UntrustedUrl(String),
    #[error("network request failed: {0}")]
    Network(String),
    #[error("GitHub API rate limit exceeded; please try again later")]
    RateLimited,
    #[error("no published release found in repository")]
    NoReleaseFound,
    #[error("release is missing a Windows x64 setup installer")]
    MissingInstallerAsset,
    #[error("release is missing SHA256SUMS.txt checksum manifest")]
    MissingChecksumAsset,
    #[error("SHA256SUMS.txt does not contain a valid SHA-256 entry for {0}")]
    ChecksumNotFound(String),
    #[error("SHA-256 verification failed (expected {expected}, got {actual})")]
    ChecksumMismatch { expected: String, actual: String },
    #[error("download cancelled by user")]
    Cancelled,
    #[error("filesystem error: {0}")]
    Io(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseAsset {
    pub name: String,
    pub download_url: String,
    pub size: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseInfo {
    pub tag: String,
    pub version: String,
    pub release_url: String,
    pub published_at: String,
    pub notes: String,
    pub installer: ReleaseAsset,
    pub checksums: ReleaseAsset,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CheckOutcome {
    UpToDate { latest_version: String, tag: String },
    UpdateAvailable(ReleaseInfo),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadProgress {
    pub downloaded: u64,
    pub total: u64,
    pub percent: u8,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StagedInstaller {
    pub path: PathBuf,
    pub version: String,
    pub tag: String,
    pub sha256: String,
    pub bytes: u64,
}

/// Parsed release version supporting standard semver (`1.0.8`), prereleases
/// (`1.0.9-beta.1`), and post-release custom builds (`1.0.8-custom.2`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub suffix: VersionSuffix,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VersionSuffix {
    PreRelease(Vec<SuffixPart>),
    Stable,
    Custom(u64),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SuffixPart {
    Num(u64),
    Text(String),
}

impl Ord for SuffixPart {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Num(a), Self::Num(b)) => a.cmp(b),
            (Self::Num(_), Self::Text(_)) => Ordering::Less,
            (Self::Text(_), Self::Num(_)) => Ordering::Greater,
            (Self::Text(a), Self::Text(b)) => a.cmp(b),
        }
    }
}

impl PartialOrd for SuffixPart {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for VersionSuffix {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::PreRelease(a), Self::PreRelease(b)) => a.cmp(b),
            (Self::PreRelease(_), Self::Stable | Self::Custom(_)) => Ordering::Less,
            (Self::Stable, Self::PreRelease(_)) => Ordering::Greater,
            (Self::Stable, Self::Stable) => Ordering::Equal,
            (Self::Stable, Self::Custom(_)) => Ordering::Less,
            (Self::Custom(_), Self::PreRelease(_) | Self::Stable) => Ordering::Greater,
            (Self::Custom(a), Self::Custom(b)) => a.cmp(b),
        }
    }
}

impl PartialOrd for VersionSuffix {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| self.suffix.cmp(&other.suffix))
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

pub fn parse_version(raw: &str) -> Result<Version, UpdateError> {
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    let without_build = stripped.split('+').next().unwrap_or(stripped);
    let (core, suffix_raw) = match without_build.split_once('-') {
        Some((c, s)) => (c, Some(s)),
        None => (without_build, None),
    };
    let mut parts = core.split('.');
    let major = parts
        .next()
        .and_then(|s| s.parse::<u64>().ok())
        .ok_or_else(|| UpdateError::InvalidVersion(raw.to_owned()))?;
    let minor = parts
        .next()
        .and_then(|s| s.parse::<u64>().ok())
        .ok_or_else(|| UpdateError::InvalidVersion(raw.to_owned()))?;
    let patch = parts
        .next()
        .and_then(|s| s.parse::<u64>().ok())
        .ok_or_else(|| UpdateError::InvalidVersion(raw.to_owned()))?;
    if parts.next().is_some() {
        return Err(UpdateError::InvalidVersion(raw.to_owned()));
    }

    let suffix = match suffix_raw {
        None => VersionSuffix::Stable,
        Some("") => return Err(UpdateError::InvalidVersion(raw.to_owned())),
        Some(s) => {
            if let Some(num) = s
                .strip_prefix("custom.")
                .and_then(|rest| rest.parse::<u64>().ok())
            {
                VersionSuffix::Custom(num)
            } else {
                let ids = s
                    .split('.')
                    .map(|part| match part.parse::<u64>() {
                        Ok(n) => SuffixPart::Num(n),
                        Err(_) => SuffixPart::Text(part.to_ascii_lowercase()),
                    })
                    .collect();
                VersionSuffix::PreRelease(ids)
            }
        }
    };

    Ok(Version {
        major,
        minor,
        patch,
        suffix,
    })
}

/// Validates that `repo` has the `<owner>/<name>` shape and is NOT the
/// upstream `zephium-browser/Zephium` repository.
pub fn validate_repository(repo: &str) -> Result<String, UpdateError> {
    let trimmed = repo.trim().trim_matches('/');
    let Some((owner, name)) = trimmed.split_once('/') else {
        return Err(UpdateError::InvalidRepository(repo.to_owned()));
    };
    if owner.is_empty()
        || name.is_empty()
        || name.contains('/')
        || !owner
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err(UpdateError::InvalidRepository(repo.to_owned()));
    }
    if trimmed.eq_ignore_ascii_case(UPSTREAM_FORBIDDEN_REPO) {
        return Err(UpdateError::InvalidRepository(
            "upstream zephium-browser/Zephium is forbidden as update source".to_owned(),
        ));
    }
    Ok(trimmed.to_owned())
}

/// Validates that a download URL uses HTTPS on a trusted GitHub host.
pub fn validate_download_url(raw: &str, allow_http_loopback: bool) -> Result<Url, UpdateError> {
    let url = Url::parse(raw).map_err(|_| UpdateError::UntrustedUrl(raw.to_owned()))?;
    let host = url
        .host_str()
        .ok_or_else(|| UpdateError::UntrustedUrl(raw.to_owned()))?;
    if allow_http_loopback && url.scheme() == "http" && matches!(host, "127.0.0.1" | "localhost") {
        return Ok(url);
    }
    if url.scheme() != "https" {
        return Err(UpdateError::UntrustedUrl(raw.to_owned()));
    }
    if TRUSTED_DOWNLOAD_HOSTS
        .iter()
        .any(|trusted| host.eq_ignore_ascii_case(trusted))
    {
        Ok(url)
    } else {
        Err(UpdateError::UntrustedUrl(raw.to_owned()))
    }
}

/// Parses `SHA256SUMS.txt` and extracts the expected lowercase 64-hex SHA-256
/// digest for `target_filename`.
pub fn parse_sha256sums(content: &str, target_filename: &str) -> Result<String, UpdateError> {
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((hash_part, rest)) = line.split_once(char::is_whitespace) else {
            continue;
        };
        let hash = hash_part.trim();
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let file_part = rest.trim().trim_start_matches('*').trim_start_matches("./");
        if file_part == target_filename {
            return Ok(hash.to_ascii_lowercase());
        }
    }
    Err(UpdateError::ChecksumNotFound(target_filename.to_owned()))
}

fn sanitize_installer_filename(name: &str) -> Result<String, UpdateError> {
    let clean = Path::new(name)
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| UpdateError::Io("invalid installer filename".to_owned()))?;
    if clean != name || clean.is_empty() || clean.contains("..") || !clean.ends_with(".exe") {
        return Err(UpdateError::Io("unsafe installer filename".to_owned()));
    }
    Ok(clean.to_owned())
}

#[derive(Debug, Deserialize)]
struct GithubReleaseDto {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    assets: Vec<GithubAssetDto>,
}

#[derive(Debug, Deserialize)]
struct GithubAssetDto {
    name: String,
    browser_download_url: String,
    size: u64,
}

fn select_windows_installer(assets: &[GithubAssetDto]) -> Option<&GithubAssetDto> {
    assets
        .iter()
        .find(|asset| {
            let lower = asset.name.to_ascii_lowercase();
            lower.ends_with("_x64-setup.exe") || lower.ends_with("-x64-setup.exe")
        })
        .or_else(|| {
            assets.iter().find(|asset| {
                let lower = asset.name.to_ascii_lowercase();
                lower.ends_with("-setup.exe") && lower.contains("x64")
            })
        })
}

fn select_checksums_asset(assets: &[GithubAssetDto]) -> Option<&GithubAssetDto> {
    assets
        .iter()
        .find(|asset| asset.name.eq_ignore_ascii_case("SHA256SUMS.txt"))
        .or_else(|| {
            assets
                .iter()
                .find(|asset| asset.name.eq_ignore_ascii_case("SHA256SUMS"))
        })
}

/// Pure-Rust lazy GitHub Releases updater client.
#[derive(Clone, Debug)]
pub struct GithubUpdater {
    repo: String,
    api_base: String,
    allow_http_loopback: bool,
}

impl GithubUpdater {
    pub fn new(repo: &str) -> Result<Self, UpdateError> {
        Ok(Self {
            repo: validate_repository(repo)?,
            api_base: GITHUB_API_BASE.to_owned(),
            allow_http_loopback: false,
        })
    }

    pub fn default_personal() -> Result<Self, UpdateError> {
        Self::new(DEFAULT_UPDATE_REPO)
    }

    #[cfg(test)]
    pub(crate) fn with_api_base(repo: &str, api_base: String) -> Result<Self, UpdateError> {
        Ok(Self {
            repo: validate_repository(repo)?,
            api_base,
            allow_http_loopback: true,
        })
    }

    pub fn repo(&self) -> &str {
        &self.repo
    }

    fn build_client(user_agent: &str) -> Result<reqwest::Client, UpdateError> {
        reqwest::Client::builder()
            .user_agent(user_agent)
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(REQUEST_TIMEOUT)
            .redirect(reqwest::redirect::Policy::limited(5))
            .build()
            .map_err(|e| UpdateError::Network(e.to_string()))
    }

    fn build_download_client(user_agent: &str) -> Result<reqwest::Client, UpdateError> {
        reqwest::Client::builder()
            .user_agent(user_agent)
            .connect_timeout(CONNECT_TIMEOUT)
            .redirect(reqwest::redirect::Policy::limited(5))
            .build()
            .map_err(|e| UpdateError::Network(e.to_string()))
    }

    /// Queries GitHub Releases for the latest release and compares it against
    /// `current_version`. Returns `(outcome, new_etag)`.
    pub async fn check_latest(
        &self,
        current_version: &str,
        etag: Option<&str>,
    ) -> Result<(Option<CheckOutcome>, Option<String>), UpdateError> {
        let current = parse_version(current_version)?;
        let ua = format!("Zephium-Updater/{current_version}");
        let client = Self::build_client(&ua)?;
        let url = format!("{}/repos/{}/releases/latest", self.api_base, self.repo);
        let mut request = client
            .get(&url)
            .header(reqwest::header::ACCEPT, "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28");
        if let Some(tag) = etag.filter(|s| !s.is_empty()) {
            request = request.header(reqwest::header::IF_NONE_MATCH, tag);
        }

        let response = request
            .send()
            .await
            .map_err(|e| UpdateError::Network(e.to_string()))?;

        let status = response.status();
        let next_etag = response
            .headers()
            .get(reqwest::header::ETAG)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);

        if status == reqwest::StatusCode::NOT_MODIFIED {
            return Ok((None, next_etag.or_else(|| etag.map(str::to_owned))));
        }
        if status == reqwest::StatusCode::NOT_FOUND {
            return Err(UpdateError::NoReleaseFound);
        }
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS
            || (status == reqwest::StatusCode::FORBIDDEN
                && response
                    .headers()
                    .get("x-ratelimit-remaining")
                    .and_then(|v| v.to_str().ok())
                    == Some("0"))
        {
            return Err(UpdateError::RateLimited);
        }
        if !status.is_success() {
            return Err(UpdateError::Network(format!(
                "GitHub API returned HTTP {}",
                status.as_u16()
            )));
        }

        let body_bytes = response
            .bytes()
            .await
            .map_err(|e| UpdateError::Network(format!("failed to read release response: {e}")))?;
        let dto: GithubReleaseDto = serde_json::from_slice(&body_bytes)
            .map_err(|e| UpdateError::Network(format!("invalid release JSON: {e}")))?;

        if dto.draft {
            return Err(UpdateError::NoReleaseFound);
        }

        let latest = parse_version(&dto.tag_name)?;
        let normalized_latest = dto
            .tag_name
            .trim()
            .strip_prefix('v')
            .or_else(|| dto.tag_name.trim().strip_prefix('V'))
            .unwrap_or(dto.tag_name.trim())
            .to_owned();

        if latest <= current {
            return Ok((
                Some(CheckOutcome::UpToDate {
                    latest_version: normalized_latest,
                    tag: dto.tag_name,
                }),
                next_etag,
            ));
        }

        let installer_dto =
            select_windows_installer(&dto.assets).ok_or(UpdateError::MissingInstallerAsset)?;
        let checksums_dto =
            select_checksums_asset(&dto.assets).ok_or(UpdateError::MissingChecksumAsset)?;

        validate_download_url(
            &installer_dto.browser_download_url,
            self.allow_http_loopback,
        )?;
        validate_download_url(
            &checksums_dto.browser_download_url,
            self.allow_http_loopback,
        )?;
        let _ = sanitize_installer_filename(&installer_dto.name)?;

        let release = ReleaseInfo {
            tag: dto.tag_name,
            version: normalized_latest,
            release_url: dto.html_url,
            published_at: dto.published_at.unwrap_or_default(),
            notes: dto.body.unwrap_or_default(),
            installer: ReleaseAsset {
                name: installer_dto.name.clone(),
                download_url: installer_dto.browser_download_url.clone(),
                size: installer_dto.size,
            },
            checksums: ReleaseAsset {
                name: checksums_dto.name.clone(),
                download_url: checksums_dto.browser_download_url.clone(),
                size: checksums_dto.size,
            },
        };

        Ok((Some(CheckOutcome::UpdateAvailable(release)), next_etag))
    }

    /// Downloads `SHA256SUMS.txt` and streams the installer directly to disk
    /// while computing incremental SHA-256. Deletes the staged file immediately
    /// if cancelled or if the SHA-256 digest does not match.
    pub async fn download_and_verify<F>(
        &self,
        release: &ReleaseInfo,
        staging_dir: &Path,
        cancel: Arc<AtomicBool>,
        on_progress: F,
    ) -> Result<StagedInstaller, UpdateError>
    where
        F: Fn(DownloadProgress) + Send + Sync,
    {
        if cancel.load(AtomicOrdering::Acquire) {
            return Err(UpdateError::Cancelled);
        }

        let safe_name = sanitize_installer_filename(&release.installer.name)?;
        let checksums_url =
            validate_download_url(&release.checksums.download_url, self.allow_http_loopback)?;
        let installer_url =
            validate_download_url(&release.installer.download_url, self.allow_http_loopback)?;

        let ua = format!("Zephium-Updater/{}", release.version);
        let meta_client = Self::build_client(&ua)?;
        let checksums_resp = meta_client
            .get(checksums_url)
            .send()
            .await
            .map_err(|e| UpdateError::Network(e.to_string()))?;
        if !checksums_resp.status().is_success() {
            return Err(UpdateError::Network(format!(
                "failed to fetch SHA256SUMS.txt (HTTP {})",
                checksums_resp.status().as_u16()
            )));
        }
        let checksums_bytes = checksums_resp
            .bytes()
            .await
            .map_err(|e| UpdateError::Network(e.to_string()))?;
        if checksums_bytes.len() > MAX_CHECKSUMS_BYTES {
            return Err(UpdateError::Network(
                "SHA256SUMS.txt exceeded size limit".to_owned(),
            ));
        }
        let checksums_text = std::str::from_utf8(&checksums_bytes)
            .map_err(|_| UpdateError::ChecksumNotFound(safe_name.clone()))?;
        let expected_sha256 = parse_sha256sums(checksums_text, &safe_name)?;

        tokio::fs::create_dir_all(staging_dir)
            .await
            .map_err(|e| UpdateError::Io(e.to_string()))?;

        let part_path = staging_dir.join(format!("{safe_name}.part"));
        let final_path = staging_dir.join(&safe_name);
        let _ = tokio::fs::remove_file(&part_path).await;

        let dl_client = Self::build_download_client(&ua)?;
        let mut resp = dl_client
            .get(installer_url)
            .send()
            .await
            .map_err(|e| UpdateError::Network(e.to_string()))?;
        if !resp.status().is_success() {
            return Err(UpdateError::Network(format!(
                "installer download failed (HTTP {})",
                resp.status().as_u16()
            )));
        }

        // Verify final redirected URL is still on a trusted host.
        validate_download_url(resp.url().as_str(), self.allow_http_loopback)?;

        let total = resp.content_length().unwrap_or(release.installer.size);
        let mut file = tokio::fs::File::create(&part_path)
            .await
            .map_err(|e| UpdateError::Io(e.to_string()))?;

        let mut hasher = Sha256::new();
        let mut downloaded: u64 = 0;
        let mut last_emitted: u64 = 0;

        on_progress(DownloadProgress {
            downloaded: 0,
            total,
            percent: 0,
        });

        let stream_result: Result<(), UpdateError> = async {
            while let Some(chunk) = resp
                .chunk()
                .await
                .map_err(|e| UpdateError::Network(e.to_string()))?
            {
                if cancel.load(AtomicOrdering::Acquire) {
                    return Err(UpdateError::Cancelled);
                }
                hasher.update(&chunk);
                file.write_all(&chunk)
                    .await
                    .map_err(|e| UpdateError::Io(e.to_string()))?;
                downloaded = downloaded.saturating_add(chunk.len() as u64);
                if downloaded.saturating_sub(last_emitted) >= PROGRESS_EMIT_STEP_BYTES {
                    last_emitted = downloaded;
                    on_progress(DownloadProgress {
                        downloaded,
                        total,
                        percent: compute_percent(downloaded, total),
                    });
                }
            }
            file.flush()
                .await
                .map_err(|e| UpdateError::Io(e.to_string()))?;
            file.sync_all()
                .await
                .map_err(|e| UpdateError::Io(e.to_string()))?;
            Ok(())
        }
        .await;

        drop(file);

        if let Err(err) = stream_result {
            let _ = tokio::fs::remove_file(&part_path).await;
            return Err(err);
        }

        let actual_sha256 = hex_lower(&hasher.finalize());
        if actual_sha256 != expected_sha256 {
            let _ = tokio::fs::remove_file(&part_path).await;
            let _ = tokio::fs::remove_file(&final_path).await;
            return Err(UpdateError::ChecksumMismatch {
                expected: expected_sha256,
                actual: actual_sha256,
            });
        }

        on_progress(DownloadProgress {
            downloaded,
            total: total.max(downloaded),
            percent: 100,
        });

        let _ = tokio::fs::remove_file(&final_path).await;
        tokio::fs::rename(&part_path, &final_path)
            .await
            .map_err(|e| UpdateError::Io(e.to_string()))?;

        Ok(StagedInstaller {
            path: final_path,
            version: release.version.clone(),
            tag: release.tag.clone(),
            sha256: actual_sha256,
            bytes: downloaded,
        })
    }
}

fn compute_percent(downloaded: u64, total: u64) -> u8 {
    if total == 0 {
        return 0;
    }
    let pct = downloaded.saturating_mul(100) / total;
    u8::try_from(pct.min(100)).unwrap_or(100)
}

fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn version_comparison_handles_semver_prerelease_and_custom_builds() {
        let v108 = parse_version("v1.0.8").unwrap();
        let v108_bare = parse_version("1.0.8").unwrap();
        let v108_beta = parse_version("v1.0.8-beta.1").unwrap();
        let v108_c1 = parse_version("v1.0.8-custom.1").unwrap();
        let v108_c2 = parse_version("v1.0.8-custom.2").unwrap();
        let v109 = parse_version("v1.0.9").unwrap();

        assert_eq!(v108, v108_bare);
        assert!(v108_beta < v108);
        assert!(v108 < v108_c1);
        assert!(v108_c1 < v108_c2);
        assert!(v108_c2 < v109);
        assert!(parse_version("1.0").is_err());
        assert!(parse_version("v1.0.8-").is_err());
    }

    #[test]
    fn repository_validation_rejects_upstream_and_accepts_personal() {
        assert!(validate_repository("zyilzzz77/Kaze-Browser").is_ok());
        assert!(validate_repository("zyilzzz77/Zephium").is_ok());
        assert!(validate_repository(DEFAULT_UPDATE_REPO).is_ok());
        assert!(matches!(
            validate_repository("zephium-browser/Zephium"),
            Err(UpdateError::InvalidRepository(_))
        ));
        assert!(matches!(
            validate_repository("Zephium-Browser/zephium"),
            Err(UpdateError::InvalidRepository(_))
        ));
        assert!(validate_repository("badrepo").is_err());
    }

    #[test]
    fn sha256sums_parser_supports_standard_and_binary_star_formats() {
        let content = "\
# comment
bb948235c0bc1738910bb162442a7039d79ae7f833eb76cb4e2fda8028ccfd4d  Zephium_1.0.8_x64-setup.exe
0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF *./Zephium_1.0.9_x64-setup.exe
deadbeef  short.exe
";
        assert_eq!(
            parse_sha256sums(content, "Zephium_1.0.8_x64-setup.exe").unwrap(),
            "bb948235c0bc1738910bb162442a7039d79ae7f833eb76cb4e2fda8028ccfd4d"
        );
        assert_eq!(
            parse_sha256sums(content, "Zephium_1.0.9_x64-setup.exe").unwrap(),
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
        );
        assert!(matches!(
            parse_sha256sums(content, "short.exe"),
            Err(UpdateError::ChecksumNotFound(_))
        ));
        assert!(matches!(
            parse_sha256sums(content, "missing.exe"),
            Err(UpdateError::ChecksumNotFound(_))
        ));
    }

    #[test]
    fn download_url_validation_allows_only_trusted_https_hosts() {
        assert!(validate_download_url(
            "https://github.com/zyilzzz77/Zephium/releases/download/v1.0.9/Zephium_1.0.9_x64-setup.exe",
            false
        )
        .is_ok());
        assert!(validate_download_url(
            "https://objects.githubusercontent.com/github-production-release-asset/foo",
            false
        )
        .is_ok());
        assert!(validate_download_url("http://github.com/foo.exe", false).is_err());
        assert!(validate_download_url("https://evil.example/foo.exe", false).is_err());
    }

    async fn spawn_mock_release_server(
        installer_bytes: Vec<u8>,
        checksum_override: Option<String>,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let base = format!("http://{addr}");
        let base_clone = base.clone();

        let digest =
            checksum_override.unwrap_or_else(|| hex_lower(&Sha256::digest(&installer_bytes)));
        let sums = format!("{digest}  Zephium_1.0.9_x64-setup.exe\n");
        let release_json = serde_json::json!({
            "tag_name": "v1.0.9",
            "html_url": "https://github.com/zyilzzz77/Zephium/releases/tag/v1.0.9",
            "published_at": "2026-12-28T00:00:00Z",
            "body": "## Changes\n- Faster startup",
            "draft": false,
            "assets": [
                {
                    "name": "Zephium_1.0.9_x64-setup.exe",
                    "browser_download_url": format!("{base_clone}/download/Zephium_1.0.9_x64-setup.exe"),
                    "size": installer_bytes.len()
                },
                {
                    "name": "SHA256SUMS.txt",
                    "browser_download_url": format!("{base_clone}/download/SHA256SUMS.txt"),
                    "size": sums.len()
                }
            ]
        })
        .to_string();

        let handle = tokio::spawn(async move {
            for _ in 0..4 {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = [0u8; 2048];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let path = req
                    .lines()
                    .next()
                    .and_then(|l| l.split_whitespace().nth(1))
                    .unwrap_or("/");
                let (content_type, body): (&str, Vec<u8>) = match path {
                    "/repos/zyilzzz77/Zephium/releases/latest" => {
                        ("application/json", release_json.as_bytes().to_vec())
                    }
                    "/download/SHA256SUMS.txt" => ("text/plain", sums.as_bytes().to_vec()),
                    "/download/Zephium_1.0.9_x64-setup.exe" => {
                        ("application/octet-stream", installer_bytes.clone())
                    }
                    _ => ("text/plain", b"not found".to_vec()),
                };
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = socket.write_all(header.as_bytes()).await;
                let _ = socket.write_all(&body).await;
                let _ = socket.shutdown().await;
            }
        });

        (base, handle)
    }

    #[tokio::test]
    async fn end_to_end_verified_download_stages_file_and_reports_progress() {
        let payload = vec![0x5Au8; 300 * 1024];
        let (base, server) = spawn_mock_release_server(payload.clone(), None).await;
        let updater = GithubUpdater::with_api_base("zyilzzz77/Zephium", base).unwrap();

        let (outcome, _) = updater.check_latest("1.0.8", None).await.unwrap();
        let Some(CheckOutcome::UpdateAvailable(release)) = outcome else {
            panic!("expected update available");
        };
        assert_eq!(release.version, "1.0.9");

        let dir = tempfile::tempdir().unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let last_pct = Arc::new(std::sync::atomic::AtomicU8::new(0));
        let pct_clone = last_pct.clone();
        let staged = updater
            .download_and_verify(&release, dir.path(), cancel, move |p| {
                pct_clone.store(p.percent, AtomicOrdering::Release);
            })
            .await
            .unwrap();

        assert_eq!(last_pct.load(AtomicOrdering::Acquire), 100);
        assert!(staged.path.exists());
        assert_eq!(staged.bytes, payload.len() as u64);
        assert_eq!(std::fs::read(&staged.path).unwrap(), payload);
        server.abort();
    }

    #[tokio::test]
    async fn tampered_installer_triggers_checksum_mismatch_and_deletes_temp_file() {
        let payload = vec![0xABu8; 128 * 1024];
        let mut tampered = payload.clone();
        tampered[42] ^= 0x01;
        let expected = hex_lower(&Sha256::digest(&payload));

        let (base, server) = spawn_mock_release_server(tampered, Some(expected)).await;
        let updater = GithubUpdater::with_api_base("zyilzzz77/Zephium", base).unwrap();
        let (outcome, _) = updater.check_latest("1.0.8", None).await.unwrap();
        let Some(CheckOutcome::UpdateAvailable(release)) = outcome else {
            panic!("expected update available");
        };

        let dir = tempfile::tempdir().unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let err = updater
            .download_and_verify(&release, dir.path(), cancel, |_| {})
            .await
            .unwrap_err();
        assert!(matches!(err, UpdateError::ChecksumMismatch { .. }));
        assert!(!dir.path().join("Zephium_1.0.9_x64-setup.exe").exists());
        assert!(!dir.path().join("Zephium_1.0.9_x64-setup.exe.part").exists());
        server.abort();
    }
}
