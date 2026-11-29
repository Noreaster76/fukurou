//! Admin passkeys and "step-up" verification.
//!
//! Signing in (Google or emailed code) is enough to *look*. Admin actions —
//! inviting people, changing email settings — additionally need a recent
//! passkey check ("step-up"), valid for 12 hours in that session. An admin
//! with no passkey yet is walked through enrolling one first.
//!
//! WebAuthn in one paragraph: the server sends a random challenge; the
//! person's device (phone, laptop, security key) signs it with a private key
//! that never leaves the device, after a fingerprint/face/PIN check; the
//! server verifies the signature with the public key it stored at
//! enrollment. Passkeys are bound to this site's domain, so they can't be
//! phished.

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::SqlitePool;
use tower_sessions::Session;
use webauthn_rs::prelude::{
    Passkey, PasskeyAuthentication, PasskeyRegistration, PublicKeyCredential, RegisterPublicKeyCredential, Uuid,
};

use crate::{
    auth::{AppError, AuthSession, User, audit, require_admin},
    routes::AppState,
};

/// How long a passkey check keeps admin actions unlocked in a session.
const STEP_UP_SECS: i64 = 12 * 60 * 60;

const REGISTRATION_KEY: &str = "passkey_registration";
const AUTHENTICATION_KEY: &str = "passkey_authentication";
const STEP_UP_KEY: &str = "admin_step_up";

/// Kept in the (server-side) session after a successful passkey check.
#[derive(Serialize, Deserialize)]
struct StepUp {
    user_id: i64,
    until: i64,
}

fn now() -> i64 {
    time::OffsetDateTime::now_utc().unix_timestamp()
}

/// A stable WebAuthn user handle for our user ID (not secret; it just has to
/// be the same every time for the same person).
fn webauthn_user_id(user_id: i64) -> Uuid {
    Uuid::from_u64_pair(0x6675_6b75_726f_7500, user_id as u64)
}

async fn passkeys_of(db: &SqlitePool, user_id: i64) -> anyhow::Result<Vec<(i64, Passkey)>> {
    let rows = sqlx::query!(r#"SELECT id AS "id!", passkey FROM passkey WHERE user_id = ? ORDER BY id"#, user_id)
        .fetch_all(db)
        .await?;
    rows.into_iter().map(|r| Ok((r.id, serde_json::from_str(&r.passkey)?))).collect()
}

async fn passkey_count(db: &SqlitePool, user_id: i64) -> sqlx::Result<i64> {
    sqlx::query_scalar!("SELECT count(*) FROM passkey WHERE user_id = ?", user_id).fetch_one(db).await
}

pub(crate) async fn grant_step_up(session: &Session, user_id: i64) -> Result<(), AppError> {
    session.insert(STEP_UP_KEY, StepUp { user_id, until: now() + STEP_UP_SECS }).await?;
    Ok(())
}

/// When this session's step-up expires (unix seconds), if it's still valid.
async fn step_up_until(session: &Session, user_id: i64) -> Result<Option<i64>, AppError> {
    let step_up: Option<StepUp> = session.get(STEP_UP_KEY).await?;
    Ok(step_up.filter(|s| s.user_id == user_id && s.until > now()).map(|s| s.until))
}

/// Why an admin action was refused: "verify" (check a passkey) or "enroll"
/// (add one first). The front end runs the right flow and retries.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum StepUpNeeded {
    Verify,
    Enroll,
}

/// The signed-in admin, if they have a valid step-up in this session.
/// Otherwise `Err(Ok(needed))` for "step up first", or `Err(Err(response))`
/// when they aren't a signed-in admin at all.
pub async fn stepped_up_admin(
    auth: &AuthSession,
    session: &Session,
    db: &SqlitePool,
) -> Result<User, Result<StepUpNeeded, Response>> {
    let admin = require_admin(auth).await.map_err(Err)?;
    let fail = |e: AppError| Err(e.into_response());
    if step_up_until(session, admin.id).await.map_err(fail)?.is_some() {
        return Ok(admin);
    }
    let count = passkey_count(db, admin.id).await.map_err(|e| fail(e.into()))?;
    Err(Ok(if count == 0 { StepUpNeeded::Enroll } else { StepUpNeeded::Verify }))
}

/// For JSON API handlers: the stepped-up admin, or the 401/403 to return.
pub async fn require_stepped_up_admin(auth: &AuthSession, session: &Session, db: &SqlitePool) -> Result<User, Response> {
    stepped_up_admin(auth, session, db).await.map_err(|e| match e {
        Ok(needed) => {
            (StatusCode::FORBIDDEN, Json(json!({ "error": "step-up required", "step_up": needed }))).into_response()
        }
        Err(response) => response,
    })
}

