-- Links to one file of a backup for somebody without an account.
CREATE TABLE shares (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    -- SHA-256 of what stands in the link.
    token_hash    BLOB    NOT NULL UNIQUE CHECK (length(token_hash) = 32),
    run_id        INTEGER NOT NULL REFERENCES runs (id) ON DELETE CASCADE,
    -- Path and size, sealed: the names of files stand nowhere else in the database either.
    file          BLOB    NOT NULL,
    created_ms    INTEGER NOT NULL,
    expires_ms    INTEGER NOT NULL,
    downloads     INTEGER NOT NULL DEFAULT 0 CHECK (downloads >= 0),
    -- NULL: as often as somebody likes. A share that is used up stays until it expires, for the
    -- downloads that still run.
    max_downloads INTEGER CHECK (max_downloads BETWEEN 1 AND 100),
    CHECK (max_downloads IS NULL OR downloads <= max_downloads)
) STRICT;
-- For the trigger, and when a device takes its runs along.
CREATE INDEX shares_by_run ON shares (run_id);
-- A share keeps no backup and does not come back with one.
CREATE TRIGGER shares_go_with_snapshot AFTER UPDATE OF has_snapshot ON runs
    WHEN OLD.has_snapshot = 1 AND NEW.has_snapshot = 0 BEGIN
    DELETE FROM shares WHERE run_id = OLD.id;
END;

-- Whoever has such a link is an actor of its own. SQLite cannot change a CHECK, so the table is made
-- again, as in 0019.
CREATE TABLE activity_with_guests (
    id        INTEGER PRIMARY KEY AUTOINCREMENT,
    at_ms     INTEGER NOT NULL,
    role      TEXT    NOT NULL CHECK (role IN ('admin', 'member', 'stick', 'guest')),
    member_id INTEGER,
    member    TEXT,
    deed      TEXT    NOT NULL,
    about     TEXT,
    count     INTEGER,
    subject   INTEGER,
    -- Of a stick alone; goes with the entry.
    address   TEXT    CHECK (address IS NULL OR role = 'stick')
) STRICT;
INSERT INTO activity_with_guests
    (id, at_ms, role, member_id, member, deed, about, count, subject, address)
    SELECT id, at_ms, role, member_id, member, deed, about, count, subject, address FROM activity;
-- `activity_told` goes by the ids, so none is given twice, also when the entries are gone.
DELETE FROM sqlite_sequence WHERE name = 'activity_with_guests';
INSERT INTO sqlite_sequence (name, seq)
    SELECT 'activity_with_guests', seq FROM sqlite_sequence WHERE name = 'activity';
DROP TABLE activity;
ALTER TABLE activity_with_guests RENAME TO activity;
CREATE INDEX activity_by_person ON activity (role, member_id, id);
CREATE INDEX activity_by_deed ON activity (role, member_id, deed, at_ms);
CREATE INDEX activity_by_time ON activity (at_ms);

-- The run whose `fresh_bytes` has this chunk. NULL once a measurement counted it with the backups,
-- and for those from before. No foreign key: it says nothing any more once the run is gone.
ALTER TABLE device_chunks ADD COLUMN charged_to INTEGER;

-- Manifests that only the second copy still has to have, and that a look there did not find. How
-- long: only time that passed between two looks of one start of the server, so neither a clock that
-- is set forward nor a restart makes it more.
CREATE TABLE copy_missing (
    run_id    INTEGER PRIMARY KEY,
    -- Disks may be changed in turn.
    copy_id   TEXT,
    waited_ms INTEGER NOT NULL DEFAULT 0
) STRICT;
