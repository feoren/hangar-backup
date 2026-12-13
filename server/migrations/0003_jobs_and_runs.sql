-- Jobs, the commands to devices, and runs that belong to a job. The run tables are made anew:
-- until now no route could write a run, so there is nothing in them to keep.

DROP TABLE run_pages;
DROP TABLE runs;

-- Raised with every change of a device's jobs; the agent asks for newer ones.
ALTER TABLE devices ADD COLUMN config_revision INTEGER NOT NULL DEFAULT 0;

CREATE TABLE jobs (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    device_id   INTEGER NOT NULL REFERENCES devices (id) ON DELETE CASCADE,
    -- `JobSettings` as JSON. The chosen paths are settings and stay readable (ADR 0001).
    settings    TEXT    NOT NULL
) STRICT;
CREATE INDEX jobs_by_device ON jobs (device_id);

-- What a device is asked to do. Handed out with every poll until there is a result.
CREATE TABLE commands (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    device_id   INTEGER NOT NULL REFERENCES devices (id) ON DELETE CASCADE,
    action      TEXT    NOT NULL,
    result      TEXT,
    created_ms  INTEGER NOT NULL
) STRICT;
CREATE INDEX commands_open ON commands (device_id, id) WHERE result IS NULL;

-- AUTOINCREMENT: the id of a deleted snapshot never names another one.
CREATE TABLE runs (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    device_id    INTEGER NOT NULL REFERENCES devices (id) ON DELETE CASCADE,
    job_id       INTEGER NOT NULL REFERENCES jobs (id) ON DELETE CASCADE,
    kind         TEXT    NOT NULL CHECK (kind IN ('full', 'incremental', 'differential')),
    started_by   TEXT    NOT NULL CHECK (started_by IN ('schedule', 'manual')),
    state        TEXT    NOT NULL DEFAULT 'running'
        CHECK (state IN ('running', 'succeeded', 'warnings', 'failed', 'cancelled')),
    -- Whether its files can be restored: it ended well, and nobody deleted the snapshot since.
    has_snapshot INTEGER NOT NULL DEFAULT 0,
    -- Pages of the snapshot's file list, so a missing one is noticed.
    pages        INTEGER,
    stats        TEXT    NOT NULL DEFAULT '{}',
    -- Keyed name of the encrypted warnings and message: they name files.
    report       BLOB    CHECK (report IS NULL OR length(report) = 32),
    cancel       INTEGER NOT NULL DEFAULT 0,
    started_ms   INTEGER NOT NULL,
    -- The last progress; without it for too long the run has failed.
    sign_ms      INTEGER NOT NULL,
    finished_ms  INTEGER,
    CHECK (has_snapshot = 0 OR pages IS NOT NULL)
) STRICT;
CREATE UNIQUE INDEX one_run_per_job ON runs (job_id) WHERE state = 'running';
CREATE INDEX runs_by_job ON runs (job_id, id);
CREATE INDEX runs_by_device ON runs (device_id, id);

-- The file list of a run in pages; `object` is the keyed name of the encrypted page.
CREATE TABLE run_pages (
    run_id      INTEGER NOT NULL REFERENCES runs (id) ON DELETE CASCADE,
    page        INTEGER NOT NULL CHECK (page >= 0),
    object      BLOB    NOT NULL CHECK (length(object) = 32),
    PRIMARY KEY (run_id, page)
) STRICT, WITHOUT ROWID;

-- The chunks a device has sent itself: it learns about no others and may name no others.
-- Whether one is still on the disk, only the disk knows. `chunk` is half of the keyed name. The
-- length is hidden with a keyed mask: together with the size of the file it would tell which small
-- known file this is.
CREATE TABLE device_chunks (
    device_id   INTEGER NOT NULL REFERENCES devices (id) ON DELETE CASCADE,
    chunk       BLOB    NOT NULL CHECK (length(chunk) = 16),
    masked_len  INTEGER NOT NULL,
    PRIMARY KEY (device_id, chunk)
) STRICT, WITHOUT ROWID;
