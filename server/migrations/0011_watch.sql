-- Watching over the backups (ADR 0006): kept backups, alarms, limits of a device, what the store
-- took on each day, the second factor, notices, the check of the store and the second copy.

-- Why the admin keeps this backup; retention leaves it alone. Also in its manifest.
ALTER TABLE runs ADD COLUMN kept TEXT;
-- Its file list is not compared with the one before yet. Until then retention leaves the job alone.
ALTER TABLE runs ADD COLUMN to_compare INTEGER NOT NULL DEFAULT 0 CHECK (to_compare IN (0, 1));

-- Unusually many files changed or went. Open until the admin dismisses it.
CREATE TABLE alarms (
    run_id INTEGER PRIMARY KEY REFERENCES runs (id) ON DELETE CASCADE,
    changed INTEGER NOT NULL,
    removed INTEGER NOT NULL,
    total INTEGER NOT NULL,
    before INTEGER,
    raised_ms INTEGER NOT NULL,
    dismissed_ms INTEGER,
    -- Whether the notices know of it: the next alarm of the same job is news too.
    told INTEGER NOT NULL DEFAULT 0 CHECK (told IN (0, 1))
) STRICT;

-- `DeviceLimits` as JSON.
ALTER TABLE devices ADD COLUMN limits TEXT NOT NULL DEFAULT '{}';

-- When the choice of files last changed: files that are gone since then do not count as deleted.
ALTER TABLE jobs ADD COLUMN chosen_ms INTEGER NOT NULL DEFAULT 0;
-- Since when the job backs up by itself under this plan, so a new one is not overdue at once.
ALTER TABLE jobs ADD COLUMN scheduled_ms INTEGER NOT NULL DEFAULT 0;
UPDATE jobs SET scheduled_ms = CAST(unixepoch('subsec') * 1000 AS INTEGER);

-- One measurement per hour at most, at least one per day.
CREATE TABLE storage_samples (
    hour INTEGER PRIMARY KEY,
    measured_ms INTEGER NOT NULL,
    stored_bytes INTEGER NOT NULL,
    free_bytes INTEGER
) STRICT;

-- The one second factor. The secret is sealed with the master key. `last_step` is the time step of
-- the last code taken: no code counts twice.
CREATE TABLE second_factor (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    sealed_key BLOB NOT NULL,
    last_step INTEGER NOT NULL
) STRICT;
-- Keyed hashes; a code is deleted when it is used.
CREATE TABLE recovery_codes (code_hash BLOB PRIMARY KEY) STRICT, WITHOUT ROWID;

-- What is wrong right now and was put into the outbox. `subject` is the job, or 0.
CREATE TABLE troubles (
    event TEXT NOT NULL,
    subject INTEGER NOT NULL,
    since_ms INTEGER NOT NULL,
    PRIMARY KEY (event, subject)
) STRICT, WITHOUT ROWID;
-- When the beginning of a trouble was last told. Within some hours after it is not told again, however
-- often the trouble ends and begins.
CREATE TABLE notice_times (
    event TEXT NOT NULL,
    subject INTEGER NOT NULL,
    at_ms INTEGER NOT NULL,
    PRIMARY KEY (event, subject)
) STRICT, WITHOUT ROWID;
-- Notices that wait for their channel, which is known by a keyed hash of where it leads.
CREATE TABLE notice_outbox (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    channel BLOB NOT NULL,
    event TEXT NOT NULL,
    over INTEGER NOT NULL CHECK (over IN (0, 1)),
    device_name TEXT,
    job_name TEXT,
    created_ms INTEGER NOT NULL,
    -- How long a job that is overdue may go without a backup.
    days INTEGER,
    tries INTEGER NOT NULL DEFAULT 0,
    next_ms INTEGER NOT NULL
) STRICT;

-- Chunks and lists (`kind` 0 and 1) the check found damaged or gone, and the backups that need one.
CREATE TABLE damaged_objects (
    kind INTEGER NOT NULL CHECK (kind IN (0, 1)),
    object BLOB NOT NULL,
    PRIMARY KEY (kind, object)
) STRICT, WITHOUT ROWID;
CREATE TABLE damaged_snapshots (
    run_id INTEGER PRIMARY KEY REFERENCES runs (id) ON DELETE CASCADE
) STRICT;

-- What the second copy holds.
CREATE TABLE copied_objects (
    kind INTEGER NOT NULL CHECK (kind IN (0, 1)),
    object BLOB NOT NULL,
    PRIMARY KEY (kind, object)
) STRICT, WITHOUT ROWID;
-- No foreign key: the copy keeps some longer than the store. `stale`: written anew here since.
-- `gone_ms`: when it was first seen that the backup is deleted here.
CREATE TABLE copied_manifests (
    run_id INTEGER PRIMARY KEY,
    stale INTEGER NOT NULL DEFAULT 0 CHECK (stale IN (0, 1)),
    gone_ms INTEGER
) STRICT;

-- The one check of the store. While `running`, `after` is the last chunk looked at, so a restart goes
-- on there; without it the lists are not through yet. `last` is the last `CheckResult` as JSON.
CREATE TABLE check_state (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    every_days INTEGER,
    running INTEGER NOT NULL DEFAULT 0 CHECK (running IN (0, 1)),
    started_ms INTEGER NOT NULL DEFAULT 0,
    after BLOB,
    checked INTEGER NOT NULL DEFAULT 0,
    total INTEGER NOT NULL DEFAULT 0,
    bytes INTEGER NOT NULL DEFAULT 0,
    repaired INTEGER NOT NULL DEFAULT 0,
    last TEXT
) STRICT;
INSERT INTO check_state (id, every_days) VALUES (1, 30);

-- The copies that are ours, by the `copy_id` in their marker, and the number that stands in it. Each
-- round draws a new one: a server that was cloned, or a database from a backup, only knows an old one and
-- leaves the copy alone. `next_id` is the one that is on its way there, so a crash in between does not
-- lock this server out. A row for each, as disks may be changed in turn.
CREATE TABLE copy_rounds (
    copy_id TEXT PRIMARY KEY,
    round_id TEXT NOT NULL,
    next_id TEXT
) STRICT, WITHOUT ROWID;

-- How the second copy stands. `copy_id` is the one in its marker: another one there means another
-- copy, of which `copied_objects` and `copied_manifests` say nothing. `listed_ms`: when the two were
-- last compared with what is really there. `unsure`: something was missing then, so a list that is
-- there does not yet mean that its chunks are. `cleaning`: deleting there is not through. `server_id`
-- is drawn when this server first prepares a copy and stands in the markers of its copies. A database
-- that was made anew has none, so it first has to take the copy over.
CREATE TABLE copy_state (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    server_id TEXT,
    copy_id TEXT,
    listed_ms INTEGER,
    unsure INTEGER NOT NULL DEFAULT 0 CHECK (unsure IN (0, 1)),
    cleaning INTEGER NOT NULL DEFAULT 0 CHECK (cleaning IN (0, 1)),
    complete_ms INTEGER,
    error TEXT,
    error_since_ms INTEGER
) STRICT;
INSERT INTO copy_state (id) VALUES (1);
