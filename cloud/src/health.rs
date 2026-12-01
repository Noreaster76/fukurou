//! Is the camera working? The Pi's relay checks in every minute
//! (`POST /api/device/heartbeat {streaming}`), saying whether Frigate is
//! receiving video. Signed-in people see the status on the Visits page
//! (`GET /api/cameras`); admins are emailed when a camera has had no video
//! for an hour — at most once per outage, and at most once a day, so a
//! camera that keeps dropping out can't flood anyone's inbox.

use axum::{
    Json,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use jiff::Timestamp;
use serde::Deserialize;
use serde_json::json;

use crate::{
    auth::{AppError, AuthSession},
    email::Email,
    routes::AppState,
};

/// No video for this long counts as an outage worth an email.
const OUTAGE_MINUTES: i64 = 60;
/// The Pi itself counts as unreachable after this long without a check-in.
const PI_SILENT_MINUTES: i64 = 10;
/// At most one outage email per this many hours.
const EMAIL_EVERY_HOURS: i64 = 24;

#[derive(Deserialize)]
pub struct HeartbeatRequest {
    streaming: bool,
}

pub async fn heartbeat(State(state): State<AppState>, headers: HeaderMap, Json(req): Json<HeartbeatRequest>) -> Result<Response, AppError> {
    let device = match crate::device::authenticate(&state.db, &headers).await {
        Ok(d) => d,
        Err(denied) => return Ok(denied),
    };
    sqlx::query!(
        "UPDATE camera SET checked_in_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now'),
                           streaming_at = CASE WHEN ? THEN strftime('%Y-%m-%dT%H:%M:%fZ', 'now') ELSE streaming_at END
         WHERE id = ?",
        req.streaming,
        device.camera_id
    )
    .execute(&state.db)
    .await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// GET /api/cameras — each camera's health, plus the server's clock (so
/// "3 minutes ago" doesn't depend on the viewer's clock being right).
pub async fn list(State(state): State<AppState>, auth: AuthSession) -> Result<Response, AppError> {
    if auth.user().await.is_none() {
        return Ok((StatusCode::UNAUTHORIZED, Json(json!({ "error": "not signed in" }))).into_response());
    }
    let cameras = sqlx::query!(
        r#"SELECT id AS "id!", name, checked_in_at, streaming_at, about_markdown != '' OR latitude IS NOT NULL OR EXISTS
                  (SELECT 1 FROM camera_photo p WHERE p.camera_id = camera.id) AS "has_about!: bool"
           FROM camera ORDER BY name"#
    )
        .fetch_all(&state.db)
        .await?;
    let cameras: Vec<_> = cameras
        .into_iter()
        .map(|c| {
            json!({ "id": c.id, "name": c.name, "checked_in_at": c.checked_in_at, "streaming_at": c.streaming_at,
                    "has_about": c.has_about })
        })
        .collect();
    Ok(Json(json!({ "cameras": cameras, "now": Timestamp::now().to_string() })).into_response())
}

/// What's wrong with a camera, if anything is worth emailing about now.
#[derive(Debug, PartialEq)]
pub enum Outage {
    /// The Pi (or its network, or the relay) has gone quiet.
    PiSilent { since: Timestamp },
    /// The Pi is fine but Frigate gets no video from the camera.
    NoVideo { since: Timestamp },
}

/// Decide whether to email about a camera. Cameras that have never checked
/// in aren't set up yet, so they're ignored.
pub fn outage_to_report(
    now: Timestamp,
    checked_in: Option<Timestamp>,
    streaming: Option<Timestamp>,
    alerted: Option<Timestamp>,
) -> Option<Outage> {
    let checked_in = checked_in?;
    // Video was last seen at `streaming`; a camera that has checked in but
    // never streamed has been out since its first check-in, at the latest.
    let last_ok = streaming.unwrap_or(checked_in);
    if now.duration_since(last_ok).as_secs() < OUTAGE_MINUTES * 60 {
        return None;
    }
    if let Some(alerted) = alerted {
        // Already emailed about this outage (since video was last seen)…
        if alerted >= last_ok {
            return None;
        }
        // …or about another one recently (it keeps dropping out).
        if now.duration_since(alerted).as_secs() < EMAIL_EVERY_HOURS * 3600 {
            return None;
        }
    }
    if now.duration_since(checked_in).as_secs() >= PI_SILENT_MINUTES * 60 {
        Some(Outage::PiSilent { since: checked_in })
    } else {
        Some(Outage::NoVideo { since: last_ok })
    }
}

/// Check every camera and email admins about new outages. Run every few minutes.
pub async fn check(state: &AppState) -> anyhow::Result<()> {
    let cameras = sqlx::query!(
        r#"SELECT id AS "id!", name, timezone, checked_in_at, streaming_at, offline_alert_at FROM camera"#
    )
    .fetch_all(&state.db)
    .await?;
    let parse = |s: &Option<String>| s.as_deref().and_then(|s| s.parse::<Timestamp>().ok());
    let now = Timestamp::now();
    for c in cameras {
        let Some(outage) =
            outage_to_report(now, parse(&c.checked_in_at), parse(&c.streaming_at), parse(&c.offline_alert_at))
        else {
            continue;
        };
        let local = |t: Timestamp| {
            t.in_tz(&c.timezone).map(|z| z.strftime("%a %-I:%M %p").to_string()).unwrap_or_else(|_| t.to_string())
        };
        let (subject, explanation) = match outage {
            Outage::PiSilent { since } => (
                format!("fukurō: {} — the Pi has gone quiet", c.name),
                format!(
                    "The Raspberry Pi hasn't checked in since {}. It may be off, or its network or \
                     internet connection may be down, so no visits are being recorded.",
                    local(since)
                ),
            ),
            Outage::NoVideo { since } => (
                format!("fukurō: {} — no video from the camera", c.name),
                format!(
                    "The Pi is online, but Frigate hasn't received video from the camera since {}. \
                     The watchdog power-cycles a hung camera automatically; if this persists, check \
                     the camera's power and network.",
                    local(since)
                ),
            ),
        };
        let admins = sqlx::query_scalar!("SELECT email FROM app_user WHERE role = 'admin' AND deactivated_at IS NULL")
            .fetch_all(&state.db)
            .await?;
        for to in admins {
            let email = Email {
                to,
                subject: subject.clone(),
                body: format!(
                    "{explanation}\n\nStatus: {}/\n\n(You'll get one email per outage, and at most one a day.)\n",
                    state.public_url
                ),
            };
            if let Err(err) = state.mailer.send(email).await {
                tracing::error!(err = format!("{err:#}"), camera = c.name, "outage email failed");
            }
        }
        sqlx::query!("UPDATE camera SET offline_alert_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = ?", c.id)
            .execute(&state.db)
            .await?;
        tracing::warn!(camera = c.name, ?outage, "camera outage: admins emailed");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(hhmm: &str) -> Timestamp {
        format!("2026-11-30T{hhmm}:00Z").parse().unwrap()
    }

    #[test]
    fn healthy_or_never_set_up_cameras_are_quiet() {
        assert_eq!(outage_to_report(t("12:00"), Some(t("11:59")), Some(t("11:59")), None), None);
        assert_eq!(outage_to_report(t("12:00"), None, None, None), None, "never checked in: not set up");
        // No video for 59 minutes: not yet.
        assert_eq!(outage_to_report(t("12:00"), Some(t("11:59")), Some(t("11:01")), None), None);
    }

    #[test]
    fn an_hour_without_video_is_reported_once_per_outage() {
        let report = outage_to_report(t("12:00"), Some(t("11:59")), Some(t("11:00")), None);
        assert_eq!(report, Some(Outage::NoVideo { since: t("11:00") }));
        // Emailed at 12:00 → nothing more for the same outage, even a day later.
        assert_eq!(outage_to_report(t("12:05"), Some(t("12:04")), Some(t("11:00")), Some(t("12:00"))), None);
        assert_eq!(
            outage_to_report("2026-12-02T12:00:00Z".parse().unwrap(), Some(t("11:59")), Some(t("11:00")), Some(t("12:00"))),
            None
        );
    }

    #[test]
    fn a_silent_pi_is_told_apart_from_a_camera_without_video() {
        let report = outage_to_report(t("12:00"), Some(t("10:30")), Some(t("10:30")), None);
        assert_eq!(report, Some(Outage::PiSilent { since: t("10:30") }));
    }

    #[test]
    fn a_flapping_camera_emails_at_most_once_a_day() {
        // Emailed at 08:00; video came back at 09:00, then stopped again.
        // At 12:00 it's a new outage, but within 24 h of the last email.
        assert_eq!(outage_to_report(t("12:00"), Some(t("11:59")), Some(t("09:00")), Some(t("08:00"))), None);
        // The next day, a new outage is reported again.
        let next_day: Timestamp = "2026-12-01T09:00:00Z".parse().unwrap();
        let back: Timestamp = "2026-12-01T07:00:00Z".parse().unwrap();
        assert!(outage_to_report(next_day, Some(next_day), Some(back), Some(t("08:00"))).is_some());
    }
}
