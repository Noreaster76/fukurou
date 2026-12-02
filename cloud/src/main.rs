//! fukurou cloud app: the web portal, sign-in, admin pages and device API.
//!
//! This file wires everything together: read configuration, open the SQLite
//! database (running any pending migrations), build the HTTP router, and serve
//! until asked to stop.

mod about;
mod admin_users;
mod alert_settings;
mod alerts;
mod auth;
mod cli;
mod conditions;
mod config;
mod crypto;
mod device;
mod device_api;
mod email;
mod email_login;
mod health;
mod live;
mod media;
mod passkeys;
mod push;
mod rate_limit;
mod retention;
mod routes;
mod session_store;
mod share;
mod storage;
mod visits;

use std::{str::FromStr, time::Duration};

use anyhow::Context;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use tower_sessions::ExpiredDeletion;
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

    // The database is one SQLite file. WAL mode lets reads proceed during a
    // write (and is what Litestream needs to back it up continuously).
    let options = SqliteConnectOptions::from_str(&config.database_url)
        .context("parsing DATABASE_URL (expected e.g. sqlite://data/fukurou.db)")?
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal)
        .foreign_keys(true)
        .busy_timeout(Duration::from_secs(5));

    // A pool of reusable database connections, shared by all requests.
    let db = SqlitePoolOptions::new()
        .max_connections(config.db_max_connections)
        .connect_with(options)
        .await
        .context("opening the SQLite database (check DATABASE_URL)")?;

    // Apply any migrations in ./migrations that haven't run yet. They are
    // embedded into the binary at compile time, so deploys need no extra files.
    sqlx::migrate!()
        .run(&db)
        .await
        .context("running database migrations")?;

    // `fukurou-cloud <command> …` runs a one-off admin command and exits.
    let args: Vec<String> = std::env::args().skip(1).collect();
    if !args.is_empty() {
        return cli::run(&db, &args).await;
    }

    // Delete expired sessions once an hour, in the background.
    let store = session_store::SqliteSessionStore::new(db.clone());
    tokio::spawn(async move {
        let mut every_hour = tokio::time::interval(Duration::from_secs(3600));
        loop {
            every_hour.tick().await;
            if let Err(err) = store.delete_expired().await {
                tracing::warn!(%err, "deleting expired sessions failed");
            }
        }
    });

    // Keep media within the storage budget: at startup, then hourly.
    if let Some(storage) = config.storage.clone() {
        let db = db.clone();
        tokio::spawn(async move {
            let mut every_hour = tokio::time::interval(Duration::from_secs(3600));
            loop {
                every_hour.tick().await;
                if let Err(err) = retention::enforce(&db, &storage).await {
                    tracing::warn!(err = format!("{err:#}"), "storage budget enforcement failed; will retry");
                }
            }
        });
    }

    let state = routes::AppState::new(db, &config)?;

    // Email admins when a camera stops sending video: check every 5 minutes.
    {
        let state = state.clone();
        tokio::spawn(async move {
            let mut every = tokio::time::interval(Duration::from_secs(300));
            loop {
                every.tick().await;
                if let Err(err) = health::check(&state).await {
                    tracing::warn!(err = format!("{err:#}"), "camera health check failed; will retry");
                }
            }
        });
    }

    let app = routes::router(state, &config);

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
/// Fly.io), so in-flight requests can finish before exiting.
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
