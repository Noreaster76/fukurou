-- Small app-wide settings, as key/value text (e.g. the storage budget).
CREATE TABLE setting (
    key         TEXT PRIMARY KEY,
    value       TEXT NOT NULL,
    updated_at  TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
) STRICT;

-- Eviction looks for the oldest unpinned media.
CREATE INDEX media_unpinned_captured_idx ON media (captured_at) WHERE pinned_at IS NULL;
