-- Alerts: who wants to hear about new visits, how, and when they last did.

-- One row per person per camera, created when they first change a setting.
-- Channels are "on since" timestamps (NULL = off). Alerts are capped at one
-- per person per camera per rolling 24 hours; visits in between are counted
-- in `held_back` and mentioned in the next alert.
CREATE TABLE alert_pref (
    user_id           INTEGER NOT NULL REFERENCES app_user (id),
    camera_id         INTEGER NOT NULL REFERENCES camera (id),
    email_enabled_at  TEXT,
    push_enabled_at   TEXT,
    last_alert_at     TEXT,
    held_back         INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (user_id, camera_id)
) STRICT;

-- A browser/phone that agreed to receive push notifications (Web Push).
-- `endpoint` is the push service URL; `p256dh` and `auth` are the browser's
-- public key and secret for encrypting messages to it.
CREATE TABLE push_subscription (
    id          INTEGER PRIMARY KEY,
    user_id     INTEGER NOT NULL REFERENCES app_user (id),
    endpoint    TEXT    NOT NULL UNIQUE,
    p256dh      TEXT    NOT NULL,
    auth        TEXT    NOT NULL,
    created_at  TEXT    NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
) STRICT;
CREATE INDEX push_subscription_user_idx ON push_subscription (user_id);
