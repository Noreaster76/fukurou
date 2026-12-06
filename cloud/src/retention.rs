//! The storage budget: keep the bucket's clips and stills under a fixed size
//! (default 10 GB — Tigris's free allowance) by deleting the oldest unpinned
//! ones first. Pinned media are never deleted; if pins alone exceed the
//! budget, that's logged (and shown to admins) rather than acted on.
//! Visits themselves are kept as history even when their media are gone.

use sqlx::SqlitePool;

use crate::storage::Storage;

pub const DEFAULT_BUDGET_BYTES: i64 = 10 * 1_000_000_000;
const BUDGET_KEY: &str = "storage_budget_bytes";

#[derive(Debug, PartialEq, serde::Serialize)]
pub struct Usage {
    pub used_bytes: i64,
    pub pinned_bytes: i64,
    pub budget_bytes: i64,
}

pub async fn budget(db: &SqlitePool) -> sqlx::Result<i64> {
    let value = sqlx::query_scalar!("SELECT value FROM setting WHERE key = ?", BUDGET_KEY).fetch_optional(db).await?;
    Ok(value.and_then(|v| v.parse().ok()).unwrap_or(DEFAULT_BUDGET_BYTES))
}

pub async fn set_budget(db: &SqlitePool, bytes: i64) -> sqlx::Result<()> {
    let value = bytes.to_string();
    sqlx::query!(
        "INSERT INTO setting (key, value) VALUES (?, ?)
         ON CONFLICT (key) DO UPDATE SET value = excluded.value, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')",
        BUDGET_KEY,
        value
    )
    .execute(db)
    .await?;
    Ok(())
}

pub async fn usage(db: &SqlitePool) -> sqlx::Result<Usage> {
    let row = sqlx::query!(
        r#"SELECT COALESCE(SUM(bytes), 0) AS "used!: i64",
                  COALESCE(SUM(CASE WHEN pinned_at IS NOT NULL THEN bytes END), 0) AS "pinned!: i64"
           FROM media"#
    )
    .fetch_one(db)
    .await?;
    Ok(Usage { used_bytes: row.used, pinned_bytes: row.pinned, budget_bytes: budget(db).await? })
}

