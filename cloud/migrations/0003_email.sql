-- One-time sign-in codes emailed to invited users. Only a keyed hash (HMAC)
-- of each code is stored, so a leaked database doesn't reveal live codes.
CREATE TABLE login_code (
    id          INTEGER PRIMARY KEY,
    user_id     INTEGER NOT NULL REFERENCES app_user (id),
    code_hmac   TEXT    NOT NULL,
    created_at  INTEGER NOT NULL DEFAULT (unixepoch()),
    expires_at  INTEGER NOT NULL,
    attempts    INTEGER NOT NULL DEFAULT 0,
    used_at     INTEGER
) STRICT;
CREATE INDEX login_code_user_idx ON login_code (user_id, created_at DESC);

-- The Gmail account the app sends email from (at most one row). The OAuth
-- refresh token is encrypted with APP_SECRET_KEY; the database alone can't
-- be used to send mail.
CREATE TABLE email_sender (
    id                    INTEGER PRIMARY KEY CHECK (id = 1),
    email                 TEXT    NOT NULL,
    refresh_token_enc     TEXT    NOT NULL,
    connected_by_user_id  INTEGER REFERENCES app_user (id),
    connected_at          TEXT    NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
) STRICT;
