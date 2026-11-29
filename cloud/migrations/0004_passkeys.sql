-- Admins' passkeys (WebAuthn), used as a second factor for admin actions.
-- `passkey` is webauthn-rs's serialized credential: the public key, its ID
-- and signature counter. Nothing secret is stored — the private key never
-- leaves the person's device.
CREATE TABLE passkey (
    id              INTEGER PRIMARY KEY,
    user_id         INTEGER NOT NULL REFERENCES app_user (id),
    credential_id   TEXT    NOT NULL UNIQUE,
    passkey         TEXT    NOT NULL CHECK (json_valid(passkey)),
    name            TEXT    NOT NULL,
    created_at      TEXT    NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    last_used_at    TEXT
) STRICT;
CREATE INDEX passkey_user_idx ON passkey (user_id);
