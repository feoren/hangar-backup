-- The lock period (ADR 0007, part D): no backup is deleted before it is so many days old. And devices
-- whose access was taken away while their backups stay.

-- The days are counted by a clock of their own, in milliseconds. It never goes back, never faster
-- than time passes while the server runs, and counts at most a day for the time it was off.
CREATE TABLE lock_state (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    -- In force now; NULL when it is off.
    days INTEGER CHECK (days BETWEEN 1 AND 365),
    -- A shorter period that was asked for, NULL for none, and when it comes into force. Without
    -- the time nothing was asked for.
    lowering_days INTEGER CHECK (lowering_days BETWEEN 1 AND 365),
    lowering_from_ms INTEGER,
    -- Whether the notices know of that request, and of the last jump below.
    lowering_told INTEGER NOT NULL DEFAULT 0 CHECK (lowering_told IN (0, 1)),
    -- How far the clock was when it was last saved, and what the clock of the system said then.
    clock_ms INTEGER NOT NULL,
    saved_wall_ms INTEGER NOT NULL,
    -- When the clock of the system last jumped, by the clock of the period.
    jumped_ms INTEGER,
    jump_told INTEGER NOT NULL DEFAULT 0 CHECK (jump_told IN (0, 1)),
    CHECK (lowering_days IS NULL OR lowering_from_ms IS NOT NULL)
) STRICT;

-- The clock begins with that of the system, but no more than a day after the last thing that is known
-- to have happened: a clock that is far ahead today must not let anything go early.
INSERT INTO lock_state (id, clock_ms, saved_wall_ms)
SELECT 1, IIF(sign_ms = 0, now_ms, MIN(now_ms, sign_ms + 86400000)), now_ms
FROM (SELECT CAST(unixepoch('subsec') * 1000 AS INTEGER) AS now_ms,
             MAX((SELECT COALESCE(MAX(last_seen_ms), 0) FROM devices),
                 (SELECT COALESCE(MAX(sign_ms), 0) FROM runs),
                 (SELECT COALESCE(MAX(finished_ms), 0) FROM runs)) AS sign_ms);

-- What that clock said when the backup was complete.
ALTER TABLE runs ADD COLUMN lock_ms INTEGER;
UPDATE runs SET lock_ms = MIN(COALESCE(finished_ms, clock_ms), clock_ms)
FROM lock_state WHERE has_snapshot = 1;

-- Until when nobody can delete a backup, by that clock. The one place that says so; a shorter period
-- that waits counts from the time it comes into force. One without a time was made just now.
CREATE VIEW snapshot_locks AS
SELECT run_id, job_id, device_id,
       CASE WHEN lowering_from_ms IS NULL THEN since_ms + days * 86400000
            ELSE MIN(since_ms + days * 86400000,
                     MAX(lowering_from_ms, since_ms + COALESCE(lowering_days, 0) * 86400000))
       END AS until_ms
FROM (SELECT runs.id AS run_id, job_id, device_id, COALESCE(lock_ms, clock_ms) AS since_ms,
             days, lowering_days, lowering_from_ms
      FROM runs CROSS JOIN lock_state
      WHERE has_snapshot = 1 AND days IS NOT NULL);

-- Whatever way a backup goes, also along with its job or device: the server asks first and answers why
-- not; these stop what forgot to ask.
CREATE TRIGGER locked_run_stays BEFORE DELETE ON runs
    WHEN OLD.has_snapshot = 1 AND EXISTS
        (SELECT 1 FROM snapshot_locks CROSS JOIN lock_state
         WHERE run_id = OLD.id AND until_ms > clock_ms) BEGIN
    SELECT RAISE(ABORT, 'the backup is locked');
END;
CREATE TRIGGER locked_snapshot_stays BEFORE UPDATE OF has_snapshot ON runs
    WHEN OLD.has_snapshot = 1 AND NEW.has_snapshot = 0 AND EXISTS
        (SELECT 1 FROM snapshot_locks CROSS JOIN lock_state
         WHERE run_id = OLD.id AND until_ms > clock_ms) BEGIN
    SELECT RAISE(ABORT, 'the backup is locked');
END;

-- When its access was taken away. Its token is worth nothing any more, its backups stay.
ALTER TABLE devices ADD COLUMN detached_ms INTEGER;
