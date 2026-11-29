-- Server-side sessions (tower-sessions). The browser holds only a random
-- session ID in an HttpOnly cookie; everything else lives here.
CREATE TABLE session (
    id          TEXT    PRIMARY KEY,
    data        TEXT    NOT NULL CHECK (json_valid(data)),
    -- Unix seconds. Expired rows are ignored and periodically deleted.
    expires_at  INTEGER NOT NULL
) STRICT;
CREATE INDEX session_expires_at_idx ON session (expires_at);
