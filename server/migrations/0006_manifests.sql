-- Runs that were deleted. Without this a manifest the database does not know could be either one of
-- those or newer than this copy of the database. Kept for good: somebody may put an old file back,
-- and a removed device must not return with it.
CREATE TABLE gone_snapshots (
    run_id      INTEGER PRIMARY KEY,
    -- Whether a sweep has given its space back.
    swept       INTEGER NOT NULL DEFAULT 0
) STRICT;

-- Also fires when a job or a device takes its runs along.
CREATE TRIGGER run_deleted AFTER DELETE ON runs BEGIN
    INSERT OR IGNORE INTO gone_snapshots (run_id) VALUES (OLD.id);
END;
CREATE TRIGGER snapshot_deleted AFTER UPDATE OF has_snapshot ON runs
    WHEN OLD.has_snapshot = 1 AND NEW.has_snapshot = 0 BEGIN
    INSERT OR IGNORE INTO gone_snapshots (run_id) VALUES (OLD.id);
END;

-- When the admin wanted the run to end: one that goes on regardless is ended by the server.
ALTER TABLE runs ADD COLUMN cancel_ms INTEGER;
