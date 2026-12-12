//! A camera's local time and current weather.
//!
//!   GET  /api/cameras/{id}/conditions           everyone signed in
//!   GET  /api/admin/cameras/{id}/location       admins: the coordinates
//!   POST /api/admin/cameras/{id}/location       admins (passkey check)
//!        {latitude, longitude} or {latitude: null, longitude: null}
//!
//! Weather comes from Open-Meteo (free, no account or key). Only this server
//! asks — viewers' browsers never contact it — sending coordinates rounded
//! to 2 decimals (about 1 km), and answers are cached for 10 minutes. Saving
//! a location also sets the camera's time zone from it (used for its clock
//! and for alert times). Viewers never see the coordinates.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use anyhow::{Context, bail};
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tower_sessions::Session;

use crate::{
    auth::{AppError, AuthSession, audit, require_admin},
    passkeys::require_stepped_up_admin,
    routes::AppState,
};

const FRESH_FOR: Duration = Duration::from_secs(10 * 60);
/// If Open-Meteo is unreachable, keep showing a reading this old at most.
const STALE_OK_FOR: Duration = Duration::from_secs(60 * 60);

/// Current conditions, as Open-Meteo reports them.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Current {
    pub temperature_c: f64,
    /// WMO weather code (0 = clear sky, 61 = light rain, …).
    pub weather_code: i64,
    pub is_day: bool,
    pub timezone: String,
}

#[derive(Clone)]
pub struct Weather {
    base: String,
    http: reqwest::Client,
    cache: Arc<Mutex<HashMap<(i32, i32), (Instant, Current)>>>,
}

/// Rounded to 0.01° (~1 km): what we send, and the cache key.
fn rounded(lat: f64, lon: f64) -> (i32, i32) {
    ((lat * 100.0).round() as i32, (lon * 100.0).round() as i32)
}

impl Weather {
    /// `base`: Open-Meteo's API root (OPEN_METEO_URL; tests use a stand-in).
    pub fn new(base: &str) -> anyhow::Result<Self> {
        let http = reqwest::Client::builder().timeout(Duration::from_secs(8)).build()?;
        Ok(Self { base: base.trim_end_matches('/').to_owned(), http, cache: Arc::default() })
    }

    async fn fetch(&self, key: (i32, i32)) -> anyhow::Result<Current> {
        #[derive(Deserialize)]
        struct Reply {
            timezone: String,
            current: Now,
        }
        #[derive(Deserialize)]
        struct Now {
            temperature_2m: f64,
            weather_code: i64,
            is_day: i64,
        }
        let url = format!(
            "{}/v1/forecast?latitude={:.2}&longitude={:.2}&current=temperature_2m,weather_code,is_day&timezone=auto",
            self.base,
            f64::from(key.0) / 100.0,
            f64::from(key.1) / 100.0
        );
        let res = self.http.get(&url).send().await.context("asking Open-Meteo")?;
        if !res.status().is_success() {
            bail!("Open-Meteo answered {}", res.status());
        }
        let reply: Reply = res.json().await.context("reading Open-Meteo's answer")?;
        Ok(Current {
            temperature_c: reply.current.temperature_2m,
            weather_code: reply.current.weather_code,
            is_day: reply.current.is_day == 1,
            timezone: reply.timezone,
        })
    }

    /// Current conditions at (lat, lon): cached for 10 minutes; if
    /// Open-Meteo fails, a reading up to an hour old is still used.
    pub async fn current(&self, lat: f64, lon: f64) -> anyhow::Result<Current> {
        let key = rounded(lat, lon);
        let cached = self.cache.lock().unwrap().get(&key).cloned();
        if let Some((at, current)) = &cached {
            if at.elapsed() < FRESH_FOR {
                return Ok(current.clone());
            }
        }
        match self.fetch(key).await {
            Ok(current) => {
                self.cache.lock().unwrap().insert(key, (Instant::now(), current.clone()));
                Ok(current)
            }
            Err(err) => match cached {
                Some((at, current)) if at.elapsed() < STALE_OK_FOR => {
                    tracing::warn!(err = format!("{err:#}"), "weather: using a cached reading");
                    Ok(current)
                }
                _ => Err(err),
            },
        }
    }
}

