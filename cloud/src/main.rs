//! fukurou cloud app: the web portal, sign-in, admin pages and device API.
//!
//! This file wires everything together: read configuration, connect to
//! Postgres (running any pending migrations), build the HTTP router, and serve
//! until asked to stop.

mod config;
mod routes;

use anyhow::Context;
use sqlx::postgres::PgPoolOptions;
use tracing_subscriber::EnvFilter;

/// `#[tokio::main]` turns this async function into a normal `main` that starts
/// Tokio's async runtime and runs it.
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // Logging: controlled by RUST_LOG, e.g. RUST_LOG=debug. Defaults to info.
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();

    let config = config::Config::from_env()?;

    // A pool of reusable database connections, shared by all requests.
    let db = PgPoolOptions::new()
        .max_connections(config.db_max_connections)
        .connect(&config.database_url)
        .await
        .context("connecting to Postgres (check DATABASE_URL)")?;

    // Apply any migrations in ./migrations that haven't run yet. They are
    // embedded into the binary at compile time, so deploys need no extra files.
    sqlx::migrate!()
        .run(&db)
        .await
        .context("running database migrations")?;

    let app = routes::router(routes::AppState { db }, &config);

    let listener = tokio::net::TcpListener::bind(("0.0.0.0", config.port))
        .await
        .with_context(|| format!("binding port {}", config.port))?;
    tracing::info!("listening on http://localhost:{}", config.port);

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    Ok(())
}

/// Resolves when the process is asked to stop (Ctrl-C locally, SIGTERM from
/// Heroku), so in-flight requests can finish before exiting.
async fn shutdown_signal() {
    let ctrl_c = async {
        tokio::signal::ctrl_c().await.ok();
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
    tracing::info!("shutting down");
}
