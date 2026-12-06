//! Pinning media, and the admin view of storage.
//!
//!   POST /api/media/{id}/pin     keep this clip/still forever   (signed in)
//!   POST /api/media/{id}/unpin   let it age out again            (signed in)
//!   GET  /api/admin/storage      used / pinned / budget bytes    (admin)
//!   POST /api/admin/storage      {budget_gb} — change the budget (admin + step-up)

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::json;
use tower_sessions::Session;

use crate::{
    auth::{AppError, AuthSession, audit, require_admin},
    passkeys::require_stepped_up_admin,
    retention,
    routes::AppState,
};

pub async fn pin(State(state): State<AppState>, auth: AuthSession, Path(id): Path<i64>) -> Result<Response, AppError> {
    set_pinned(state, auth, id, true).await
}

pub async fn unpin(State(state): State<AppState>, auth: AuthSession, Path(id): Path<i64>) -> Result<Response, AppError> {
    set_pinned(state, auth, id, false).await
}

async fn set_pinned(state: AppState, auth: AuthSession, id: i64, pinned: bool) -> Result<Response, AppError> {
    let Some(user) = auth.user().await else {
        return Ok((StatusCode::UNAUTHORIZED, Json(json!({ "error": "not signed in" }))).into_response());
    };
    let changed = if pinned {
        sqlx::query!(
            "UPDATE media SET pinned_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), pinned_by_user_id = ?
             WHERE id = ? AND pinned_at IS NULL",
            user.id,
            id
        )
        .execute(&state.db)
        .await?
    } else {
        sqlx::query!("UPDATE media SET pinned_at = NULL, pinned_by_user_id = NULL WHERE id = ? AND pinned_at IS NOT NULL", id)
            .execute(&state.db)
            .await?
    }
    .rows_affected();
    let exists = sqlx::query_scalar!(r#"SELECT 1 AS "one!" FROM media WHERE id = ?"#, id).fetch_optional(&state.db).await?;
    if exists.is_none() {
        return Ok((StatusCode::NOT_FOUND, Json(json!({ "error": "no such clip or still" }))).into_response());
    }
    if changed == 1 {
        let action = if pinned { "media.pin" } else { "media.unpin" };
        audit(&state.db, Some(user.id), action, Some(&id.to_string())).await?;
    }
    Ok(Json(json!({ "pinned": pinned })).into_response())
}

pub async fn storage_status(State(state): State<AppState>, auth: AuthSession) -> Result<Response, AppError> {
    if let Err(denied) = require_admin(&auth).await {
        return Ok(denied);
    }
    Ok(Json(retention::usage(&state.db).await?).into_response())
}

#[derive(Deserialize)]
pub struct BudgetRequest {
    budget_gb: f64,
}

pub async fn set_budget(
    State(state): State<AppState>,
    auth: AuthSession,
    session: Session,
    Json(req): Json<BudgetRequest>,
) -> Result<Response, AppError> {
    let admin = match require_stepped_up_admin(&auth, &session, &state.db).await {
        Ok(admin) => admin,
        Err(denied) => return Ok(denied),
    };
    if !(1.0..=1000.0).contains(&req.budget_gb) {
        return Ok((StatusCode::BAD_REQUEST, Json(json!({ "error": "The budget must be between 1 and 1000 GB." }))).into_response());
    }
    let bytes = (req.budget_gb * 1e9) as i64;
    retention::set_budget(&state.db, bytes).await?;
    audit(&state.db, Some(admin.id), "storage.budget", Some(&format!("{} GB", req.budget_gb))).await?;
    // Apply a lower budget right away rather than at the next hourly pass.
    if let Some(storage) = &state.storage {
        retention::enforce(&state.db, storage).await?;
    }
    Ok(Json(retention::usage(&state.db).await?).into_response())
}

/// POST /api/admin/visits/{id}/delete — remove a visit (e.g. a false alarm)
/// and its clips, stills and share links. Admins with the passkey check;
/// refused while anything in it is pinned.
pub async fn delete_visit(
    State(state): State<AppState>,
    auth: AuthSession,
    session: Session,
    Path(id): Path<i64>,
) -> Result<Response, AppError> {
    let admin = match require_stepped_up_admin(&auth, &session, &state.db).await {
        Ok(admin) => admin,
        Err(denied) => return Ok(denied),
    };
    Ok(match retention::delete_visit(&state.db, state.storage.as_ref(), id, Some(admin.id)).await? {
        retention::Deleted::Yes => StatusCode::NO_CONTENT.into_response(),
        retention::Deleted::Pinned => (
            StatusCode::CONFLICT,
            Json(json!({ "error": "Something in this visit is pinned. Unpin it first, then delete the visit." })),
        )
            .into_response(),
        retention::Deleted::NotFound => (StatusCode::NOT_FOUND, Json(json!({ "error": "That visit is already gone." }))).into_response(),
    })
}

