-- Setting up with ease (ADR 0007, part B), and why a run ended without a word of its device.

-- A run that began because its drive was connected. Such a run says `schedule` in `started_by`,
-- which has a CHECK that cannot be widened without writing the table anew, as with `local`.
ALTER TABLE runs ADD COLUMN connected INTEGER NOT NULL DEFAULT 0 CHECK (connected IN (0, 1));

-- Who gave the run up when its device did not end it: a code of `reason.rs`. NULL for a run the
-- device ended, one the admin cancelled, and one of before there were reasons.
ALTER TABLE runs ADD COLUMN ended_by TEXT
    CHECK (ended_by IN ('silent', 'server_stopped', 'agent_stopped'));

-- Its device said that a whole path of the job was missing, such as a drive that is not there. As the
-- reason of a warning that is only in the encrypted report, and retention must not count such a
-- backup as one that has everything.
ALTER TABLE runs ADD COLUMN lacks_path INTEGER NOT NULL DEFAULT 0 CHECK (lacks_path IN (0, 1));

-- The answers to moves, for a browser that sends a move again by itself. `sealed` is the request
-- and its answer, encrypted because the request names folders. Kept for some days.
CREATE TABLE moves (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    request_id TEXT NOT NULL UNIQUE,
    made_ms INTEGER NOT NULL,
    sealed BLOB NOT NULL
) STRICT;

-- What a device said last about folders worth a backup, and what of it nobody wants to hear of.
-- Both name users and folders, so they are encrypted. `asked_ms` is when the server last asked by
-- itself; without an answer it asks again the next day.
CREATE TABLE suggestions (
    device_id INTEGER PRIMARY KEY REFERENCES devices (id) ON DELETE CASCADE,
    asked_ms INTEGER,
    seen_ms INTEGER,
    sealed BLOB,
    hidden BLOB
) STRICT;
