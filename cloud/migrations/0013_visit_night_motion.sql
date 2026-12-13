-- Strong motion while it was dark at the camera (an owl in the entrance hole
-- often isn't recognized by the detector; light-caused motion happens only
-- by day). Counts like a detection: it alerts, and shows among "animals".
ALTER TABLE visit ADD COLUMN night_motion_at TEXT;
