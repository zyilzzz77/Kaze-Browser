//! Privileged Tauri IPC commands for Zephium's pure-Rust Open-Meteo weather engine.
//!
//! - Strictly on-demand: zero background timers or polling.
//! - Auto-Detect Area is OFF by default and only runs when explicitly invoked by opt-in.
//! - 30-minute TTL (`stale-while-revalidate`) persisted atomically in
//!   `<app_data_dir>/startpage/weather-cache.json`.

use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use serde::Serialize;
use tauri::{AppHandle, Manager as _, WebviewWindow};
use zephium_weather::{
    CacheLookup, WeatherCache, WeatherClient, WeatherLocation, WeatherSnapshot, DEFAULT_TTL_SECS,
};

use crate::{authorize, CallerPolicy};

static CACHE: OnceLock<Mutex<WeatherCache>> = OnceLock::new();

fn cache_path(app: &AppHandle) -> Option<PathBuf> {
    app.path()
        .app_data_dir()
        .ok()
        .map(|dir| dir.join("startpage").join("weather-cache.json"))
}

fn weather_cache(app: &AppHandle) -> &'static Mutex<WeatherCache> {
    CACHE.get_or_init(|| Mutex::new(WeatherCache::new(cache_path(app), DEFAULT_TTL_SECS)))
}

#[derive(Clone, Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WeatherResultView {
    pub snapshot: Option<WeatherSnapshot>,
    pub error: Option<String>,
}

/// Fetch current weather for `location` using the 30-minute atomic cache.
/// When `force_refresh` is false and a fresh entry exists, zero network or disk writes occur.
#[tauri::command]
#[specta::specta]
pub(crate) async fn weather_get_current(
    caller: WebviewWindow,
    app: AppHandle,
    location: WeatherLocation,
    force_refresh: bool,
) -> Option<WeatherResultView> {
    if !authorize(&caller, CallerPolicy::Main, "weather_get_current") {
        return None;
    }
    let key = location.cache_key();
    let now = zephium_weather::cache::now_unix_secs();

    let stale_fallback = if !force_refresh {
        let lookup = {
            let mut guard = weather_cache(&app)
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.get(&key, now)
        };
        match lookup {
            CacheLookup::Fresh(snap) => {
                return Some(WeatherResultView {
                    snapshot: Some(snap),
                    error: None,
                });
            }
            CacheLookup::Stale(snap) => Some(snap),
            CacheLookup::Miss => None,
        }
    } else {
        None
    };

    let client = WeatherClient::new();
    match client.fetch_current(&location).await {
        Ok(fresh) => {
            {
                let mut guard = weather_cache(&app)
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                guard.put(key, fresh.clone());
            }
            Some(WeatherResultView {
                snapshot: Some(fresh),
                error: None,
            })
        }
        Err(err) => Some(WeatherResultView {
            snapshot: stale_fallback,
            error: Some(err.to_string()),
        }),
    }
}

/// Search cities via Open-Meteo Geocoding API (manual privacy-first location selection).
#[tauri::command]
#[specta::specta]
pub(crate) async fn weather_search_cities(
    caller: WebviewWindow,
    query: String,
    language: String,
) -> Option<Vec<WeatherLocation>> {
    if !authorize(&caller, CallerPolicy::Main, "weather_search_cities") {
        return None;
    }
    let client = WeatherClient::new();
    match client.search_cities(&query, &language).await {
        Ok(list) => Some(list),
        Err(_) => Some(Vec::new()),
    }
}

/// Opt-in approximate city-level auto-detection (never called unless user opts in).
#[tauri::command]
#[specta::specta]
pub(crate) async fn weather_detect_city_opt_in(caller: WebviewWindow) -> Option<WeatherLocation> {
    if !authorize(&caller, CallerPolicy::Main, "weather_detect_city_opt_in") {
        return None;
    }
    let client = WeatherClient::new();
    client.detect_city_opt_in().await.ok()
}
