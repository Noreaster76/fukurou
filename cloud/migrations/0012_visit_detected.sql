-- When Frigate first detected an animal during the visit (NULL: motion only,
-- e.g. light flicker). Alerts go out on detection, not on motion.
ALTER TABLE visit ADD COLUMN detected_at TEXT;
