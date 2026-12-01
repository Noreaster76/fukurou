-- Camera health, reported by the Pi's relay every minute.
--   checked_in_at     the relay (so the Pi and its network) was last heard from
--   streaming_at      Frigate was last receiving video from the camera
--   offline_alert_at  admins were last emailed about an outage
ALTER TABLE camera ADD COLUMN checked_in_at TEXT;
ALTER TABLE camera ADD COLUMN streaming_at TEXT;
ALTER TABLE camera ADD COLUMN offline_alert_at TEXT;
