-- Times are Unix milliseconds (UTC). Chunks have no table: the files are the truth, and an index
-- beside them could only disagree.

-- One row per key: `key_id` ties this database to its master key.
CREATE TABLE meta (
    key         TEXT    PRIMARY KEY,
    value       BLOB    NOT NULL
) STRICT, WITHOUT ROWID;

-- A run that ended as `succeeded` or `warnings` is a snapshot. AUTOINCREMENT: the id of a deleted
-- snapshot never names another one.
CREATE TABLE runs (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    state       TEXT    NOT NULL
        CHECK (state IN ('running', 'succeeded', 'warnings', 'failed', 'cancelled')),
    started_ms  INTEGER NOT NULL,
    finished_ms INTEGER,
    -- Pages of a snapshot's file list, so a missing one is noticed.
    pages       INTEGER,
    CHECK (pages IS NOT NULL OR state NOT IN ('succeeded', 'warnings'))
) STRICT;

-- The file list of a run in pages; `object` is the keyed name of the encrypted page.
CREATE TABLE run_pages (
    run_id      INTEGER NOT NULL REFERENCES runs (id) ON DELETE CASCADE,
    page        INTEGER NOT NULL CHECK (page >= 0),
    object      BLOB    NOT NULL CHECK (length(object) = 32),
    PRIMARY KEY (run_id, page)
) STRICT, WITHOUT ROWID;
