//! Hardened Open-Meteo Forecast, Geocoding, and opt-in city-level IP location client.

use std::net::IpAddr;
use std::sync::OnceLock;
use std::time::Duration;

use reqwest::redirect::Policy;
use serde::Deserialize;
use url::Url;

use crate::cache::now_unix_secs;
use crate::wmo::map_wmo;
use crate::{round_city_coord, WeatherError, WeatherLocation, WeatherSnapshot};

/// Hard streaming body cap: 512 KiB.
pub const MAX_RESPONSE_BYTES: usize = 512 * 1024;
/// Hard request timeout: 8 seconds.
pub const REQUEST_TIMEOUT_SECS: u64 = 8;
/// Maximum HTTP redirects allowed within the strict allowlist.
const MAX_REDIRECT_HOPS: usize = 2;
/// Official CC-BY-4.0 attribution required by Open-Meteo.
pub const ATTRIBUTION: &str = "Open-Meteo (CC-BY-4.0)";

const FORECAST_BASE: &str = "https://api.open-meteo.com/v1/forecast";
const GEOCODING_BASE: &str = "https://geocoding-api.open-meteo.com/v1/search";
const AUTO_DETECT_PRIMARY: &str = "https://get.geojs.io/v1/ip/geo.json";
const AUTO_DETECT_FALLBACK: &str = "https://ipwho.is/";

const ALLOWED_HOSTS: &[&str] = &[
    "api.open-meteo.com",
    "geocoding-api.open-meteo.com",
    "get.geojs.io",
    "ipwho.is",
];

static SHARED_HTTP: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();

fn is_disallowed_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_documentation()
                || v4.is_unspecified()
                || v4.is_multicast()
                // CGNAT 100.64.0.0/10
                || (v4.octets()[0] == 100 && (v4.octets()[1] & 0xC0) == 64)
        }
        IpAddr::V6(v6) => {
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || v6.is_unique_local()
                || v6.is_unicast_link_local()
                || v6
                    .to_ipv4_mapped()
                    .is_some_and(|v4| is_disallowed_ip(IpAddr::V4(v4)))
        }
    }
}

/// Validate that a URL is strictly HTTPS and points to an allowlisted host with no embedded credentials.
pub fn is_allowed_weather_url(url: &Url) -> bool {
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    if let Ok(ip) = host.parse::<IpAddr>() {
        if is_disallowed_ip(ip) {
            return false;
        }
    }
    ALLOWED_HOSTS
        .iter()
        .any(|allowed| host.eq_ignore_ascii_case(allowed))
}

