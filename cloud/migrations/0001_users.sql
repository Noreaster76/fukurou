-- Users of the portal. Invite-only: an admin creates the row (the invite);
-- the person signs in later with Google or an emailed code.
--
-- SQLite conventions used throughout:
--   * STRICT tables: column types are enforced, like a regular SQL database.
--   * Timestamps are UTC ISO-8601 text, e.g. 2026-11-28T15:00:00.000Z
--     (sorts correctly as text).
--   * JSON is stored as text, checked with json_valid().
CREATE TABLE app_user (
    id                   INTEGER PRIMARY KEY,
    email                TEXT    NOT NULL,
    name                 TEXT,
    role                 TEXT    NOT NULL CHECK (role IN ('admin', 'viewer')),
    invited_by_user_id   INTEGER REFERENCES app_user (id),
    created_at           TEXT    NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    first_signed_in_at   TEXT,
    last_active_at       TEXT,
    -- Set when an admin removes access; the row stays for history.
    deactivated_at       TEXT
) STRICT;

-- One account per email address, compared case-insensitively.
CREATE UNIQUE INDEX app_user_email_key ON app_user (lower(email));

-- Admin actions: invites, removals, role changes, token rotation, etc.
CREATE TABLE audit_log (
    id              INTEGER PRIMARY KEY,
    actor_user_id   INTEGER REFERENCES app_user (id),
    action          TEXT    NOT NULL,
    target          TEXT,
    details         TEXT    NOT NULL DEFAULT '{}' CHECK (json_valid(details)),
    created_at      TEXT    NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
) STRICT;
CREATE INDEX audit_log_created_at_idx ON audit_log (created_at DESC);
