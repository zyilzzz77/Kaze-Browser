//! 30-minute TTL (`stale-while-revalidate`) weather cache with atomic disk persistence
//! and zero disk writes when an entry is still fresh.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::WeatherSnapshot;

/// Default weather cache TTL: 30 minutes.
pub const DEFAULT_TTL_SECS: u64 = 30 * 60;
/// Maximum cached locations retained on disk.
const MAX_CACHE_ENTRIES: usize = 24;
/// Maximum cache file size read from disk (256 KiB).
const MAX_CACHE_FILE_BYTES: u64 = 256 * 1024;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct PersistedCache {
    schema_version: u32,
    entries: HashMap<String, WeatherSnapshot>,
}

/// Result of querying [`WeatherCache`].
#[derive(Clone, Debug, PartialEq)]
pub enum CacheLookup {
    /// Entry is fresh (`age < ttl`). Do not fetch or write to disk.
    Fresh(WeatherSnapshot),
    /// Entry exists but is older than `ttl`. Return immediately and revalidate on demand.
    Stale(WeatherSnapshot),
    /// No cached entry exists for this location.
    Miss,
}

/// In-memory + atomic on-disk weather cache.
pub struct WeatherCache {
    path: Option<PathBuf>,
    ttl_secs: u64,
    loaded: bool,
    entries: HashMap<String, WeatherSnapshot>,
}

impl WeatherCache {
    /// Create a cache backed by `path` (lazy-loaded on first access, never touched at startup).
    pub fn new(path: Option<PathBuf>, ttl_secs: u64) -> Self {
        Self {
            path,
            ttl_secs: ttl_secs.max(60),
            loaded: false,
            entries: HashMap::new(),
        }
    }

    fn ensure_loaded(&mut self) {
        if self.loaded {
            return;
        }
        self.loaded = true;
        let Some(path) = self.path.as_deref() else {
            return;
        };
        let Ok(meta) = std::fs::symlink_metadata(path) else {
            return;
        };
        if !meta.file_type().is_file() || meta.len() > MAX_CACHE_FILE_BYTES {
            return;
        }
        let Ok(bytes) = std::fs::read(path) else {
            return;
        };
        if let Ok(parsed) = serde_json::from_slice::<PersistedCache>(&bytes) {
            if parsed.schema_version == 1 {
                self.entries = parsed.entries;
            }
        }
    }

    /// Look up a location key using current UNIX timestamp in seconds.
    pub fn get(&mut self, key: &str, now_unix: u64) -> CacheLookup {
        self.ensure_loaded();
        let Some(entry) = self.entries.get(key) else {
            return CacheLookup::Miss;
        };
        let fetched = entry.fetched_at_unix.max(0.0) as u64;
        let age = now_unix.saturating_sub(fetched);
        let mut snapshot = entry.clone();
        if age < self.ttl_secs {
            snapshot.stale = false;
            CacheLookup::Fresh(snapshot)
        } else {
            snapshot.stale = true;
            CacheLookup::Stale(snapshot)
        }
    }

    /// Store a freshly fetched snapshot and persist atomically to disk.
    pub fn put(&mut self, key: String, mut snapshot: WeatherSnapshot) {
        self.ensure_loaded();
        snapshot.stale = false;
        self.entries.insert(key, snapshot);
        if self.entries.len() > MAX_CACHE_ENTRIES {
            // Evict oldest entry.
            if let Some(oldest_key) = self
                .entries
                .iter()
                .min_by(|a, b| {
                    a.1.fetched_at_unix
                        .partial_cmp(&b.1.fetched_at_unix)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .map(|(k, _)| k.clone())
            {
                self.entries.remove(&oldest_key);
            }
        }
        if let Some(path) = self.path.as_deref() {
            let _ = write_atomic(
                path,
                &PersistedCache {
                    schema_version: 1,
                    entries: self.entries.clone(),
                },
            );
        }
    }
}

/// Current UNIX timestamp in seconds.
pub fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn write_atomic(path: &Path, payload: &PersistedCache) -> std::io::Result<()> {
    let Some(parent) = path.parent() else {
        return Ok(());
    };
    std::fs::create_dir_all(parent)?;
    let bytes = serde_json::to_vec(payload)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, &bytes)?;
    if let Err(err) = std::fs::rename(&tmp, path) {
        // On Windows, rename over an existing file can fail if a reader holds it briefly;
        // remove destination and retry once before cleaning up tmp.
        let _ = std::fs::remove_file(path);
        if std::fs::rename(&tmp, path).is_err() {
            let _ = std::fs::remove_file(&tmp);
            return Err(err);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{WeatherAtmosphere, WeatherLocation};

    fn sample(fetched_at: u64) -> WeatherSnapshot {
        WeatherSnapshot {
            location: WeatherLocation {
                name: "Jakarta".into(),
                admin1: Some("Jakarta".into()),
                country: Some("Indonesia".into()),
                country_code: Some("ID".into()),
                latitude: -6.21,
                longitude: 106.85,
                timezone: Some("Asia/Jakarta".into()),
            },
            temperature_c: 28.5,
            apparent_temperature_c: 31.2,
            weather_code: 3,
            atmosphere: WeatherAtmosphere::Cloudy,
            label_en: "Cloudy".into(),
            label_id: "Berawan".into(),
            cloud_cover_pct: 78,
            humidity_pct: 74,
            wind_speed_kmh: 9.4,
            is_day: false,
            fetched_at_unix: fetched_at as f64,
            stale: false,
            attribution: "Open-Meteo (CC-BY-4.0)".into(),
        }
    }

    #[test]
    fn cache_fresh_stale_and_atomic_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("weather-cache.json");
        let mut cache = WeatherCache::new(Some(file.clone()), DEFAULT_TTL_SECS);
        let snap = sample(10_000);
        let key = snap.location.cache_key();
        assert_eq!(cache.get(&key, 10_000), CacheLookup::Miss);

        cache.put(key.clone(), snap);
        assert!(file.is_file());

        // Reload in a brand new WeatherCache instance to verify atomic disk persistence.
        let mut reloaded = WeatherCache::new(Some(file), DEFAULT_TTL_SECS);
        assert!(matches!(
            reloaded.get(&key, 10_000 + 1799),
            CacheLookup::Fresh(s) if !s.stale && s.location.name == "Jakarta"
        ));
        assert!(matches!(
            reloaded.get(&key, 10_000 + 1800),
            CacheLookup::Stale(s) if s.stale
        ));
    }
}
