-- Somebody at the device started the run and not the admin or the schedule. The snapshots of such
-- runs take no room from the others in `keep_last`: any user of the device may start them. A column
-- of its own, because the check on `started_by` cannot be widened without building the table anew.
ALTER TABLE runs ADD COLUMN local INTEGER NOT NULL DEFAULT 0 CHECK (local IN (0, 1));