fn build_http_client(allow_test_loopback: bool) -> Result<reqwest::Client, String> {
    let policy = Policy::custom(move |attempt| {
        if attempt.previous().len() >= MAX_REDIRECT_HOPS {
            return attempt.error("too many redirects");
        }
        let next = attempt.url();
        let allowed = if allow_test_loopback {
            next.host_str() == Some("127.0.0.1")
        } else {
            is_allowed_weather_url(next)
        };
        if allowed {
            attempt.follow()
        } else {
            attempt.error("redirect host disallowed")
        }
    });
    reqwest::Client::builder()
        .user_agent(concat!("Zephium/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(REQUEST_TIMEOUT_SECS))
        .pool_idle_timeout(Duration::from_secs(30))
        .redirect(policy)
        .build()
        .map_err(|e| e.to_string())
}

/// Pure-Rust Open-Meteo client with lazy `reqwest::Client` initialization.
#[derive(Clone, Debug)]
pub struct WeatherClient {
    forecast_base: String,
    geocoding_base: String,
    auto_detect_primary: String,
    auto_detect_fallback: String,
    allow_test_loopback: bool,
}

impl Default for WeatherClient {
    fn default() -> Self {
        Self::new()
    }
}

impl WeatherClient {
    /// Production client strictly locked to HTTPS allowlisted hosts.
    pub fn new() -> Self {
        Self {
            forecast_base: FORECAST_BASE.to_owned(),
            geocoding_base: GEOCODING_BASE.to_owned(),
            auto_detect_primary: AUTO_DETECT_PRIMARY.to_owned(),
            auto_detect_fallback: AUTO_DETECT_FALLBACK.to_owned(),
            allow_test_loopback: false,
        }
    }

    /// Test-only constructor pointing at a local `127.0.0.1` mock server.
    #[cfg(test)]
    pub fn with_test_bases(forecast: String, geocoding: String, auto_detect: String) -> Self {
        Self {
            forecast_base: forecast,
            geocoding_base: geocoding,
            auto_detect_primary: auto_detect.clone(),
            auto_detect_fallback: auto_detect,
            allow_test_loopback: true,
        }
    }

    fn http(&self) -> Result<reqwest::Client, WeatherError> {
        if self.allow_test_loopback {
            return build_http_client(true).map_err(WeatherError::Network);
        }
        SHARED_HTTP
            .get_or_init(|| build_http_client(false))
            .clone()
            .map_err(WeatherError::Network)
    }

    async fn fetch_bounded_json(&self, url: Url) -> Result<Vec<u8>, WeatherError> {
        if !self.allow_test_loopback && !is_allowed_weather_url(&url) {
            return Err(WeatherError::DisallowedHost);
        }
        let client = self.http()?;
        let mut resp = client
            .get(url)
            .header(reqwest::header::ACCEPT, "application/json")
            .send()
            .await
            .map_err(|e| WeatherError::Network(e.to_string()))?;

        let status = resp.status();
        if !status.is_success() {
            return Err(WeatherError::HttpStatus(status.as_u16()));
        }
        if let Some(len) = resp.content_length() {
            if len > MAX_RESPONSE_BYTES as u64 {
                return Err(WeatherError::ResponseTooLarge);
            }
        }
        let mut buf = Vec::with_capacity(4096);
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| WeatherError::Network(e.to_string()))?
        {
            if buf.len().saturating_add(chunk.len()) > MAX_RESPONSE_BYTES {
                return Err(WeatherError::ResponseTooLarge);
            }
            buf.extend_from_slice(&chunk);
        }
        Ok(buf)
    }

    /// Search cities via Open-Meteo Geocoding API.
    pub async fn search_cities(
        &self,
        query: &str,
        language: &str,
    ) -> Result<Vec<WeatherLocation>, WeatherError> {
        let trimmed = query.trim();
        if trimmed.len() < 2 || trimmed.len() > 80 {
            return Err(WeatherError::InvalidInput);
        }
        let lang = if language.len() == 2 && language.bytes().all(|b| b.is_ascii_alphabetic()) {
            language.to_ascii_lowercase()
        } else {
            "en".to_owned()
        };
        let mut url = Url::parse(&self.geocoding_base).map_err(|_| WeatherError::InvalidInput)?;
        url.query_pairs_mut()
            .append_pair("name", trimmed)
            .append_pair("count", "8")
            .append_pair("language", &lang)
            .append_pair("format", "json");

        let bytes = self.fetch_bounded_json(url).await?;
        let parsed: GeocodingResponse =
            serde_json::from_slice(&bytes).map_err(|_| WeatherError::Parse)?;
        Ok(parsed
            .results
            .unwrap_or_default()
            .into_iter()
            .filter(|r| r.latitude.is_finite() && r.longitude.is_finite())
            .map(|r| WeatherLocation {
                name: r.name,
                admin1: r.admin1,
                country: r.country,
                country_code: r.country_code,
                latitude: round_city_coord(r.latitude),
                longitude: round_city_coord(r.longitude),
                timezone: r.timezone,
            })
            .collect())
    }

    /// Fetch current local weather for `location` from Open-Meteo Forecast API.
    pub async fn fetch_current(
        &self,
        location: &WeatherLocation,
    ) -> Result<WeatherSnapshot, WeatherError> {
        if !location.latitude.is_finite()
            || !location.longitude.is_finite()
            || !(-90.0..=90.0).contains(&location.latitude)
            || !(-180.0..=180.0).contains(&location.longitude)
        {
            return Err(WeatherError::InvalidInput);
        }
        let lat = round_city_coord(location.latitude);
        let lon = round_city_coord(location.longitude);
        let mut url = Url::parse(&self.forecast_base).map_err(|_| WeatherError::InvalidInput)?;
        url.query_pairs_mut()
            .append_pair("latitude", &format!("{lat:.2}"))
            .append_pair("longitude", &format!("{lon:.2}"))
            .append_pair(
                "current",
                "temperature_2m,apparent_temperature,weather_code,cloud_cover,relative_humidity_2m,wind_speed_10m,is_day",
            )
            .append_pair("timezone", "auto")
            .append_pair("timeformat", "unixtime");

        let bytes = self.fetch_bounded_json(url).await?;
        let parsed: ForecastResponse =
            serde_json::from_slice(&bytes).map_err(|_| WeatherError::Parse)?;
        let current = parsed.current;
        let cond = map_wmo(current.weather_code);
        let mut normalized_loc = location.clone();
        normalized_loc.latitude = lat;
        normalized_loc.longitude = lon;
        if normalized_loc.timezone.is_none() {
            normalized_loc.timezone = parsed.timezone;
        }
        Ok(WeatherSnapshot {
            location: normalized_loc,
            temperature_c: current.temperature_2m,
            apparent_temperature_c: current.apparent_temperature,
            weather_code: current.weather_code,
            atmosphere: cond.atmosphere,
            label_en: cond.label_en.to_owned(),
            label_id: cond.label_id.to_owned(),
            cloud_cover_pct: current.cloud_cover.clamp(0.0, 100.0).round() as u8,
            humidity_pct: current.relative_humidity_2m.clamp(0.0, 100.0).round() as u8,
            wind_speed_kmh: current.wind_speed_10m.max(0.0),
            is_day: current.is_day != 0,
            fetched_at_unix: now_unix_secs() as f64,
            stale: false,
            attribution: ATTRIBUTION.to_owned(),
        })
    }

    /// Opt-in approximate city-level location detection via HTTPS IP geolocation.
    /// Never called unless the user explicitly enables auto-detect.
    pub async fn detect_city_opt_in(&self) -> Result<WeatherLocation, WeatherError> {
        if let Ok(url) = Url::parse(&self.auto_detect_primary) {
            if let Ok(bytes) = self.fetch_bounded_json(url).await {
                if let Some(loc) = parse_geojs(&bytes) {
                    return Ok(loc);
                }
            }
        }
        let fallback_url =
            Url::parse(&self.auto_detect_fallback).map_err(|_| WeatherError::InvalidInput)?;
        let bytes = self.fetch_bounded_json(fallback_url).await?;
        parse_ipwhois(&bytes).ok_or(WeatherError::Parse)
    }
}

#[derive(Deserialize)]
struct GeocodingResponse {
    results: Option<Vec<GeocodingItem>>,
}

#[derive(Deserialize)]
struct GeocodingItem {
    name: String,
    admin1: Option<String>,
    country: Option<String>,
    country_code: Option<String>,
    latitude: f64,
    longitude: f64,
    timezone: Option<String>,
}

#[derive(Deserialize)]
struct ForecastResponse {
    timezone: Option<String>,
    current: CurrentBlock,
}

#[derive(Deserialize)]
struct CurrentBlock {
    temperature_2m: f64,
    apparent_temperature: f64,
    weather_code: u16,
    cloud_cover: f64,
    relative_humidity_2m: f64,
    wind_speed_10m: f64,
    is_day: u8,
}

#[derive(Deserialize)]
struct GeoJsResponse {
    city: Option<String>,
    region: Option<String>,
    country: Option<String>,
    country_code: Option<String>,
    latitude: Option<String>,
    longitude: Option<String>,
    timezone: Option<String>,
}

fn parse_geojs(bytes: &[u8]) -> Option<WeatherLocation> {
    let g: GeoJsResponse = serde_json::from_slice(bytes).ok()?;
    let lat: f64 = g.latitude?.parse().ok()?;
    let lon: f64 = g.longitude?.parse().ok()?;
    if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
        return None;
    }
    let name = g
        .city
        .filter(|s| !s.trim().is_empty())
        .or_else(|| g.region.clone().filter(|s| !s.trim().is_empty()))
        .or_else(|| g.country.clone().filter(|s| !s.trim().is_empty()))?;
    Some(WeatherLocation {
        name,
        admin1: g.region,
        country: g.country,
        country_code: g.country_code,
        latitude: round_city_coord(lat),
        longitude: round_city_coord(lon),
        timezone: g.timezone,
    })
}

