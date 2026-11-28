-- Users of the portal. Invite-only: an admin creates the row (the invite);
-- the person signs in later with Google or an emailed code.
-- Named app_user because "user" is a reserved word in Postgres.
CREATE TABLE app_user (
    id                   bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    email                text        NOT NULL,
    name                 text,
    role                 text        NOT NULL CHECK (role IN ('admin', 'viewer')),
    invited_by_user_id   bigint      REFERENCES app_user (id),
    created_at           timestamptz NOT NULL DEFAULT now(),
    first_signed_in_at   timestamptz,
    last_active_at       timestamptz,
    -- Set when an admin removes access; the row stays for history.
    deactivated_at       timestamptz
);

-- One account per email address, compared case-insensitively.
CREATE UNIQUE INDEX app_user_email_key ON app_user (lower(email));

-- Admin actions: invites, removals, role changes, token rotation, etc.
CREATE TABLE audit_log (
    id              bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    actor_user_id   bigint      REFERENCES app_user (id),
    action          text        NOT NULL,
    target          text,
    details         jsonb       NOT NULL DEFAULT '{}',
    created_at      timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX audit_log_created_at_idx ON audit_log (created_at DESC);