/// The sun's altitude in degrees (negative: below the horizon) at `t`, seen
/// from (lat, lon) — NOAA's approximation, good to a fraction of a degree.
pub fn sun_altitude(lat: f64, lon: f64, t: jiff::Timestamp) -> f64 {
    use std::f64::consts::PI;
    let utc = t.to_zoned_datetime(jiff::tz::TimeZone::UTC);
    let minutes = f64::from(utc.hour()) * 60.0 + f64::from(utc.minute()) + f64::from(utc.second()) / 60.0;
    let year_days = if utc.date().in_leap_year() { 366.0 } else { 365.0 };
    let g = 2.0 * PI / year_days * (f64::from(utc.day_of_year()) - 1.0 + (minutes / 60.0 - 12.0) / 24.0);
    let eqtime = 229.18
        * (0.000075 + 0.001868 * g.cos() - 0.032077 * g.sin() - 0.014615 * (2.0 * g).cos() - 0.040849 * (2.0 * g).sin());
    let decl = 0.006918 - 0.399912 * g.cos() + 0.070257 * g.sin() - 0.006758 * (2.0 * g).cos() + 0.000907 * (2.0 * g).sin()
        - 0.002697 * (3.0 * g).cos()
        + 0.00148 * (3.0 * g).sin();
    let solar_minutes = minutes + eqtime + 4.0 * lon;
    let hour_angle = (solar_minutes / 4.0 - 180.0).to_radians();
    let lat = lat.to_radians();
    let cos_zenith = lat.sin() * decl.sin() + lat.cos() * decl.cos() * hour_angle.cos();
    90.0 - cos_zenith.clamp(-1.0, 1.0).acos().to_degrees()
}

/// Was it dark at the camera at `t`? With a location: the sun more than 6°
/// below the horizon (after civil dusk, before civil dawn — the camera's
/// day/night switch happens near sunrise/sunset, safely outside). Without
/// one: 7 PM to 6 AM in the camera's time zone.
pub fn dark_at(latitude: Option<f64>, longitude: Option<f64>, timezone: &str, t: jiff::Timestamp) -> bool {
    match (latitude, longitude) {
        (Some(lat), Some(lon)) => sun_altitude(lat, lon, t) < -6.0,
        _ => {
            let hour = t.in_tz(timezone).map(|z| z.hour()).unwrap_or_else(|_| t.to_zoned_datetime(jiff::tz::TimeZone::UTC).hour());
            !(6..19).contains(&hour)
        }
    }
}

pub async fn get(State(state): State<AppState>, auth: AuthSession, Path(camera_id): Path<i64>) -> Result<Response, AppError> {
    if auth.user().await.is_none() {
        return Ok((StatusCode::UNAUTHORIZED, Json(json!({ "error": "not signed in" }))).into_response());
    }
    let Some(camera) = sqlx::query!("SELECT timezone, latitude, longitude FROM camera WHERE id = ?", camera_id)
        .fetch_optional(&state.db)
        .await?
    else {
        return Ok((StatusCode::NOT_FOUND, Json(json!({ "error": "no such camera" }))).into_response());
    };
    // The time zone is known even without a location; weather needs one.
    let weather = match (camera.latitude, camera.longitude) {
        (Some(lat), Some(lon)) => match state.weather.current(lat, lon).await {
            Ok(c) => Some(json!({ "temperature_c": c.temperature_c, "weather_code": c.weather_code, "is_day": c.is_day })),
            Err(err) => {
                tracing::warn!(err = format!("{err:#}"), "weather unavailable");
                None
            }
        },
        _ => None,
    };
    Ok(Json(json!({ "timezone": camera.timezone, "weather": weather })).into_response())
}

