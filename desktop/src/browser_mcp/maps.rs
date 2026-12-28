//! Structured Google Maps & Public Transit research (`search_places`,
//! `get_directions`) plus lightweight OpenStreetMap/Nominatim lookup via
//! native Rust `web_fetch` with a >= 1 s rate-limit throttle.

use std::sync::OnceLock;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tokio::sync::Mutex;
use tokio::time::sleep;
use zephium_app::AgentTabAct;
use zephium_browser_mcp::{
    Answer, FetchMode, HttpMethod, MapsAction, ToolFailure, ToolOutput, TravelMode,
};
use zephium_engine::PageAgentOp;

use super::say::{failure, plain, site};
use super::tools::{Tools, LOAD_LIMIT, REST_LIMIT};
use super::web_fetch::{self, FetchRequest};

const NOMINATIM_MIN_GAP: Duration = Duration::from_secs(1);

fn nominatim_throttle() -> &'static Mutex<Option<Instant>> {
    static LAST: OnceLock<Mutex<Option<Instant>>> = OnceLock::new();
    LAST.get_or_init(|| Mutex::new(None))
}

async fn wait_nominatim_slot() {
    let mut guard = nominatim_throttle().lock().await;
    if let Some(last) = *guard {
        let elapsed = last.elapsed();
        if elapsed < NOMINATIM_MIN_GAP {
            sleep(NOMINATIM_MIN_GAP - elapsed).await;
        }
    }
    *guard = Some(Instant::now());
}

fn encode_query_component(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() * 2);
    for b in raw.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push('+'),
            other => {
                out.push('%');
                out.push(hex_digit(other >> 4));
                out.push(hex_digit(other & 0x0f));
            }
        }
    }
    out
}

fn hex_digit(n: u8) -> char {
    match n {
        0..=9 => (b'0' + n) as char,
        _ => (b'A' + (n - 10)) as char,
    }
}

pub(super) struct MapsQuery {
    pub(super) tab: Option<String>,
    pub(super) action: MapsAction,
    pub(super) query: Option<String>,
    pub(super) origin: Option<String>,
    pub(super) destination: Option<String>,
    pub(super) travel_mode: TravelMode,
    pub(super) max_results: usize,
}

impl Tools {
    pub(super) async fn maps_research(&self, req: MapsQuery) -> Result<Answer, ToolFailure> {
        let MapsQuery {
            tab,
            action,
            query,
            origin,
            destination,
            travel_mode,
            max_results,
        } = req;
        let limit = max_results.clamp(1, 25);
        match action {
            MapsAction::OsmLookup => {
                let query = query.ok_or_else(|| {
                    failure("browser_maps_research with osm_lookup requires query.")
                })?;
                osm_lookup(&query, limit).await
            }
            MapsAction::SearchPlaces => {
                let id = self.resolve(tab.as_deref()).await?;
                if let Some(q) = query.filter(|q| !q.is_empty()) {
                    let url = format!(
                        "https://www.google.com/maps/search/{}",
                        encode_query_component(&q)
                    );
                    let asked = self.act(AgentTabAct::Navigate(id, url)).await?;
                    let _ = self
                        .settle(asked.tab.id, asked.settled, LOAD_LIMIT, REST_LIMIT)
                        .await?;
                    sleep(Duration::from_millis(900)).await;
                }
                let (state, value) = self
                    .read(
                        id,
                        PageAgentOp::MapsExtract {
                            mode: "places".into(),
                            max_results: limit,
                        },
                    )
                    .await?;
                let places = parse_maps_places(&value, limit);
                Ok(Answer {
                    output: ToolOutput::Json(json!({
                        "untrusted_content": true,
                        "action": "search_places",
                        "tab_id": state.tab.id.to_string(),
                        "url": state.tab.url,
                        "count": places.len(),
                        "places": places,
                    })),
                    site: site(state.tab.url.as_deref()),
                })
            }
            MapsAction::GetDirections => {
                let id = self.resolve(tab.as_deref()).await?;
                if let (Some(orig), Some(dest)) = (origin.as_deref(), destination.as_deref()) {
                    let mode_param = match travel_mode {
                        TravelMode::Transit => "transit",
                        TravelMode::Driving => "driving",
                        TravelMode::Walking => "walking",
                        TravelMode::TwoWheeler => "two-wheeler",
                    };
                    let url = format!(
                        "https://www.google.com/maps/dir/?api=1&origin={}&destination={}&travelmode={}",
                        encode_query_component(orig),
                        encode_query_component(dest),
                        mode_param
                    );
                    let asked = self.act(AgentTabAct::Navigate(id, url)).await?;
                    let _ = self
                        .settle(asked.tab.id, asked.settled, LOAD_LIMIT, REST_LIMIT)
                        .await?;
                    sleep(Duration::from_millis(1_100)).await;
                }
                let (state, value) = self
                    .read(
                        id,
                        PageAgentOp::MapsExtract {
                            mode: "directions".into(),
                            max_results: limit,
                        },
                    )
                    .await?;
                let routes = parse_maps_directions(&value, travel_mode, limit);
                Ok(Answer {
                    output: ToolOutput::Json(json!({
                        "untrusted_content": true,
                        "action": "get_directions",
                        "travel_mode": travel_mode.as_str(),
                        "tab_id": state.tab.id.to_string(),
                        "url": state.tab.url,
                        "count": routes.len(),
                        "routes": routes,
                    })),
                    site: site(state.tab.url.as_deref()),
                })
            }
        }
    }
}

