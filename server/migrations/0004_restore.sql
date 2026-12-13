-- Commands and their results name files, so both are encrypted from now on. The table is made anew:
-- it only ever held orders to start a backup, and whoever wants one gives it again.

DROP TABLE commands;

CREATE TABLE commands (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    device_id   INTEGER NOT NULL REFERENCES devices (id) ON DELETE CASCADE,
    -- Sealed `Action` and `CommandResult`.
    action      BLOB    NOT NULL,
    result      BLOB,
    -- What a restore reads. Until there is a result the device may read it and nobody deletes it.
    snapshot_id INTEGER REFERENCES runs (id) ON DELETE SET NULL,
    created_ms  INTEGER NOT NULL,
    -- The last time the device said it works on this.
    sign_ms     INTEGER,
    answered_ms INTEGER
) STRICT;
CREATE INDEX commands_open ON commands (device_id, id) WHERE result IS NULL;
CREATE INDEX commands_by_snapshot ON commands (snapshot_id);