/// Delete the oldest unpinned media until usage is within the budget.
/// Returns how many were deleted. Each object is removed from the bucket
/// before its row, so a failure leaves nothing pointing at a missing file.
pub async fn enforce(db: &SqlitePool, storage: &Storage) -> anyhow::Result<u64> {
    let mut deleted = 0;
    loop {
        let usage = usage(db).await?;
        if usage.used_bytes <= usage.budget_bytes {
            break;
        }
        let oldest = sqlx::query!(
            // Pinned media, and media someone has shared (link still
            // active), are kept.
            r#"SELECT id AS "id!", object_key, bytes FROM media m WHERE pinned_at IS NULL
                 AND NOT EXISTS (SELECT 1 FROM share_link s WHERE s.media_id = m.id AND s.revoked_at IS NULL
                                 AND s.expires_at > strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
               ORDER BY captured_at, id LIMIT 50"#
        )
        .fetch_all(db)
        .await?;
        if oldest.is_empty() {
            tracing::warn!(
                pinned_bytes = usage.pinned_bytes,
                budget_bytes = usage.budget_bytes,
                "storage over budget, but everything left is pinned"
            );
            break;
        }
        let mut over = usage.used_bytes - usage.budget_bytes;
        for media in oldest {
            if over <= 0 {
                break;
            }
            storage.delete(&media.object_key).await?;
            sqlx::query!("DELETE FROM media WHERE id = ?", media.id).execute(db).await?;
            over -= media.bytes;
            deleted += 1;
        }
    }
    if deleted > 0 {
        tracing::info!(deleted, "storage budget: removed oldest unpinned media");
    }
    Ok(deleted)
}


/// What happened when deleting one visit.
#[derive(Debug, PartialEq)]
pub enum Deleted {
    Yes,
    /// Something in it is pinned: kept (unpin first).
    Pinned,
    NotFound,
}

/// Delete one visit and its media (bucket objects first, then rows; share
/// links to its media go with them). Visits with pinned media are kept.
/// `actor`: the admin doing it (`None` from the command line). Without a
/// bucket (tests, local runs without one) only the rows are removed.
pub async fn delete_visit(db: &SqlitePool, storage: Option<&Storage>, id: i64, actor: Option<i64>) -> anyhow::Result<Deleted> {
    let exists = sqlx::query_scalar!(r#"SELECT 1 AS "one!" FROM visit WHERE id = ?"#, id).fetch_optional(db).await?;
    if exists.is_none() {
        return Ok(Deleted::NotFound);
    }
    let pinned = sqlx::query_scalar!(r#"SELECT count(*) AS "n!: i64" FROM media WHERE visit_id = ? AND pinned_at IS NOT NULL"#, id)
        .fetch_one(db)
        .await?;
    if pinned > 0 {
        return Ok(Deleted::Pinned);
    }
    if let Some(storage) = storage {
        let keys = sqlx::query_scalar!("SELECT object_key FROM media WHERE visit_id = ?", id).fetch_all(db).await?;
        for key in &keys {
            storage.delete(key).await?;
        }
    }
    let mut tx = db.begin().await?;
    sqlx::query!("DELETE FROM media WHERE visit_id = ?", id).execute(&mut *tx).await?;
    sqlx::query!("DELETE FROM visit WHERE id = ?", id).execute(&mut *tx).await?;
    let target = id.to_string();
    let action = if actor.is_some() { "visit.delete" } else { "cli.delete_visit" };
    sqlx::query!("INSERT INTO audit_log (actor_user_id, action, target) VALUES (?, ?, ?)", actor, action, target)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Deleted::Yes)
}

/// Delete several visits (the command line); returns (deleted, skipped).
pub async fn delete_visits(db: &SqlitePool, storage: &Storage, ids: &[i64]) -> anyhow::Result<(u64, u64)> {
    let (mut deleted, mut skipped) = (0, 0);
    for &id in ids {
        match delete_visit(db, Some(storage), id, None).await? {
            Deleted::Yes => deleted += 1,
            Deleted::Pinned | Deleted::NotFound => skipped += 1,
        }
    }
    Ok((deleted, skipped))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One camera and visit; media of the given sizes, captured in order.
    async fn media(db: &SqlitePool, storage: &Storage, sizes: &[i64]) -> Vec<i64> {
        sqlx::query("INSERT INTO camera (slug, name) VALUES ('cam', 'Cam')").execute(db).await.unwrap();
        sqlx::query("INSERT INTO visit (camera_id, visit_key, started_at) VALUES (1, 'v', '2026-01-01T00:00:00.000Z')")
            .execute(db)
            .await
            .unwrap();
        let mut ids = vec![];
        for (i, size) in sizes.iter().enumerate() {
            let key = format!("k{i}");
            storage.fake_put(&key, *size as u64);
            let id: i64 = sqlx::query_scalar(
                "INSERT INTO media (visit_id, kind, object_key, content_type, bytes, captured_at)
                 VALUES (1, 'still', ?, 'image/jpeg', ?, ?) RETURNING id",
            )
            .bind(&key)
            .bind(size)
            .bind(format!("2026-01-01T00:00:{i:02}.000Z"))
            .fetch_one(db)
            .await
            .unwrap();
            ids.push(id);
        }
        ids
    }

    async fn remaining(db: &SqlitePool) -> Vec<String> {
        sqlx::query_scalar("SELECT object_key FROM media ORDER BY id").fetch_all(db).await.unwrap()
    }

    #[sqlx::test]
    async fn under_budget_nothing_is_deleted(db: SqlitePool) {
        let storage = Storage::fake();
        media(&db, &storage, &[100, 100]).await;
        set_budget(&db, 1_000).await.unwrap();
        assert_eq!(enforce(&db, &storage).await.unwrap(), 0);
        assert_eq!(remaining(&db).await, ["k0", "k1"]);
        assert_eq!(budget(&SqlitePool::clone(&db)).await.unwrap(), 1_000);
    }

    #[sqlx::test]
    async fn oldest_unpinned_go_first_until_under_budget(db: SqlitePool) {
        let storage = Storage::fake();
        let ids = media(&db, &storage, &[400, 400, 400, 400]).await;
        // Pin the oldest: it must survive even though it's first in line.
        sqlx::query("UPDATE media SET pinned_at = 'x' WHERE id = ?").bind(ids[0]).execute(&db).await.unwrap();
        set_budget(&db, 1_000).await.unwrap(); // 1600 used → delete until ≤ 1000
        assert_eq!(enforce(&db, &storage).await.unwrap(), 2);
        assert_eq!(remaining(&db).await, ["k0", "k3"]);
        assert_eq!(storage.size("k1").await.unwrap(), None, "deleted from the bucket too");
        assert_eq!(storage.size("k3").await.unwrap(), Some(400));
        let u = usage(&db).await.unwrap();
        assert_eq!(u, Usage { used_bytes: 800, pinned_bytes: 400, budget_bytes: 1_000 });
    }

    #[sqlx::test]
    async fn pinned_media_are_kept_even_over_budget(db: SqlitePool) {
        let storage = Storage::fake();
        media(&db, &storage, &[600, 600]).await;
        sqlx::query("UPDATE media SET pinned_at = 'x'").execute(&db).await.unwrap();
        set_budget(&db, 500).await.unwrap();
        assert_eq!(enforce(&db, &storage).await.unwrap(), 0);
        assert_eq!(remaining(&db).await, ["k0", "k1"]);
    }

    #[sqlx::test]
    async fn default_budget_is_10_gb(db: SqlitePool) {
        assert_eq!(budget(&db).await.unwrap(), 10_000_000_000);
    }

    #[sqlx::test]
    async fn deleting_visits_removes_their_files_but_never_pinned_ones(db: SqlitePool) {
        let storage = Storage::fake();
        media(&db, &storage, &[100, 100]).await; // visit 1: k0, k1
        sqlx::query("INSERT INTO visit (camera_id, visit_key, started_at) VALUES (1, 'w', '2026-01-02T00:00:00.000Z')")
            .execute(&db)
            .await
            .unwrap();
        storage.fake_put("k2", 50);
        sqlx::query("INSERT INTO media (visit_id, kind, object_key, content_type, bytes, captured_at, pinned_at)
                     VALUES (2, 'still', 'k2', 'image/jpeg', 50, '2026-01-02T00:00:01.000Z', 'x')")
            .execute(&db)
            .await
            .unwrap();
        // Visit 2 has a pinned still: kept. 99 doesn't exist.
        assert_eq!(delete_visits(&db, &storage, &[1, 2, 99]).await.unwrap(), (1, 2));
        assert_eq!(remaining(&db).await, ["k2"]);
        assert_eq!(storage.size("k0").await.unwrap(), None, "file gone from the bucket");
        assert_eq!(storage.size("k2").await.unwrap(), Some(50));
        let visits: Vec<i64> = sqlx::query_scalar("SELECT id FROM visit").fetch_all(&db).await.unwrap();
        assert_eq!(visits, [2]);
    }
}