async fn osm_lookup(query: &str, limit: usize) -> Result<Answer, ToolFailure> {
    wait_nominatim_slot().await;
    let url = format!(
        "https://nominatim.openstreetmap.org/search?format=jsonv2&addressdetails=1&limit={}&q={}",
        limit.min(15),
        encode_query_component(query)
    );
    let outcome = web_fetch::fetch_raw(FetchRequest {
        url,
        method: HttpMethod::Get,
        headers: vec![("Accept".into(), "application/json".into())],
        body: None,
        mode: FetchMode::Json,
        max_bytes: 256 * 1024,
        timeout_ms: 15_000,
        follow_redirects: true,
    })
    .await?;
    parse_nominatim_response(outcome.status, &outcome.body, &outcome.final_url)
}

pub(super) fn parse_nominatim_response(
    status: u16,
    body: &[u8],
    final_url: &str,
) -> Result<Answer, ToolFailure> {
    if status == 429 {
        return Err(failure(
            "OpenStreetMap Nominatim rate-limited this request (HTTP 429). Wait a few seconds before retrying.",
        ));
    }
    if !(200..300).contains(&status) {
        return Err(failure(format!(
            "OpenStreetMap Nominatim returned HTTP {status}."
        )));
    }
    let parsed: Value = serde_json::from_slice(body)
        .map_err(|_| failure("OpenStreetMap Nominatim returned invalid JSON."))?;
    let items: Vec<Value> = parsed
        .as_array()
        .into_iter()
        .flatten()
        .map(|entry| {
            json!({
                "name": plain(entry["name"].as_str().unwrap_or(""), 140),
                "display_name": plain(entry["display_name"].as_str().unwrap_or(""), 260),
                "category": plain(entry["category"].as_str().unwrap_or(""), 60),
                "type": plain(entry["type"].as_str().unwrap_or(""), 60),
                "lat": entry["lat"].as_str().unwrap_or(""),
                "lon": entry["lon"].as_str().unwrap_or(""),
            })
        })
        .collect();
    Ok(Answer {
        output: ToolOutput::Json(json!({
            "untrusted_content": true,
            "action": "osm_lookup",
            "count": items.len(),
            "places": items,
        })),
        site: site(Some(final_url)),
    })
}

