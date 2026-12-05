-- When Frigate first detected an animal during the visit (NULL: motion only,
-- e.g. light flicker). Alerts go out on detection, not on motion.
ALTER TABLE visit ADD COLUMN detected_at TEXT;
-- Earlier visits: those Frigate labeled (an animal was detected) count.
UPDATE visit SET detected_at = started_at WHERE label IS NOT NULL;
