//! Alerts for new visits.
//!
//! When the relay reports that Frigate first detected an animal during a
//! visit, everyone who turned alerts on for that camera hears about it — by email and/or push — at most once per
//! rolling 24 hours. Visits during the quiet period are counted
//! (`held_back`) and mentioned in the next alert ("…and 3 more since your
//! last alert"). Links carry no secrets; opening one requires signing in.

use jiff::Timestamp;
use sqlx::SqlitePool;

use crate::{email::Email, routes::AppState};

/// What one person should be told about a new visit.
#[derive(Debug, PartialEq)]
pub struct Alert {
    pub user_id: i64,
    pub email: Option<String>,
    pub push: bool,
    /// Visits held back since this person's last alert.
    pub held_back: i64,
}

/// Decide who gets an alert for a new visit on `camera_id`, recording it:
/// those due get `last_alert_at = now`; everyone else's `held_back` grows.
pub async fn decide(db: &SqlitePool, camera_id: i64) -> sqlx::Result<Vec<Alert>> {
    let mut tx = db.begin().await?;
    let prefs = sqlx::query!(
        r#"SELECT p.user_id AS "user_id!", u.email, p.email_enabled_at, p.push_enabled_at, p.held_back,
                  (p.last_alert_at IS NULL
                   OR p.last_alert_at <= strftime('%Y-%m-%dT%H:%M:%fZ', 'now', '-24 hours')) AS "due!: bool"
           FROM alert_pref p JOIN app_user u ON u.id = p.user_id
           WHERE p.camera_id = ? AND u.deactivated_at IS NULL
             AND (p.email_enabled_at IS NOT NULL OR p.push_enabled_at IS NOT NULL)"#,
        camera_id
    )
    .fetch_all(&mut *tx)
    .await?;
    let mut alerts = vec![];
    for p in prefs {
        if p.due {
            sqlx::query!(
                "UPDATE alert_pref SET last_alert_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), held_back = 0
                 WHERE user_id = ? AND camera_id = ?",
                p.user_id,
                camera_id
            )
            .execute(&mut *tx)
            .await?;
            alerts.push(Alert {
                user_id: p.user_id,
                email: p.email_enabled_at.is_some().then_some(p.email),
                push: p.push_enabled_at.is_some(),
                held_back: p.held_back,
            });
        } else {
            sqlx::query!(
                "UPDATE alert_pref SET held_back = held_back + 1 WHERE user_id = ? AND camera_id = ?",
                p.user_id,
                camera_id
            )
            .execute(&mut *tx)
            .await?;
        }
    }
    tx.commit().await?;
    Ok(alerts)
}

/// "Owl box — Sun 9:42 PM", in the camera's own time zone.
pub fn headline(camera: &str, timezone: &str, started_at: &str) -> String {
    let when = started_at
        .parse::<Timestamp>()
        .ok()
        .and_then(|t| t.in_tz(timezone).ok())
        .map(|z| z.strftime("%a %-I:%M %p").to_string())
        .unwrap_or_else(|| started_at.to_owned());
    format!("{camera} — {when}")
}

fn more(held_back: i64) -> String {
    match held_back {
        0 => String::new(),
        1 => " …and 1 more visit since your last alert.".into(),
        n => format!(" …and {n} more visits since your last alert."),
    }
}

/// Why a visit alerts.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Reason {
    /// Frigate detected an animal.
    Detected,
    /// Strong motion while it was dark at the camera (the owl in the
    /// entrance hole, which the detector often doesn't recognize).
    NightMotion,
}

/// A visit looks like an animal: send whatever alerts are due. (Motion by
/// day never alerts.) Failures are logged, never returned (the visit itself
/// is already recorded).
pub async fn visit_alert(state: &AppState, camera_id: i64, visit_id: i64, reason: Reason) {
    if let Err(err) = send_for_visit(state, camera_id, visit_id, reason).await {
        tracing::error!(err = format!("{err:#}"), visit_id, "sending alerts failed");
    }
}

async fn send_for_visit(state: &AppState, camera_id: i64, visit_id: i64, reason: Reason) -> anyhow::Result<()> {
    let alerts = decide(&state.db, camera_id).await?;
    if alerts.is_empty() {
        return Ok(());
    }
    let visit = sqlx::query!(
        "SELECT c.name, c.timezone, v.started_at FROM visit v JOIN camera c ON c.id = v.camera_id WHERE v.id = ?",
        visit_id
    )
    .fetch_one(&state.db)
    .await?;
    let title = format!("🦉 Activity at {}", headline(&visit.name, &visit.timezone, &visit.started_at));
    let link = format!("{}/#visit-{visit_id}", state.public_url);
    for alert in alerts {
        let what = match reason {
            Reason::Detected => "An animal was spotted in the nest box.",
            Reason::NightMotion => "Something moved in the nest box after dark.",
        };
        let body = format!("{what}{}", more(alert.held_back));
        if let Some(to) = &alert.email {
            let email = Email {
                to: to.clone(),
                subject: title.clone(),
                body: format!(
                    "{body}\n\nSee it: {link}\n\n(You get at most one alert a day per camera. \
                     Change or turn off alerts on your Profile page: {}/profile)\n",
                    state.public_url
                ),
            };
            if let Err(err) = state.mailer.send(email).await {
                tracing::error!(err = format!("{err:#}"), user_id = alert.user_id, "alert email failed");
            }
        }
        if alert.push {
            crate::push::send_to_user(state, alert.user_id, &title, &body, &link).await;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headline_uses_the_cameras_time_zone() {
        // 02:42 UTC on Monday is 9:42 PM Sunday in New York (EST).
        assert_eq!(headline("Owl box", "America/New_York", "2026-11-30T02:42:00.000Z"), "Owl box — Sun 9:42 PM");
        // Unknown zones fall back to the raw timestamp rather than failing.
        assert!(headline("Owl box", "Not/AZone", "2026-11-30T02:42:00.000Z").contains("2026-11-30T02:42"));
    }

    #[test]
    fn held_back_visits_are_mentioned() {
        assert_eq!(more(0), "");
        assert_eq!(more(1), " …and 1 more visit since your last alert.");
        assert_eq!(more(3), " …and 3 more visits since your last alert.");
    }
}
