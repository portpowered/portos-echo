//! `maps_route` (design 2026-12-02-a2ui-screen.md, 4.4): one Routes API call
//! with the key in the `X-Goog-Api-Key` header, never in a URL. The route goes
//! back to the runner, which draws it with a `Map`. The trace holds
//! `maps.route {status, mode}`: never a place, a coordinate, the summary, a URL
//! or the key.
use super::{A2ui, tools::MAPS_ROUTE, tools::Refusal};
use echo_agent_api::ToolSpec;
use echo_config::{MapsConfig, MapsKey};
use echo_contracts::secret::Secret;
use serde_json::{Map, Value, json};
use std::{
    sync::{Arc, PoisonError},
    time::{Duration, SystemTime},
};

const PATH: &str = "/directions/v2:computeRoutes";
const FIELDS: &str = "routes.duration,routes.distanceMeters,routes.polyline.encodedPolyline,\
    routes.legs.startLocation,routes.legs.endLocation";
const TIMEOUT: Duration = Duration::from_secs(10);
const PLACE_MAX: usize = 200;
const BODY_MAX: usize = 1 << 20;
const MODES: [&str; 4] = ["drive", "walk", "bicycle", "transit"];
const ARGUMENTS: [&str; 3] = ["destination", "origin", "mode"];

/// The configured Maps key, home and Routes endpoint.
pub(super) struct Maps {
    key: MapsKey,
    home: Option<String>,
    url: String,
    client: reqwest::Client,
}

pub(super) fn spec() -> ToolSpec {
    ToolSpec {
        name: MAPS_ROUTE.into(),
        description: "Find a route with Google Maps for showing it on the Echo's screen. Returns the \
            encoded polyline, a summary (duration, distance, arrival as a UTC time) and start and end \
            markers, ready for a Map component. Without an origin the route starts at home."
            .into(),
        input_schema: json!({"type":"object","properties":{
            "destination":{"type":"string","maxLength":PLACE_MAX,
                "description":"An address, a place name, or \"lat,lng\""},
            "origin":{"type":"string","maxLength":PLACE_MAX,
                "description":"Where to start; home when omitted"},
            "mode":{"type":"string","enum":MODES}},
            "required":["destination"],"additionalProperties":false}),
    }
}

impl A2ui {
    /// Offer `Map` and `maps_route` with this configuration's key, or
    /// withdraw both when it has none. The page gets the key through the
    /// screen server's paired settings endpoint.
    pub async fn configure_maps(&self, config: &MapsConfig) {
        let maps = config.google_api_key.clone().and_then(|key| {
            let client = reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .retry(reqwest::retry::never())
                .timeout(TIMEOUT)
                .build()
                .ok()?;
            Some(Arc::new(Maps {
                key,
                home: config.home.clone(),
                url: format!("{}{PATH}", config.routes_url),
                client,
            }))
        });
        let key = maps.as_ref().map(|maps| Secret::new(maps.key.expose().to_owned()));
        self.inner.sender.offer_maps_key(key).await;
        *self.inner.maps.lock().unwrap_or_else(PoisonError::into_inner) = maps;
    }

    /// A Maps key is configured: `Map` and `maps_route` are offered.
    #[must_use]
    pub fn maps_offered(&self) -> bool {
        self.maps().is_some()
    }

    fn maps(&self) -> Option<Arc<Maps>> {
        self.inner.maps.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// `maps_route`: the route for a `Map`; traces `maps.route` with its status only.
    pub(super) async fn maps_route(&self, args: &Value) -> Result<Value, Refusal> {
        let mode = args
            .get("mode")
            .and_then(Value::as_str)
            .map_or(Some("drive"), |mode| MODES.into_iter().find(|known| *known == mode));
        let outcome = match self.maps() {
            None => Err((
                "no_key",
                Refusal::new("no_key", MAPS_ROUTE, "maps are not configured on this Echo"),
            )),
            Some(maps) => maps
                .route(args, crate::bridge_time::now())
                .await
                .map_err(|refusal| ("failed", refusal)),
        };
        let status = outcome.as_ref().map_or_else(|(status, _)| *status, |_| "ok");
        self.trace("maps.route", json!({ "status": status, "travel": mode }));
        outcome.map_err(|(_, refusal)| refusal)
    }
}

impl Maps {
    async fn route(&self, args: &Value, now: SystemTime) -> Result<Value, Refusal> {
        let (origin, destination, mode) = self.read_args(args)?;
        let mut body = json!({
            "origin": waypoint(&origin),
            "destination": waypoint(&destination),
            "travelMode": mode.to_ascii_uppercase(),
            "units": "METRIC",
        });
        if mode == "drive" {
            body["routingPreference"] = json!("TRAFFIC_AWARE");
        }
        let unreachable = || Refusal::new("unavailable", MAPS_ROUTE, "the Routes API could not be reached");
        let response = self
            .client
            .post(&self.url)
            .header("X-Goog-Api-Key", self.key.expose())
            .header("X-Goog-FieldMask", FIELDS)
            .json(&body)
            .send()
            .await
            .map_err(|_| unreachable())?;
        let status = response.status();
        if !status.is_success() {
            return Err(Refusal::new(
                "refused",
                MAPS_ROUTE,
                format!("the Routes API answered HTTP {}", status.as_u16()),
            ));
        }
        let bytes = response.bytes().await.map_err(|_| unreachable())?;
        let answer = Some(bytes)
            .filter(|bytes| bytes.len() <= BODY_MAX)
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .ok_or_else(|| Refusal::new("answer", MAPS_ROUTE, "the Routes API answer could not be read"))?;
        read_route(&answer, mode, now)
    }