#[derive(Deserialize)]
struct IpWhoIsResponse {
    success: Option<bool>,
    city: Option<String>,
    region: Option<String>,
    country: Option<String>,
    country_code: Option<String>,
    latitude: Option<f64>,
    longitude: Option<f64>,
}

fn parse_ipwhois(bytes: &[u8]) -> Option<WeatherLocation> {
    let g: IpWhoIsResponse = serde_json::from_slice(bytes).ok()?;
    if g.success == Some(false) {
        return None;
    }
    let lat = g.latitude?;
    let lon = g.longitude?;
    if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
        return None;
    }
    let name = g
        .city
        .filter(|s| !s.trim().is_empty())
        .or_else(|| g.region.clone().filter(|s| !s.trim().is_empty()))
        .or_else(|| g.country.clone().filter(|s| !s.trim().is_empty()))?;
    Some(WeatherLocation {
        name,
        admin1: g.region,
        country: g.country,
        country_code: g.country_code,
        latitude: round_city_coord(lat),
        longitude: round_city_coord(lon),
        timezone: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    async fn spawn_mock(status: &str, body: Vec<u8>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let status = status.to_owned();
        tokio::spawn(async move {
            if let Ok((mut sock, _)) = listener.accept().await {
                let mut req = [0u8; 2048];
                let _ = sock.read(&mut req).await;
                let header = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = sock.write_all(header.as_bytes()).await;
                let _ = sock.write_all(&body).await;
            }
        });
        format!("http://{addr}")
    }

    #[test]
    fn allowlist_rejects_http_credentials_and_unknown_hosts() {
        assert!(is_allowed_weather_url(
            &Url::parse("https://api.open-meteo.com/v1/forecast").unwrap()
        ));
        assert!(is_allowed_weather_url(
            &Url::parse("https://geocoding-api.open-meteo.com/v1/search").unwrap()
        ));
        assert!(!is_allowed_weather_url(
            &Url::parse("http://api.open-meteo.com/v1/forecast").unwrap()
        ));
        assert!(!is_allowed_weather_url(
            &Url::parse("https://user:pass@api.open-meteo.com/v1/forecast").unwrap()
        ));
        assert!(!is_allowed_weather_url(
            &Url::parse("https://evil.example.com/v1/forecast").unwrap()
        ));
        assert!(!is_allowed_weather_url(
            &Url::parse("https://127.0.0.1/v1/forecast").unwrap()
        ));
    }

    #[tokio::test]
    async fn fetches_mock_forecast_and_maps_wmo_codes() {
        let json = r#"{
            "timezone": "Asia/Jakarta",
            "current": {
                "temperature_2m": 27.4,
                "apparent_temperature": 30.1,
                "weather_code": 3,
                "cloud_cover": 82,
                "relative_humidity_2m": 79,
                "wind_speed_10m": 11.2,
                "is_day": 0
            }
        }"#;
        let base = spawn_mock("200 OK", json.as_bytes().to_vec()).await;
        let client = WeatherClient::with_test_bases(base.clone(), base.clone(), base);
        let loc = WeatherLocation {
            name: "Jakarta".into(),
            admin1: Some("Jakarta".into()),
            country: Some("Indonesia".into()),
            country_code: Some("ID".into()),
            latitude: -6.2088,
            longitude: 106.8456,
            timezone: None,
        };
        let snap = client.fetch_current(&loc).await.unwrap();
        assert_eq!(snap.weather_code, 3);
        assert_eq!(snap.label_en, "Cloudy");
        assert_eq!(snap.label_id, "Berawan");
        assert!(!snap.is_day);
        assert_eq!(snap.location.latitude, -6.21);
        assert_eq!(snap.location.longitude, 106.85);
    }

    #[tokio::test]
    async fn enforces_512kib_response_size_cap() {
        let oversized = vec![b' '; MAX_RESPONSE_BYTES + 1024];
        let base = spawn_mock("200 OK", oversized).await;
        let client = WeatherClient::with_test_bases(base.clone(), base.clone(), base);
        let err = client.search_cities("Jakarta", "id").await.unwrap_err();
        assert!(matches!(err, WeatherError::ResponseTooLarge));
    }

    #[tokio::test]
    async fn fetches_mock_geocoding_results() {
        let json = r#"{
            "results": [
                {
                    "name": "Bandung",
                    "admin1": "West Java",
                    "country": "Indonesia",
                    "country_code": "ID",
                    "latitude": -6.9175,
                    "longitude": 107.6191,
                    "timezone": "Asia/Jakarta"
                }
            ]
        }"#;
        let base = spawn_mock("200 OK", json.as_bytes().to_vec()).await;
        let client = WeatherClient::with_test_bases(base.clone(), base.clone(), base);
        let cities = client.search_cities("Bandung", "id").await.unwrap();
        assert_eq!(cities.len(), 1);
        assert_eq!(cities[0].name, "Bandung");
        assert_eq!(cities[0].latitude, -6.92);
    }
}