pub async fn get_location(
    State(state): State<AppState>,
    auth: AuthSession,
    Path(camera_id): Path<i64>,
) -> Result<Response, AppError> {
    if let Err(denied) = require_admin(&auth).await {
        return Ok(denied);
    }
    let Some(c) = sqlx::query!("SELECT timezone, latitude, longitude FROM camera WHERE id = ?", camera_id)
        .fetch_optional(&state.db)
        .await?
    else {
        return Ok((StatusCode::NOT_FOUND, Json(json!({ "error": "no such camera" }))).into_response());
    };
    Ok(Json(json!({ "latitude": c.latitude, "longitude": c.longitude, "timezone": c.timezone })).into_response())
}

#[derive(Deserialize)]
pub struct LocationRequest {
    latitude: Option<f64>,
    longitude: Option<f64>,
}

pub async fn set_location(
    State(state): State<AppState>,
    auth: AuthSession,
    session: Session,
    Path(camera_id): Path<i64>,
    Json(req): Json<LocationRequest>,
) -> Result<Response, AppError> {
    let admin = match require_stepped_up_admin(&auth, &session, &state.db).await {
        Ok(a) => a,
        Err(denied) => return Ok(denied),
    };
    let bad = |m: &str| Ok((StatusCode::BAD_REQUEST, Json(json!({ "error": m }))).into_response());
    let (lat, lon) = match (req.latitude, req.longitude) {
        (None, None) => (None, None),
        (Some(lat), Some(lon)) if (-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon) => {
            // ~1 m is plenty; don't store spurious precision.
            (Some((lat * 1e5).round() / 1e5), Some((lon * 1e5).round() / 1e5))
        }
        (Some(_), Some(_)) => return bad("Latitude must be between -90 and 90, and longitude between -180 and 180."),
        _ => return bad("Give both latitude and longitude, or neither."),
    };
    let exists = sqlx::query_scalar!(r#"SELECT 1 AS "one!" FROM camera WHERE id = ?"#, camera_id).fetch_optional(&state.db).await?;
    if exists.is_none() {
        return Ok((StatusCode::NOT_FOUND, Json(json!({ "error": "no such camera" }))).into_response());
    }
    // The time zone follows the location (when Open-Meteo can tell us).
    let timezone = match (lat, lon) {
        (Some(lat), Some(lon)) => match state.weather.current(lat, lon).await {
            Ok(c) if jiff::tz::TimeZone::get(&c.timezone).is_ok() => Some(c.timezone),
            Ok(_) => None,
            Err(err) => {
                tracing::warn!(err = format!("{err:#}"), "couldn't look up the time zone; keeping the current one");
                None
            }
        },
        _ => None,
    };
    sqlx::query!(
        "UPDATE camera SET latitude = ?, longitude = ?, timezone = COALESCE(?, timezone) WHERE id = ?",
        lat,
        lon,
        timezone,
        camera_id
    )
    .execute(&state.db)
    .await?;
    audit(&state.db, Some(admin.id), "camera.location", Some(&camera_id.to_string())).await?;
    let tz = sqlx::query_scalar!("SELECT timezone FROM camera WHERE id = ?", camera_id).fetch_one(&state.db).await?;
    Ok(Json(json!({ "latitude": lat, "longitude": lon, "timezone": tz })).into_response())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use axum::{Router, routing::get};
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A stand-in Open-Meteo that counts requests and can be switched off.
    pub(crate) async fn fake_open_meteo() -> (String, Arc<AtomicUsize>, Arc<std::sync::atomic::AtomicBool>) {
        let hits = Arc::new(AtomicUsize::new(0));
        let down = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (h, d) = (hits.clone(), down.clone());
        let app = Router::new().route(
            "/v1/forecast",
            get(move |q: axum::extract::RawQuery| {
                let (h, d) = (h.clone(), d.clone());
                async move {
                    h.fetch_add(1, Ordering::SeqCst);
                    if d.load(Ordering::SeqCst) {
                        return (StatusCode::SERVICE_UNAVAILABLE, String::new());
                    }
                    let q = q.0.unwrap_or_default();
                    assert!(q.contains("latitude=40.79&longitude=-73.97"), "rounded to 2 decimals: {q}");
                    (StatusCode::OK, r#"{"timezone":"America/New_York","current":{"temperature_2m":4.5,"weather_code":61,"is_day":0}}"#.into())
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (format!("http://{addr}"), hits, down)
    }

    #[test]
    fn the_suns_altitude_matches_known_values() {
        let (lat, lon) = (40.78, -73.97); // Central Park
        let at = |s: &str| s.parse::<jiff::Timestamp>().unwrap();
        // Summer solstice, solar noon: 90 - 40.78 + 23.44 ≈ 72.7°.
        let noon = sun_altitude(lat, lon, at("2026-06-21T16:57:00Z"));
        assert!((noon - 72.7).abs() < 1.0, "{noon}");
        // Sunrise on Dec 12 is about 7:13 AM EST: the sun near the horizon.
        let rise = sun_altitude(lat, lon, at("2026-12-12T12:13:00Z"));
        assert!(rise.abs() < 1.5, "{rise}");
        // 3 AM and noon in December.
        assert!(sun_altitude(lat, lon, at("2026-12-12T08:00:00Z")) < -40.0);
        assert!(sun_altitude(lat, lon, at("2026-12-12T17:00:00Z")) > 20.0);
    }

    #[test]
    fn darkness_uses_the_sun_or_falls_back_to_night_hours() {
        let at = |s: &str| s.parse::<jiff::Timestamp>().unwrap();
        let ny = "America/New_York";
        // With a location: 5:36 AM EST in December is dark; 7:30 AM is not
        // (civil dawn); 4:45 PM (just after sunset) isn't yet; 5:30 PM is.
        let here = (Some(40.78), Some(-73.97));
        assert!(dark_at(here.0, here.1, ny, at("2026-12-12T10:36:00Z")));
        assert!(!dark_at(here.0, here.1, ny, at("2026-12-12T12:30:00Z")));
        assert!(!dark_at(here.0, here.1, ny, at("2026-12-12T21:45:00Z")));
        assert!(dark_at(here.0, here.1, ny, at("2026-12-12T22:30:00Z")));
        // Without one: 7 PM – 6 AM local.
        assert!(dark_at(None, None, ny, at("2026-12-12T10:36:00Z")), "5:36 AM");
        assert!(!dark_at(None, None, ny, at("2026-12-12T17:00:00Z")), "noon");
        assert!(dark_at(None, None, ny, at("2026-12-13T00:30:00Z")), "7:30 PM");
    }

    #[tokio::test]
    async fn readings_are_cached_and_survive_a_short_outage() {
        let (url, hits, down) = fake_open_meteo().await;
        let weather = Weather::new(&url).unwrap();
        let c = weather.current(40.78858, -73.9661).await.unwrap();
        assert_eq!(c, Current { temperature_c: 4.5, weather_code: 61, is_day: false, timezone: "America/New_York".into() });
        weather.current(40.7889, -73.9701).await.unwrap(); // same ~1 km square
        assert_eq!(hits.load(Ordering::SeqCst), 1, "served from the cache");

        // Expire the cache entry; with Open-Meteo down, the older reading is used.
        down.store(true, Ordering::SeqCst);
        for (at, _) in weather.cache.lock().unwrap().values_mut() {
            *at -= FRESH_FOR;
        }
        assert_eq!(weather.current(40.79, -73.97).await.unwrap().temperature_c, 4.5);
        assert_eq!(hits.load(Ordering::SeqCst), 2);
        // Too old (over an hour) and still down: no weather.
        for (at, _) in weather.cache.lock().unwrap().values_mut() {
            *at -= STALE_OK_FOR;
        }
        assert!(weather.current(40.79, -73.97).await.is_err());
    }
}
