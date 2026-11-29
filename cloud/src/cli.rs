//! One-off admin commands, run from a terminal rather than a web page, e.g.
//!
//!   fly ssh console -C "/app/docker-entrypoint.sh /app/fukurou-cloud create-admin you@example.com"
//!
//! (Going through the entrypoint runs the command as the `app` user, like the
//! server, so database files never end up owned by root.)

use anyhow::{bail, ensure};
use sqlx::SqlitePool;

pub async fn run(db: &SqlitePool, args: &[String]) -> anyhow::Result<()> {
    match args {
        [cmd, email] if cmd == "create-admin" => {
            println!("{}", create_admin(db, email).await?);
            Ok(())
        }
        _ => bail!("usage: fukurou-cloud [create-admin <email>]"),
    }
}

/// Invite `email` as an admin, or promote (and reactivate) an existing user.
/// This is how the very first admin is created.
pub async fn create_admin(db: &SqlitePool, email: &str) -> anyhow::Result<String> {
    let email = email.trim().to_lowercase();
    ensure!(
        email.contains('@') && !email.contains(char::is_whitespace),
        "{email:?} doesn't look like an email address"
    );

    let mut tx = db.begin().await?;
    let existing: Option<i64> = sqlx::query_scalar("SELECT id FROM app_user WHERE lower(email) = ?")
        .bind(&email)
        .fetch_optional(&mut *tx)
        .await?;
    let message = match existing {
        Some(id) => {
            sqlx::query("UPDATE app_user SET role = 'admin', deactivated_at = NULL WHERE id = ?")
                .bind(id)
                .execute(&mut *tx)
                .await?;
            format!("{email} is now an active admin (existing user #{id})")
        }
        None => {
            let id: i64 = sqlx::query_scalar("INSERT INTO app_user (email, role) VALUES (?, 'admin') RETURNING id")
                .bind(&email)
                .fetch_one(&mut *tx)
                .await?;
            format!("invited {email} as admin (user #{id}); they can now sign in")
        }
    };
    sqlx::query("INSERT INTO audit_log (action, target) VALUES ('cli.create_admin', ?)")
        .bind(&email)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(message)
}
