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
        // Local development only: a camera and sample visits (spread over the
        // past two weeks, for the calendar), with the given JPEGs as stills
        // and MP4s as arrival clips.
        [cmd, images @ ..] if cmd == "dev-seed" => {
            ensure!(std::env::var("APP_ENV").as_deref() != Ok("production"), "dev-seed is for local development only");
            let storage = crate::storage::Storage::from_env()?;
            println!("{}", dev_seed(db, storage.as_ref(), images).await?);
            Ok(())
        }
        _ => bail!(
            "usage: fukurou-cloud [create-admin <email> | reset-passkeys <email> | \
             create-camera <slug> <name…> | issue-device-token <slug> | revoke-device-tokens <slug> | \
             generate-vapid-key | list-visits | delete-visits <id…> | dev-seed [image.jpg… clip.mp4]]"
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

async fn dev_seed(db: &SqlitePool, storage: Option<&crate::storage::Storage>, images: &[String]) -> anyhow::Result<String> {
    let camera_id = match sqlx::query_scalar!(r#"SELECT id AS "id!" FROM camera WHERE slug = 'owl-box'"#).fetch_optional(db).await? {
        Some(id) => id,
        None => {
            crate::device::create_camera(db, "owl-box", "Owl box").await?;
            sqlx::query_scalar!(r#"SELECT id AS "id!" FROM camera WHERE slug = 'owl-box'"#).fetch_one(db).await?
        }
    };
    sqlx::query!(
        "UPDATE camera SET checked_in_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), streaming_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = ?",
        camera_id
    )
    .execute(db)
    .await?;
    let now = jiff::Timestamp::now();
    let mut visits = 0;
    let mut stills = 0;
    // (days ago, hour offset) pairs: a few busy days, some quiet ones.
    let when = [(0, 2), (0, 5), (1, 3), (2, 1), (2, 8), (2, 9), (4, 6), (7, 2), (9, 11), (13, 4)];
    for (i, (days, hours)) in when.iter().enumerate() {
        let start = now - jiff::SignedDuration::from_hours(days * 24 + hours);
        let end = start + jiff::SignedDuration::from_mins(12);
        let (start, end) = (format_ms(start), format_ms(end));
        let key = format!("dev-seed-{i}");
        let label = (i % 3 == 0).then_some("cat");
        let visit_id = sqlx::query_scalar!(
            r#"INSERT INTO visit (camera_id, visit_key, started_at, ended_at, label) VALUES (?, ?, ?, ?, ?)
               ON CONFLICT (camera_id, visit_key) DO UPDATE SET started_at = excluded.started_at
               RETURNING id AS "id!""#,
            camera_id,
            key,
            start,
            end,
            label
        )
        .fetch_one(db)
        .await?;
        visits += 1;
        let jpegs: Vec<_> = images.iter().filter(|p| !p.ends_with(".mp4")).collect();
        let clips: Vec<_> = images.iter().filter(|p| p.ends_with(".mp4")).collect();
        let picks = [(jpegs.get(i % jpegs.len().max(1)), "still", "image/jpeg", "jpg"), (clips.first(), "arrival_clip", "video/mp4", "mp4")];
        for (path, kind, content_type, ext) in picks {
            let (Some(storage), Some(path)) = (storage, path) else { continue };
            let bytes = std::fs::read(path)?;
            let object_key = format!("cameras/owl-box/visits/{visit_id}/{kind}-dev{i}.{ext}");
            let size = bytes.len() as i64;
            storage.put(&object_key, bytes, content_type).await?;
            sqlx::query!(
                "INSERT INTO media (visit_id, kind, object_key, content_type, bytes, captured_at)
                 VALUES (?, ?, ?, ?, ?, ?) ON CONFLICT (object_key) DO NOTHING",
                visit_id,
                kind,
                object_key,
                content_type,
                size,
                start
            )
            .execute(db)
            .await?;
            stills += 1;
        }
    }
    Ok(format!("seeded camera \"Owl box\" with {visits} visits and {stills} stills/clips"))
}

fn format_ms(t: jiff::Timestamp) -> String {
    t.strftime("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

