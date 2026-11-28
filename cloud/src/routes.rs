//! HTTP routes and the middleware around them.
//!
//! Layout:
//!   /healthz      liveness + database check (for Heroku and monitoring)
//!   /api/...      JSON API used by the Svelte front end (added in later steps)
//!   everything else: the built Svelte app; unknown paths get index.html so
//!                    the front end's own router can handle them.

use axum::{
    Json, Router,
    extract::State,
    http::{HeaderName, HeaderValue, StatusCode, header},
    routing::get,
};
use serde_json::json;
use sqlx::PgPool;
use tower_http::{
    compression::CompressionLayer,
    services::{ServeDir, ServeFile},
    set_header::SetResponseHeaderLayer,
    trace::TraceLayer,
};

use crate::config::Config;

/// Shared state handed to every request handler. Cloning is cheap: PgPool is
/// a reference-counted handle to the same pool.
#[derive(Clone)]
pub struct AppState {
    pub db: PgPool,
}

pub fn router(state: AppState, config: &Config) -> Router {
    let index = format!("{}/index.html", config.web_dir);
    let spa = ServeDir::new(&config.web_dir).fallback(ServeFile::new(index));

    let api = Router::new().fallback(api_not_found);

    let mut app = Router::new()
        .route("/healthz", get(healthz))
        .nest("/api", api)
        .fallback_service(spa)
        .with_state(state)
        .layer(CompressionLayer::new())
        .layer(TraceLayer::new_for_http());

    for (name, value) in security_headers() {
        app = app.layer(SetResponseHeaderLayer::if_not_present(name, value));
    }
    if config.production {
        // Tell browsers to only ever use HTTPS for this site (one year).
        app = app.layer(SetResponseHeaderLayer::if_not_present(
            header::STRICT_TRANSPORT_SECURITY,
            HeaderValue::from_static("max-age=31536000; includeSubDomains"),
        ));
    }
    app
}

/// Headers sent on every response. Script/style rules live in the page's own
/// CSP <meta> tag, which SvelteKit generates with hashes of its inline
/// scripts; this header adds what a <meta> tag can't express.
fn security_headers() -> [(HeaderName, HeaderValue); 4] {
    [
        (
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static("frame-ancestors 'none'; base-uri 'self'; object-src 'none'; form-action 'self'"),
        ),
        (header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff")),
        (header::REFERRER_POLICY, HeaderValue::from_static("same-origin")),
        (
            HeaderName::from_static("permissions-policy"),
            HeaderValue::from_static("camera=(), microphone=(), geolocation=()"),
        ),
    ]
}

/// GET /healthz: 200 if the app and its database are up, 503 otherwise.
async fn healthz(State(state): State<AppState>) -> (StatusCode, Json<serde_json::Value>) {
    match sqlx::query("SELECT 1").execute(&state.db).await {
        Ok(_) => (StatusCode::OK, Json(json!({ "status": "ok" }))),
        Err(err) => {
            tracing::error!(%err, "health check: database unreachable");
            (StatusCode::SERVICE_UNAVAILABLE, Json(json!({ "status": "database unavailable" })))
        }
    }
}

/// Unknown /api/... paths get a JSON 404 rather than the Svelte app's page.
async fn api_not_found() -> (StatusCode, Json<serde_json::Value>) {
    (StatusCode::NOT_FOUND, Json(json!({ "error": "not found" })))
}

// Tests run with `cargo test`. Each `#[sqlx::test]` gets its own freshly
// created and migrated database (from DATABASE_URL's server), dropped after.
#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use tower::ServiceExt; // for `oneshot`: send one request to the router

    fn test_config() -> Config {
        Config {
            database_url: String::new(),
            port: 0,
            db_max_connections: 1,
            web_dir: "web/build".into(),
            production: false,
        }
    }

    async fn get(app: Router, path: &str) -> (StatusCode, axum::http::HeaderMap, String) {
        let res = app.oneshot(Request::get(path).body(Body::empty()).unwrap()).await.unwrap();
        let (parts, body) = res.into_parts();
        let bytes = body.collect().await.unwrap().to_bytes();
        (parts.status, parts.headers, String::from_utf8_lossy(&bytes).into_owned())
    }

    #[sqlx::test]
    async fn healthz_reports_ok_with_database(db: PgPool) {
        let app = router(AppState { db }, &test_config());
        let (status, _, body) = get(app, "/healthz").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, r#"{"status":"ok"}"#);
    }

    #[sqlx::test]
    async fn unknown_api_path_is_json_404(db: PgPool) {
        let app = router(AppState { db }, &test_config());
        let (status, _, body) = get(app, "/api/does-not-exist").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(body, r#"{"error":"not found"}"#);
    }

    #[sqlx::test]
    async fn security_headers_on_every_response(db: PgPool) {
        let app = router(AppState { db }, &test_config());
        let (_, headers, _) = get(app, "/healthz").await;
        let csp = headers[header::CONTENT_SECURITY_POLICY].to_str().unwrap();
        assert!(csp.contains("frame-ancestors 'none'"), "CSP was {csp}");
        assert_eq!(headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
        // HSTS only in production.
        assert!(!headers.contains_key(header::STRICT_TRANSPORT_SECURITY));
    }

    #[sqlx::test]
    async fn hsts_in_production(db: PgPool) {
        let config = Config { production: true, ..test_config() };
        let app = router(AppState { db }, &config);
        let (_, headers, _) = get(app, "/healthz").await;
        assert!(headers.contains_key(header::STRICT_TRANSPORT_SECURITY));
    }
}
