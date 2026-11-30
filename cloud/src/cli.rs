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
        // Lost passkey? Remove all of an admin's passkeys; the next admin
        // action then walks them through enrolling a new one.
        [cmd, email] if cmd == "reset-passkeys" => {
            let n = crate::passkeys::reset_for_email(db, email).await?;
            sqlx::query!("INSERT INTO audit_log (action, target) VALUES ('cli.reset_passkeys', ?)", email)
                .execute(db)
                .await?;
            println!("removed {n} passkey(s) for {}", email.trim());
            Ok(())
        }
        // Cameras and the Pi's upload credentials.
        [cmd, slug, name @ ..] if cmd == "create-camera" && !name.is_empty() => {
            println!("{}", crate::device::create_camera(db, slug, &name.join(" ")).await?);
            Ok(())
        }
        [cmd, slug] if cmd == "issue-device-token" => {
            let token = crate::device::issue_token(db, slug).await?;
            println!("{token}");
            eprintln!("(shown once: put it in the Pi's .env as FUKUROU_DEVICE_TOKEN)");
            Ok(())
        }
        // A Web Push (VAPID) private key, for `fly secrets set VAPID_PRIVATE_KEY=…`.
        [cmd] if cmd == "generate-vapid-key" => {
            println!("{}", crate::push::Push::generate_private_key());
            Ok(())
        }
        [cmd, slug] if cmd == "revoke-device-tokens" => {
            let n = crate::device::revoke_tokens(db, slug).await?;
            println!("revoked {n} token(s) for {slug}");
            Ok(())
        }
        // Every visit, tab-separated, for reviewing which to remove.
        [cmd] if cmd == "list-visits" => {
            let rows = sqlx::query!(
                r#"SELECT v.id AS "id!", v.started_at, v.ended_at, v.label,
                          count(m.id) AS "media!: i64", count(m.pinned_at) AS "pinned!: i64"
                   FROM visit v LEFT JOIN media m ON m.visit_id = v.id
                   GROUP BY v.id ORDER BY v.started_at"#
            )
            .fetch_all(db)
            .await?;
            println!("id\tstarted_at\tended_at\tlabel\tmedia\tpinned");
            for r in rows {
                println!(
                    "{}\t{}\t{}\t{}\t{}\t{}",
                    r.id,
                    r.started_at,
                    r.ended_at.unwrap_or_default(),
                    r.label.unwrap_or_default(),
                    r.media,
                    r.pinned
                );
            }
            Ok(())
        }
        // Remove visits (e.g. false alarms) and their files in the bucket.
        // Visits with anything pinned are left alone.
        [cmd, ids @ ..] if cmd == "delete-visits" && !ids.is_empty() => {
            let ids = ids.iter().map(|s| s.parse::<i64>()).collect::<Result<Vec<_>, _>>()?;
            let storage = crate::storage::Storage::from_env()?
                .ok_or_else(|| anyhow::anyhow!("the media bucket isn't configured (BUCKET_NAME)"))?;
            let (deleted, skipped) = crate::retention::delete_visits(db, &storage, &ids).await?;
            println!("deleted {deleted} visit(s); kept {skipped} (pinned media or not found)");
            Ok(())
        }
        _ => bail!(
            "usage: fukurou-cloud [create-admin <email> | reset-passkeys <email> | \
             create-camera <slug> <name…> | issue-device-token <slug> | revoke-device-tokens <slug> | \
             generate-vapid-key | list-visits | delete-visits <id…>]"
        ),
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
    let existing = sqlx::query_scalar!(r#"SELECT id AS "id!" FROM app_user WHERE lower(email) = ?"#, email)
        .fetch_optional(&mut *tx)
        .await?;
    let message = match existing {
        Some(id) => {
            sqlx::query!("UPDATE app_user SET role = 'admin', deactivated_at = NULL WHERE id = ?", id)
                .execute(&mut *tx)
                .await?;
            format!("{email} is now an active admin (existing user #{id})")
        }
        None => {
            let id = sqlx::query_scalar!(r#"INSERT INTO app_user (email, role) VALUES (?, 'admin') RETURNING id AS "id!""#, email)
                .fetch_one(&mut *tx)
                .await?;
            format!("invited {email} as admin (user #{id}); they can now sign in")
        }
    };
    sqlx::query!("INSERT INTO audit_log (action, target) VALUES ('cli.create_admin', ?)", email)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(message)
}
