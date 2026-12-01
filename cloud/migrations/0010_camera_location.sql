-- Where a camera is, for its local time and weather. Admins only; viewers
-- see the time and weather, never the coordinates.
ALTER TABLE camera ADD COLUMN latitude REAL;
ALTER TABLE camera ADD COLUMN longitude REAL;