    /// Where from (the home when not named), where to and how.
    fn read_args(&self, args: &Value) -> Result<(String, String, &'static str), Refusal> {
        let object = args
            .as_object()
            .filter(|object| object.keys().all(|key| ARGUMENTS.contains(&key.as_str())))
            .ok_or_else(|| Refusal::new("arguments", MAPS_ROUTE, "destination, and optionally origin and mode"))?;
        let destination = place(object, "destination")?
            .ok_or_else(|| Refusal::new("arguments", "destination", "name where to go"))?;
        let modes = || Refusal::new("arguments", "mode", "one of drive, walk, bicycle, transit");
        let mode = match object.get("mode") {
            None => "drive",
            Some(Value::String(mode)) => MODES.into_iter().find(|known| known == mode).ok_or_else(modes)?,
            Some(_) => return Err(modes()),
        };
        let origin = match place(object, "origin")? {
            Some(origin) => origin,
            None => self
                .home
                .clone()
                .ok_or_else(|| Refusal::new("no_origin", "origin", "name where to start: no home is configured"))?,
        };
        Ok((origin, destination, mode))
    }
}

/// A place argument: trimmed, nonblank, short and without controls.
fn place(object: &Map<String, Value>, key: &'static str) -> Result<Option<String>, Refusal> {
    match object.get(key) {
        None => Ok(None),
        Some(Value::String(text))
            if !text.trim().is_empty() && text.len() <= PLACE_MAX && !text.chars().any(char::is_control) =>
        {
            Ok(Some(text.trim().to_owned()))
        }
        Some(_) => Err(Refusal::new("arguments", key, "a nonblank place of at most 200 bytes")),
    }
}

/// `"lat,lng"` is a location; anything else is an address for Google to find.
fn waypoint(place: &str) -> Value {
    let coordinates = place.split_once(',').and_then(|(lat, lng)| {
        let lat = lat
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|lat| (-90.0..=90.0).contains(lat))?;
        let lng = lng
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|lng| (-180.0..=180.0).contains(lng))?;
        Some((lat, lng))
    });
    match coordinates {
        Some((lat, lng)) => json!({ "location": { "latLng": { "latitude": lat, "longitude": lng } } }),
        None => json!({ "address": place }),
    }
}

/// The runner's answer: what a `Map` draws, already formatted.
fn read_route(answer: &Value, mode: &str, now: SystemTime) -> Result<Value, Refusal> {
    let unreadable = || Refusal::new("answer", MAPS_ROUTE, "the Routes API answer could not be read");
    let route = answer
        .get("routes")
        .and_then(Value::as_array)
        .and_then(|routes| routes.first())
        .ok_or_else(|| {
            Refusal::new(
                "no_route",
                MAPS_ROUTE,
                "Google Maps found no route between these places",
            )
        })?;
    let seconds = route
        .get("duration")
        .and_then(Value::as_str)
        .and_then(|duration| duration.strip_suffix('s'))
        .and_then(|duration| duration.split('.').next())
        .and_then(|duration| duration.parse::<u64>().ok())
        .ok_or_else(unreadable)?;
    let meters = route.get("distanceMeters").and_then(Value::as_u64).unwrap_or(0);
    let polyline = route
        .pointer("/polyline/encodedPolyline")
        .and_then(Value::as_str)
        .ok_or_else(unreadable)?;
    let legs = route.get("legs").and_then(Value::as_array);
    let start = legs
        .and_then(|legs| legs.first())
        .and_then(|leg| lat_lng(leg.pointer("/startLocation/latLng")));
    let end = legs
        .and_then(|legs| legs.last())
        .and_then(|leg| lat_lng(leg.pointer("/endLocation/latLng")));
    let arrive = now
        .checked_add(Duration::from_secs(seconds))
        .and_then(|arrive| echo_bridge_core::utc::endpoint_timestamp(arrive).ok())
        .ok_or_else(unreadable)?;
    let markers: Vec<Value> = [("Start", start), ("End", end)]
        .into_iter()
        .filter_map(|(label, position)| position.map(|position| json!({ "position": position, "label": label })))
        .collect();
    Ok(json!({
        "route": { "polyline": polyline, "mode": mode },
        "summary": { "duration": duration(seconds), "distance": distance(meters), "arriveBy": arrive },
        "markers": markers,
        "draw": "Show it with a Map from urn:portos:echo:a2ui:catalog:v1: route, summary and markers as given.",
    }))
}

fn lat_lng(value: Option<&Value>) -> Option<Value> {
    let value = value?;
    let lat = value.get("latitude")?.as_f64()?;
    let lng = value.get("longitude")?.as_f64()?;
    Some(json!({ "lat": lat, "lng": lng }))
}

/// "25 min", "1 h 5 min" or "2 h".
fn duration(seconds: u64) -> String {
    let minutes = (seconds + 30) / 60;
    match (minutes.max(1) / 60, minutes.max(1) % 60) {
        (0, minutes) => format!("{minutes} min"),
        (hours, 0) => format!("{hours} h"),
        (hours, minutes) => format!("{hours} h {minutes} min"),
    }
}

/// "850 m", "8.4 km" or "18 km".
fn distance(meters: u64) -> String {
    if meters < 1000 {
        return format!("{meters} m");
    }
    let tenths = (meters + 50) / 100;
    if tenths < 100 {
        return format!("{}.{} km", tenths / 10, tenths % 10);
    }
    format!("{} km", (meters + 500) / 1000)
}

#[cfg(test)]
#[path = "maps_tests.rs"]
mod tests;
