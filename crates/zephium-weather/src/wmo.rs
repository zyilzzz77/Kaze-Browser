//! WMO Weather Interpretation Codes (0-99) mapped to English & Indonesian labels
//! and GPU-friendly Start Page atmosphere categories.

use serde::{Deserialize, Serialize};

/// Visual atmosphere category used by Zephium's Dynamic Weather Sky.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum WeatherAtmosphere {
    Clear,
    PartlyCloudy,
    Cloudy,
    Fog,
    Drizzle,
    Rain,
    Snow,
    Thunderstorm,
}

/// Human-readable WMO condition mapping in English and Indonesian.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WmoCondition {
    pub atmosphere: WeatherAtmosphere,
    pub label_en: &'static str,
    pub label_id: &'static str,
}

/// Map a WMO weather code (0-99) to its atmosphere category and EN/ID labels.
pub fn map_wmo(code: u16) -> WmoCondition {
    match code {
        0 => WmoCondition {
            atmosphere: WeatherAtmosphere::Clear,
            label_en: "Clear",
            label_id: "Cerah",
        },
        1 => WmoCondition {
            atmosphere: WeatherAtmosphere::PartlyCloudy,
            label_en: "Mostly Clear",
            label_id: "Cerah Berawan",
        },
        2 => WmoCondition {
            atmosphere: WeatherAtmosphere::PartlyCloudy,
            label_en: "Partly Cloudy",
            label_id: "Cerah Berawan",
        },
        3 => WmoCondition {
            atmosphere: WeatherAtmosphere::Cloudy,
            label_en: "Cloudy",
            label_id: "Berawan",
        },
        45 | 48 => WmoCondition {
            atmosphere: WeatherAtmosphere::Fog,
            label_en: "Foggy",
            label_id: "Berkabut",
        },
        51 | 53 | 55 | 56 | 57 => WmoCondition {
            atmosphere: WeatherAtmosphere::Drizzle,
            label_en: "Drizzle",
            label_id: "Gerimis",
        },
        61 | 63 | 65 | 66 | 67 | 80 | 81 | 82 => WmoCondition {
            atmosphere: WeatherAtmosphere::Rain,
            label_en: "Rain",
            label_id: "Hujan",
        },
        71 | 73 | 75 | 77 | 85 | 86 => WmoCondition {
            atmosphere: WeatherAtmosphere::Snow,
            label_en: "Snow",
            label_id: "Salju",
        },
        95 | 96 | 99 => WmoCondition {
            atmosphere: WeatherAtmosphere::Thunderstorm,
            label_en: "Thunderstorm",
            label_id: "Badai Petir",
        },
        _ => WmoCondition {
            atmosphere: WeatherAtmosphere::Cloudy,
            label_en: "Cloudy",
            label_id: "Berawan",
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_common_wmo_codes_in_en_and_id() {
        let clear = map_wmo(0);
        assert_eq!(clear.atmosphere, WeatherAtmosphere::Clear);
        assert_eq!(clear.label_en, "Clear");
        assert_eq!(clear.label_id, "Cerah");

        let partly = map_wmo(2);
        assert_eq!(partly.atmosphere, WeatherAtmosphere::PartlyCloudy);
        assert_eq!(partly.label_id, "Cerah Berawan");

        let cloudy = map_wmo(3);
        assert_eq!(cloudy.atmosphere, WeatherAtmosphere::Cloudy);
        assert_eq!(cloudy.label_id, "Berawan");

        let fog = map_wmo(45);
        assert_eq!(fog.atmosphere, WeatherAtmosphere::Fog);
        assert_eq!(fog.label_id, "Berkabut");

        let drizzle = map_wmo(53);
        assert_eq!(drizzle.atmosphere, WeatherAtmosphere::Drizzle);
        assert_eq!(drizzle.label_id, "Gerimis");

        let rain = map_wmo(63);
        assert_eq!(rain.atmosphere, WeatherAtmosphere::Rain);
        assert_eq!(rain.label_id, "Hujan");

        let snow = map_wmo(73);
        assert_eq!(snow.atmosphere, WeatherAtmosphere::Snow);
        assert_eq!(snow.label_id, "Salju");

        let storm = map_wmo(95);
        assert_eq!(storm.atmosphere, WeatherAtmosphere::Thunderstorm);
        assert_eq!(storm.label_id, "Badai Petir");
    }
}
