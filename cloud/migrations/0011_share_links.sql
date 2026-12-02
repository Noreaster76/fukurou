-- Share links: a public, expiring, revocable link to one clip or still.
-- Only a hash of the token is stored (like device tokens).
CREATE TABLE share_link (
    id                   INTEGER PRIMARY KEY,
    media_id             INTEGER NOT NULL REFERENCES media (id) ON DELETE CASCADE,
    created_by_user_id   INTEGER NOT NULL REFERENCES app_user (id),
    token_hash           TEXT    NOT NULL UNIQUE,
    created_at           TEXT    NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    expires_at           TEXT    NOT NULL,
    revoked_at           TEXT,
    revoked_by_user_id   INTEGER REFERENCES app_user (id),
    views                INTEGER NOT NULL DEFAULT 0,
    last_viewed_at       TEXT
) STRICT;
CREATE INDEX share_link_media_idx ON share_link (media_id);
CREATE INDEX share_link_creator_idx ON share_link (created_by_user_id);
