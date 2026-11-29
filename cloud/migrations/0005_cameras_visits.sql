-- Cameras, the devices that upload for them, and what they capture.

CREATE TABLE camera (
    id                      INTEGER PRIMARY KEY,
    -- Lowercase letters, digits and dashes, e.g. "owl-box" (used in URLs).
    slug                    TEXT    NOT NULL UNIQUE
                            CHECK (length(slug) BETWEEN 1 AND 40 AND slug NOT GLOB '*[^a-z0-9-]*'),
    name                    TEXT    NOT NULL,
    timezone                TEXT    NOT NULL DEFAULT 'America/New_York',
    public_live_enabled_at  TEXT,
    created_at              TEXT    NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
) STRICT;

-- A Pi's credential for one camera ("uploader for camera X"). Only a SHA-256
-- hash of the (high-entropy, random) token is stored.
CREATE TABLE device_token (
    id            INTEGER PRIMARY KEY,
    camera_id     INTEGER NOT NULL REFERENCES camera (id),
    token_hash    TEXT    NOT NULL UNIQUE,
    created_at    TEXT    NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    revoked_at    TEXT,
    last_seen_at  TEXT
) STRICT;

-- One stretch of activity in the box (gaps under ~2 minutes merged by the
-- relay). `visit_key` is the relay's own ID for it, so retried uploads are
-- idempotent.
CREATE TABLE visit (
    id          INTEGER PRIMARY KEY,
    camera_id   INTEGER NOT NULL REFERENCES camera (id),
    visit_key   TEXT    NOT NULL CHECK (length(visit_key) BETWEEN 1 AND 100),
    started_at  TEXT    NOT NULL,
    ended_at    TEXT,
    -- What was seen, if detection said ("bird", "cat"); NULL = motion only.
    label       TEXT,
    alerted_at  TEXT,
    created_at  TEXT    NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    UNIQUE (camera_id, visit_key)
) STRICT;
CREATE INDEX visit_camera_started_idx ON visit (camera_id, started_at DESC);

-- Clips and stills, stored in the private bucket under `object_key`.
CREATE TABLE media (
    id                 INTEGER PRIMARY KEY,
    visit_id           INTEGER NOT NULL REFERENCES visit (id),
    kind               TEXT    NOT NULL CHECK (kind IN ('arrival_clip', 'departure_clip', 'still')),
    object_key         TEXT    NOT NULL UNIQUE,
    content_type       TEXT    NOT NULL CHECK (content_type IN ('video/mp4', 'image/jpeg')),
    bytes              INTEGER NOT NULL CHECK (bytes > 0),
    captured_at        TEXT    NOT NULL,
    pinned_by_user_id  INTEGER REFERENCES app_user (id),
    pinned_at          TEXT,
    created_at         TEXT    NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
) STRICT;
CREATE INDEX media_visit_idx ON media (visit_id);