/// Pure-Rust normalizer turning raw Google Maps place card lines into clean
/// structured place records.
pub(super) fn parse_maps_places(raw: &Value, limit: usize) -> Vec<Value> {
    let mut out = Vec::new();
    for item in raw["raw_places"]
        .as_array()
        .into_iter()
        .flatten()
        .take(limit)
    {
        let name = plain(item["name"].as_str().unwrap_or(""), 140);
        if name.is_empty() {
            continue;
        }
        let rating_label = item["rating_label"].as_str().unwrap_or("");
        let lines: Vec<String> = item["lines"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(|l| plain(l, 180))
            .filter(|l| !l.is_empty())
            .collect();
        let combined = format!("{rating_label} {}", lines.join(" · "));
        let (rating, review_count) = extract_rating_and_reviews(&combined);
        let price_level = extract_price_level(&combined);
        let open_status = extract_open_status(&lines);
        let distance = extract_distance(&combined);
        let (category, address) = extract_category_and_address(&lines, &name);
        let maps_url = plain(item["maps_url"].as_str().unwrap_or(""), 500);
        out.push(json!({
            "name": name,
            "rating": rating,
            "review_count": review_count,
            "category": category,
            "price_level": price_level,
            "address": address,
            "open_status": open_status,
            "distance": distance,
            "maps_url": maps_url,
        }));
    }
    out
}

/// Pure-Rust normalizer turning raw Google Maps route cards into structured
/// travel times, distances, fares, and public transit segments (KRL, MRT, LRT,
/// TransJakarta, Bus, Walking).
pub(super) fn parse_maps_directions(raw: &Value, mode: TravelMode, limit: usize) -> Vec<Value> {
    let mut routes = Vec::new();
    for item in raw["raw_routes"]
        .as_array()
        .into_iter()
        .flatten()
        .take(limit)
    {
        let lines: Vec<String> = item["lines"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(|l| plain(l, 180))
            .filter(|l| !l.is_empty())
            .collect();
        let badges: Vec<String> = item["badges"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(|b| plain(b, 60))
            .filter(|b| !b.is_empty())
            .collect();
        if lines.is_empty() {
            continue;
        }
        let joined = lines.join(" | ");
        let duration = extract_duration(&joined);
        let distance = extract_distance(&joined);
        let fare = extract_fare(&joined);
        let transit_lines = detect_transit_lines(&joined, &badges);
        let steps: Vec<Value> = lines
            .iter()
            .filter(|line| line.len() > 3)
            .map(|line| {
                let kind = classify_step_kind(line);
                json!({
                    "kind": kind,
                    "detail": line,
                })
            })
            .collect();
        routes.push(json!({
            "travel_mode": mode.as_str(),
            "duration": duration,
            "distance": distance,
            "estimated_fare": fare,
            "transit_lines": transit_lines,
            "steps": steps,
        }));
    }
    routes
}

fn extract_rating_and_reviews(text: &str) -> (Option<f64>, Option<u64>) {
    let mut rating = None;
    for token in text.split(|c: char| c.is_whitespace() || c == '·' || c == '|') {
        let clean = token.trim_matches(|c: char| !c.is_ascii_digit() && c != '.' && c != ',');
        let normalized = clean.replace(',', ".");
        if normalized.len() == 3
            && normalized.as_bytes()[1] == b'.'
            && normalized.as_bytes()[0].is_ascii_digit()
            && normalized.as_bytes()[2].is_ascii_digit()
        {
            if let Ok(val) = normalized.parse::<f64>() {
                if (1.0..=5.0).contains(&val) {
                    rating = Some(val);
                    break;
                }
            }
        }
    }
    let mut reviews = None;
    for part in text.split('(').skip(1) {
        if let Some(inside) = part.split(')').next() {
            let digits: String = inside.chars().filter(char::is_ascii_digit).collect();
            if !digits.is_empty() {
                if let Ok(n) = digits.parse::<u64>() {
                    reviews = Some(n);
                    break;
                }
            }
        }
    }
    (rating, reviews)
}

fn extract_price_level(text: &str) -> Option<String> {
    for token in text.split(|c: char| c.is_whitespace() || c == '·') {
        let t = token.trim();
        if !t.is_empty() && t.chars().all(|c| c == '$') && t.len() <= 4 {
            return Some(t.to_owned());
        }
        if t.starts_with("Rp") && t.len() > 3 {
            return Some(t.to_owned());
        }
    }
    None
}

fn extract_open_status(lines: &[String]) -> Option<String> {
    for line in lines {
        let lower = line.to_ascii_lowercase();
        if lower.contains("open")
            || lower.contains("closed")
            || lower.contains("buka")
            || lower.contains("tutup")
        {
            return Some(line.clone());
        }
    }
    None
}

fn extract_distance(text: &str) -> Option<String> {
    let tokens: Vec<&str> = text.split_whitespace().collect();
    for pair in tokens.windows(2) {
        let num = pair[0].trim_matches(|c: char| !c.is_ascii_digit() && c != '.' && c != ',');
        let unit = pair[1]
            .trim_matches(|c: char| !c.is_ascii_alphabetic())
            .to_ascii_lowercase();
        if !num.is_empty() && matches!(unit.as_str(), "km" | "m" | "mi" | "ft") {
            return Some(format!("{num} {unit}"));
        }
    }
    None
}

fn extract_duration(text: &str) -> Option<String> {
    let tokens: Vec<&str> = text.split_whitespace().collect();
    let is_hour = |u: &str| matches!(u, "hr" | "hrs" | "hour" | "hours" | "jam");
    let is_min = |u: &str| matches!(u, "min" | "mins" | "mnt" | "menit");
    for i in 0..tokens.len().saturating_sub(1) {
        let num = tokens[i].trim_matches(|c: char| !c.is_ascii_digit());
        let unit = tokens[i + 1]
            .trim_matches(|c: char| !c.is_ascii_alphabetic())
            .to_ascii_lowercase();
        if num.is_empty() {
            continue;
        }
        if is_hour(&unit) {
            if i + 3 < tokens.len() {
                let num2 = tokens[i + 2].trim_matches(|c: char| !c.is_ascii_digit());
                let unit2 = tokens[i + 3]
                    .trim_matches(|c: char| !c.is_ascii_alphabetic())
                    .to_ascii_lowercase();
                if !num2.is_empty() && is_min(&unit2) {
                    return Some(format!("{num} {unit} {num2} {unit2}"));
                }
            }
            return Some(format!("{num} {unit}"));
        }
        if is_min(&unit) {
            return Some(format!("{num} {unit}"));
        }
    }
    None
}

fn extract_fare(text: &str) -> Option<String> {
    let tokens: Vec<&str> = text.split_whitespace().collect();
    for (idx, tok) in tokens.iter().enumerate() {
        if tok.starts_with("Rp") || tok.starts_with("IDR") || tok.starts_with('$') {
            if tok.chars().any(|c| c.is_ascii_digit()) {
                return Some(
                    (*tok)
                        .trim_matches(|c: char| c == ',' || c == '·')
                        .to_owned(),
                );
            }
            if let Some(next) = tokens.get(idx + 1) {
                if next.chars().any(|c| c.is_ascii_digit()) {
                    return Some(format!("{tok} {}", next.trim_matches(|c: char| c == '·')));
                }
            }
        }
    }
    None
}

fn extract_category_and_address(lines: &[String], name: &str) -> (Option<String>, Option<String>) {
    let mut category = None;
    let mut address = None;
    for line in lines {
        if line.eq_ignore_ascii_case(name) {
            continue;
        }
        let lower = line.to_ascii_lowercase();
        if address.is_none()
            && (lower.contains("jl.")
                || lower.contains("jalan ")
                || lower.contains("st.")
                || lower.contains("ave")
                || lower.contains("no.")
                || lower.contains("jakarta")
                || lower.contains("stasiun"))
        {
            address = Some(line.clone());
            continue;
        }
        if category.is_none()
            && !lower.contains("open")
            && !lower.contains("buka")
            && !lower.contains("closed")
            && !lower.contains("tutup")
            && line.len() <= 60
        {
            category = Some(line.clone());
        }
    }
    (category, address)
}

fn detect_transit_lines(text: &str, badges: &[String]) -> Vec<String> {
    let mut found = Vec::new();
    let keywords = [
        "krl",
        "commuter line",
        "mrt",
        "lrt",
        "transjakarta",
        "koridor",
        "jaklingko",
        "bus",
        "kereta",
        "lin ",
    ];
    for badge in badges {
        let lower = badge.to_ascii_lowercase();
        if keywords.iter().any(|kw| lower.contains(kw)) && !found.contains(badge) {
            found.push(badge.clone());
        }
    }
    for segment in text.split('|') {
        let trimmed = segment.trim();
        let lower = trimmed.to_ascii_lowercase();
        if keywords.iter().any(|kw| lower.contains(kw)) {
            let short = plain(trimmed, 80);
            if !short.is_empty() && !found.contains(&short) {
                found.push(short);
            }
        }
    }
    found
}

fn classify_step_kind(line: &str) -> &'static str {
    let lower = line.to_ascii_lowercase();
    if lower.contains("krl")
        || lower.contains("commuter")
        || lower.contains("mrt")
        || lower.contains("lrt")
    {
        "rail"
    } else if lower.contains("transjakarta")
        || lower.contains("bus")
        || lower.contains("koridor")
        || lower.contains("jaklingko")
    {
        "bus"
    } else if lower.contains("walk") || lower.contains("jalan kaki") {
        "walk"
    } else {
        "info"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_google_maps_places_fixture_cleanly() {
        let raw = json!({
            "raw_places": [
                {
                    "name": "Bakmi GM Sudirman",
                    "rating_label": "4.6 stars 1,240 reviews",
                    "lines": [
                        "Bakmi GM Sudirman",
                        "4.6 (1,240) · $$",
                        "Restoran Mie",
                        "Jl. Jend. Sudirman No. 45, Jakarta Pusat",
                        "Buka · Tutup pukul 21.00",
                        "350 m"
                    ],
                    "maps_url": "https://www.google.com/maps/place/Bakmi+GM+Sudirman"
                }
            ]
        });
        let places = parse_maps_places(&raw, 10);
        assert_eq!(places.len(), 1);
        assert_eq!(places[0]["name"], "Bakmi GM Sudirman");
        assert_eq!(places[0]["rating"], 4.6);
        assert_eq!(places[0]["review_count"], 1240);
        assert_eq!(places[0]["price_level"], "$$");
        assert_eq!(
            places[0]["address"],
            "Jl. Jend. Sudirman No. 45, Jakarta Pusat"
        );
        assert_eq!(places[0]["distance"], "350 m");
    }

    #[test]
    fn parses_jakarta_krl_mrt_transjakarta_transit_route_fixture() {
        let raw = json!({
            "raw_routes": [
                {
                    "lines": [
                        "42 mnt · 14.5 km",
                        "Rp 8.000",
                        "Jalan kaki 4 mnt ke Stasiun Sudirman",
                        "KRL Commuter Line Lin Cikarang · 3 perhentian menuju Stasiun Manggarai",
                        "TransJakarta Koridor 1 menuju Blok M"
                    ],
                    "badges": ["KRL Commuter Line", "TransJakarta Koridor 1"]
                }
            ]
        });
        let routes = parse_maps_directions(&raw, TravelMode::Transit, 5);
        assert_eq!(routes.len(), 1);
        assert_eq!(routes[0]["duration"], "42 mnt");
        assert_eq!(routes[0]["distance"], "14.5 km");
        assert_eq!(routes[0]["estimated_fare"], "Rp 8.000");
        let lines = routes[0]["transit_lines"].as_array().unwrap();
        assert!(lines.iter().any(|v| v.as_str().unwrap().contains("KRL")));
        assert!(lines
            .iter()
            .any(|v| v.as_str().unwrap().contains("TransJakarta")));
        let steps = routes[0]["steps"].as_array().unwrap();
        assert!(steps.iter().any(|s| s["kind"] == "rail"));
        assert!(steps.iter().any(|s| s["kind"] == "bus"));
        assert!(steps.iter().any(|s| s["kind"] == "walk"));
    }

    #[test]
    fn nominatim_handles_429_and_valid_json() {
        let err = parse_nominatim_response(429, b"", "https://nominatim.openstreetmap.org/search")
            .unwrap_err();
        assert!(err.0.contains("429"));
        let body = br#"[{"name":"Stasiun Sudirman","display_name":"Stasiun Sudirman, Jakarta Pusat","category":"railway","type":"station","lat":"-6.2024","lon":"106.8235"}]"#;
        let ok = parse_nominatim_response(200, body, "https://nominatim.openstreetmap.org/search")
            .unwrap();
        let ToolOutput::Json(val) = ok.output else {
            panic!("expected json");
        };
        assert_eq!(val["count"], 1);
        assert_eq!(val["places"][0]["name"], "Stasiun Sudirman");
    }
}
