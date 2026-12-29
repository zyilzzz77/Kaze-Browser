//! Pure-Rust Open-Meteo weather engine for Zephium's Start Page.
//!
//! - Zero API key required (Open-Meteo Forecast & Geocoding APIs, CC-BY-4.0).
//! - Privacy-first: manual city search by default; opt-in city-level IP auto-detect
//!   (OFF by default, rounded to 2 decimal places).
//! - Lazy HTTP client (`OnceLock`, `rustls`, `pool_idle_timeout(30s)`), strict HTTPS
//!   host allowlist + per-hop redirect guard + `<= 512 KiB` streaming body cap.
//! - 30-minute TTL (`stale-while-revalidate`) with atomic disk cache writes and
//!   zero background polling.

pub mod cache;
pub mod client;
pub mod wmo;

pub use cache::{CacheLookup, WeatherCache, DEFAULT_TTL_SECS};
pub use client::{WeatherClient, MAX_RESPONSE_BYTES, REQUEST_TIMEOUT_SECS};
pub use wmo::{map_wmo, WeatherAtmosphere, WmoCondition};

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Location resolved either by manual city search or opt-in city-level auto-detect.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WeatherLocation {
    pub name: String,
    pub admin1: Option<String>,
    pub country: Option<String>,
    pub country_code: Option<String>,
    pub latitude: f64,
    pub longitude: f64,
    pub timezone: Option<String>,
}

impl WeatherLocation {
    /// Rounded coordinate cache key (2 decimals ≈ 1.1 km city-level granularity).
    pub fn cache_key(&self) -> String {
        let lat = round_city_coord(self.latitude);
        let lon = round_city_coord(self.longitude);
        format!("{lat:.2},{lon:.2}")
    }
}

/// Round coordinates to 2 decimal places (~1.1 km) so city-level weather never
/// retains fine-grained GPS precision.
pub fn round_city_coord(value: f64) -> f64 {
    if !value.is_finite() {
        return 0.0;
    }
    (value * 100.0).round() / 100.0
}

/// Current weather snapshot projected to the Start Page UI.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WeatherSnapshot {
    pub location: WeatherLocation,
    pub temperature_c: f64,
    pub apparent_temperature_c: f64,
    pub weather_code: u16,
    pub atmosphere: WeatherAtmosphere,
    pub label_en: String,
    pub label_id: String,
    pub cloud_cover_pct: u8,
    pub humidity_pct: u8,
    pub wind_speed_kmh: f64,
    pub is_day: bool,
    pub fetched_at_unix: f64,
    pub stale: bool,
    pub attribution: String,
}

/// Errors returned by the weather engine.
#[derive(Debug, Error)]
pub enum WeatherError {
    #[error("invalid location coordinates or query")]
    InvalidInput,
    #[error("weather host refused by security policy")]
    DisallowedHost,
    #[error("weather response exceeded size cap")]
    ResponseTooLarge,
    #[error("weather request failed: {0}")]
    Network(String),
    #[error("weather server returned HTTP {0}")]
    HttpStatus(u16),
    #[error("weather payload could not be parsed")]
    Parse,
}
