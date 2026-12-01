-- "About this camera": Markdown written by admins, plus photos of the box
-- that the text can show inline (`![alt](photo:<id>)`).
ALTER TABLE camera ADD COLUMN about_markdown TEXT NOT NULL DEFAULT '';
ALTER TABLE camera ADD COLUMN about_updated_at TEXT;
ALTER TABLE camera ADD COLUMN about_updated_by_user_id INTEGER REFERENCES app_user (id);

CREATE TABLE camera_photo (
    id                   INTEGER PRIMARY KEY,
    camera_id            INTEGER NOT NULL REFERENCES camera (id),
    object_key           TEXT    NOT NULL UNIQUE,
    content_type         TEXT    NOT NULL CHECK (content_type IN ('image/jpeg', 'image/png', 'image/webp')),
    bytes                INTEGER NOT NULL CHECK (bytes > 0),
    uploaded_by_user_id  INTEGER REFERENCES app_user (id),
    created_at           TEXT    NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
) STRICT;
CREATE INDEX camera_photo_camera_idx ON camera_photo (camera_id);