// ---------------------------------------------------------------------------
// Listing and deleting
// ---------------------------------------------------------------------------

/// GET /api/admin/passkeys — my passkeys, and whether admin actions are
/// currently unlocked.
pub async fn list(State(state): State<AppState>, auth: AuthSession, session: Session) -> Result<Response, AppError> {
    let admin = match require_admin(&auth).await {
        Ok(admin) => admin,
        Err(denied) => return Ok(denied),
    };
    let passkeys = sqlx::query!(
        r#"SELECT id AS "id!", name, created_at, last_used_at FROM passkey WHERE user_id = ? ORDER BY id"#,
        admin.id
    )
    .fetch_all(&state.db)
    .await?;
    let passkeys: Vec<_> = passkeys
        .into_iter()
        .map(|p| json!({ "id": p.id, "name": p.name, "created_at": p.created_at, "last_used_at": p.last_used_at }))
        .collect();
    Ok(Json(json!({ "passkeys": passkeys, "step_up_until": step_up_until(&session, admin.id).await? })).into_response())
}

/// DELETE /api/admin/passkeys/{id} — remove one of my passkeys (needs step-up).
pub async fn delete(
    State(state): State<AppState>,
    auth: AuthSession,
    session: Session,
    Path(id): Path<i64>,
) -> Result<Response, AppError> {
    let admin = match require_stepped_up_admin(&auth, &session, &state.db).await {
        Ok(admin) => admin,
        Err(denied) => return Ok(denied),
    };
    let deleted = sqlx::query!("DELETE FROM passkey WHERE id = ? AND user_id = ? RETURNING name", id, admin.id)
        .fetch_optional(&state.db)
        .await?;
    let Some(deleted) = deleted else {
        return Ok((StatusCode::NOT_FOUND, Json(json!({ "error": "no such passkey" }))).into_response());
    };
    audit(&state.db, Some(admin.id), "passkey.delete", Some(&deleted.name)).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

// ---------------------------------------------------------------------------
// Enrolling a passkey
// ---------------------------------------------------------------------------

/// POST /api/admin/passkeys/register/start — begin enrolling a passkey.
/// The first passkey needs only a signed-in admin; adding more needs a
/// step-up (so a stolen session can't quietly add the thief's own passkey).
pub async fn register_start(State(state): State<AppState>, auth: AuthSession, session: Session) -> Result<Response, AppError> {
    let admin = match require_admin(&auth).await {
        Ok(admin) => admin,
        Err(denied) => return Ok(denied),
    };
    // Check permission before touching any stored credentials.
    if passkey_count(&state.db, admin.id).await? > 0 {
        if let Err(denied) = require_stepped_up_admin(&auth, &session, &state.db).await {
            return Ok(denied);
        }
    }
    let existing = passkeys_of(&state.db, admin.id).await?;
    // Don't let the same authenticator enroll twice.
    let exclude = existing.iter().map(|(_, p)| p.cred_id().clone()).collect();
    let display_name = admin.name.as_deref().unwrap_or(&admin.email);
    let (challenge, registration) =
        state.webauthn.start_passkey_registration(webauthn_user_id(admin.id), &admin.email, display_name, Some(exclude))?;
    session.insert(REGISTRATION_KEY, (admin.id, registration)).await?;
    Ok(Json(challenge).into_response())
}

#[derive(Deserialize)]
pub struct RegisterFinish {
    credential: RegisterPublicKeyCredential,
    name: Option<String>,
}

/// POST /api/admin/passkeys/register/finish — verify and store the new
/// passkey. Enrolling counts as a step-up.
pub async fn register_finish(
    State(state): State<AppState>,
    auth: AuthSession,
    session: Session,
    Json(req): Json<RegisterFinish>,
) -> Result<Response, AppError> {
    let admin = match require_admin(&auth).await {
        Ok(admin) => admin,
        Err(denied) => return Ok(denied),
    };
    let pending: Option<(i64, PasskeyRegistration)> = session.remove(REGISTRATION_KEY).await?;
    let Some((user_id, registration)) = pending.filter(|(user_id, _)| *user_id == admin.id) else {
        return Ok(bad_request("No passkey enrollment in progress. Please start again."));
    };
    let passkey = match state.webauthn.finish_passkey_registration(&req.credential, &registration) {
        Ok(p) => p,
        Err(err) => {
            tracing::warn!(%err, user_id, "passkey enrollment failed");
            return Ok(bad_request("That passkey couldn’t be verified. Please try again."));
        }
    };
    let name = req.name.as_deref().map(str::trim).filter(|n| !n.is_empty()).unwrap_or("Passkey");
    let name: String = name.chars().take(60).collect();
    let credential_id = credential_key(&passkey)?;
    let stored = serde_json::to_string(&passkey)?;
    sqlx::query!(
        "INSERT INTO passkey (user_id, credential_id, passkey, name) VALUES (?, ?, ?, ?)",
        user_id,
        credential_id,
        stored,
        name,
    )
    .execute(&state.db)
    .await?;
    audit(&state.db, Some(user_id), "passkey.register", Some(&name)).await?;
    grant_step_up(&session, user_id).await?;
    tracing::info!(user_id, "passkey enrolled");
    Ok((StatusCode::CREATED, Json(json!({ "status": "enrolled", "name": name }))).into_response())
}

// ---------------------------------------------------------------------------
// Step-up: checking a passkey
// ---------------------------------------------------------------------------

/// POST /api/admin/step-up/start — challenge for one of my passkeys.
pub async fn step_up_start(State(state): State<AppState>, auth: AuthSession, session: Session) -> Result<Response, AppError> {
    let admin = match require_admin(&auth).await {
        Ok(admin) => admin,
        Err(denied) => return Ok(denied),
    };
    let passkeys: Vec<Passkey> = passkeys_of(&state.db, admin.id).await?.into_iter().map(|(_, p)| p).collect();
    if passkeys.is_empty() {
        return Ok((StatusCode::CONFLICT, Json(json!({ "error": "no passkey enrolled", "step_up": StepUpNeeded::Enroll })))
            .into_response());
    }
    let (challenge, authentication) = state.webauthn.start_passkey_authentication(&passkeys)?;
    session.insert(AUTHENTICATION_KEY, (admin.id, authentication)).await?;
    Ok(Json(challenge).into_response())
}

#[derive(Deserialize)]
pub struct StepUpFinish {
    credential: PublicKeyCredential,
}

/// POST /api/admin/step-up/finish — verify the passkey's signature; unlock
/// admin actions in this session for 12 hours.
pub async fn step_up_finish(
    State(state): State<AppState>,
    auth: AuthSession,
    session: Session,
    Json(req): Json<StepUpFinish>,
) -> Result<Response, AppError> {
    let admin = match require_admin(&auth).await {
        Ok(admin) => admin,
        Err(denied) => return Ok(denied),
    };
    let pending: Option<(i64, PasskeyAuthentication)> = session.remove(AUTHENTICATION_KEY).await?;
    let Some((user_id, authentication)) = pending.filter(|(user_id, _)| *user_id == admin.id) else {
        return Ok(bad_request("No passkey check in progress. Please start again."));
    };
    let result = match state.webauthn.finish_passkey_authentication(&req.credential, &authentication) {
        Ok(r) => r,
        Err(err) => {
            tracing::warn!(%err, user_id, "passkey check failed");
            return Ok(bad_request("That passkey couldn’t be verified. Please try again."));
        }
    };
    // Record use, and the authenticator's updated signature counter (which
    // helps detect cloned authenticators).
    for (id, mut passkey) in passkeys_of(&state.db, user_id).await? {
        if let Some(changed) = passkey.update_credential(&result) {
            let stored = changed.then(|| serde_json::to_string(&passkey)).transpose()?;
            sqlx::query!(
                "UPDATE passkey SET last_used_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now'),
                   passkey = COALESCE(?, passkey) WHERE id = ?",
                stored,
                id,
            )
            .execute(&state.db)
            .await?;
        }
    }
    grant_step_up(&session, user_id).await?;
    Ok(Json(json!({ "status": "verified", "until": now() + STEP_UP_SECS })).into_response())
}

/// The passkey's credential ID as text (for the UNIQUE column).
fn credential_key(passkey: &Passkey) -> anyhow::Result<String> {
    Ok(serde_json::to_string(passkey.cred_id())?.trim_matches('"').to_owned())
}

fn bad_request(message: &str) -> Response {
    (StatusCode::BAD_REQUEST, Json(json!({ "error": message }))).into_response()
}
/// For the `reset-passkeys` admin command: remove all of a user's passkeys.
pub async fn reset_for_email(db: &SqlitePool, email: &str) -> anyhow::Result<u64> {
    let email = email.trim().to_lowercase();
    let deleted = sqlx::query!(
        "DELETE FROM passkey WHERE user_id IN (SELECT id FROM app_user WHERE lower(email) = ?)",
        email
    )
    .execute(db)
    .await?
    .rows_affected();
    Ok(deleted)
}
