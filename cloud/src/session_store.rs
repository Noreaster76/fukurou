//! Stores tower-sessions sessions in SQLite (the `session` table).
//!
//! tower-sessions keeps a session's data in a "store" and puts only a random
//! ID in the browser's cookie. Its ready-made SQL store targets an older sqlx,
//! so this is our own: four small queries implementing its `SessionStore` trait.

use async_trait::async_trait;
use sqlx::SqlitePool;
use tower_sessions::{
    session::{Id, Record},
    session_store::{self, ExpiredDeletion, SessionStore},
};

#[derive(Clone, Debug)]
pub struct SqliteSessionStore {
    db: SqlitePool,
}

impl SqliteSessionStore {
    pub fn new(db: SqlitePool) -> Self {
        Self { db }
    }
}

// `#[async_trait]` is needed because tower-sessions declares the trait with it.
#[async_trait]
impl SessionStore for SqliteSessionStore {
    /// A brand-new session. IDs are random 128-bit values, so a collision is
    /// astronomically unlikely — but if one happens, pick a new ID and retry
    /// rather than overwrite someone else's session.
    async fn create(&self, record: &mut Record) -> session_store::Result<()> {
        loop {
            let result = sqlx::query("INSERT INTO session (id, data, expires_at) VALUES (?, ?, ?)")
                .bind(record.id.to_string())
                .bind(encode(record)?)
                .bind(record.expiry_date.unix_timestamp())
                .execute(&self.db)
                .await;
            match result {
                Ok(_) => return Ok(()),
                Err(sqlx::Error::Database(e)) if e.is_unique_violation() => record.id = Id::default(),
                Err(e) => return Err(backend(e)),
            }
        }
    }

    async fn save(&self, record: &Record) -> session_store::Result<()> {
        sqlx::query(
            "INSERT INTO session (id, data, expires_at) VALUES (?, ?, ?)
             ON CONFLICT (id) DO UPDATE SET data = excluded.data, expires_at = excluded.expires_at",
        )
        .bind(record.id.to_string())
        .bind(encode(record)?)
        .bind(record.expiry_date.unix_timestamp())
        .execute(&self.db)
        .await
        .map_err(backend)?;
        Ok(())
    }

    async fn load(&self, id: &Id) -> session_store::Result<Option<Record>> {
        let data: Option<String> =
            sqlx::query_scalar("SELECT data FROM session WHERE id = ? AND expires_at > unixepoch()")
                .bind(id.to_string())
                .fetch_optional(&self.db)
                .await
                .map_err(backend)?;
        data.map(|d| decode(&d)).transpose()
    }

    async fn delete(&self, id: &Id) -> session_store::Result<()> {
        sqlx::query("DELETE FROM session WHERE id = ?")
            .bind(id.to_string())
            .execute(&self.db)
            .await
            .map_err(backend)?;
        Ok(())
    }
}

#[async_trait]
impl ExpiredDeletion for SqliteSessionStore {
    async fn delete_expired(&self) -> session_store::Result<()> {
        sqlx::query("DELETE FROM session WHERE expires_at <= unixepoch()")
            .execute(&self.db)
            .await
            .map_err(backend)?;
        Ok(())
    }
}

fn encode(record: &Record) -> session_store::Result<String> {
    serde_json::to_string(record).map_err(|e| session_store::Error::Encode(e.to_string()))
}

fn decode(data: &str) -> session_store::Result<Record> {
    serde_json::from_str(data).map_err(|e| session_store::Error::Decode(e.to_string()))
}

fn backend(e: sqlx::Error) -> session_store::Error {
    session_store::Error::Backend(e.to_string())
}
