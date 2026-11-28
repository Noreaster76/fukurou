//! Configuration, read once at startup from environment variables.
//! Locally these come from cloud/.env (see .env.example); on Heroku from
//! config vars.

use anyhow::{Context, bail};

pub struct Config {
    /// Postgres connection string. Heroku Postgres sets this automatically.
    pub database_url: String,
    /// Port to listen on. Heroku assigns one via PORT.
    pub port: u16,
    pub db_max_connections: u32,
    /// Directory holding the built SvelteKit app (web/build).
    pub web_dir: String,
    /// True in production: enables HSTS and other HTTPS-only behavior.
    pub production: bool,
}

impl Config {
    pub fn from_env() -> anyhow::Result<Self> {
        // Load cloud/.env if present (local development only; never required).
        load_dotenv(".env");

        let database_url = std::env::var("DATABASE_URL").context("DATABASE_URL is not set")?;
        let port = match std::env::var("PORT") {
            Ok(p) => p.parse().context("PORT must be a number")?,
            Err(_) => 3000,
        };
        let production = match std::env::var("APP_ENV").as_deref() {
            Ok("production") => true,
            Ok("development") | Err(_) => false,
            Ok(other) => bail!("APP_ENV must be 'production' or 'development', not {other:?}"),
        };
        Ok(Self {
            database_url,
            port,
            // Heroku's Essential-0 Postgres allows 20 connections.
            db_max_connections: 10,
            web_dir: std::env::var("WEB_DIR").unwrap_or_else(|_| "web/build".into()),
            production,
        })
    }
}

/// Minimal .env loader: KEY=VALUE lines, `#` comments. Variables already set in
/// the real environment win.
fn load_dotenv(path: &str) {
    let Ok(text) = std::fs::read_to_string(path) else { return };
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            let key = key.trim();
            if std::env::var_os(key).is_none() {
                // SAFETY: called at startup, before any other threads exist.
                unsafe { std::env::set_var(key, value.trim()) };
            }
        }
    }
}
