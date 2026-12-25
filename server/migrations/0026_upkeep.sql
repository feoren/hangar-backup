-- The emergency drill. The first one is due a while after the server was set up or updated to this.
CREATE TABLE drill_state (
    id         INTEGER PRIMARY KEY CHECK (id = 1),
    -- NULL: nobody is reminded.
    every_days INTEGER DEFAULT 180 CHECK (every_days BETWEEN 30 AND 730),
    -- The reminder counts from here until a drill is finished.
    since_ms   INTEGER NOT NULL,
    last_ms    INTEGER
) STRICT;
INSERT INTO drill_state (id, since_ms) VALUES (1, CAST(strftime('%s', 'now') AS INTEGER) * 1000);
-- The steps done since the last finished one.
CREATE TABLE drill_steps (
    step    TEXT    PRIMARY KEY,
    done_ms INTEGER NOT NULL,
    -- Somebody said there is none.
    skipped INTEGER NOT NULL CHECK (skipped IN (0, 1))
) STRICT;

-- Whether there is a newer version of the server. Off until the admin turns it on.
CREATE TABLE server_update (
    id         INTEGER PRIMARY KEY CHECK (id = 1),
    looks      INTEGER NOT NULL DEFAULT 0 CHECK (looks IN (0, 1)),
    -- When it was asked last, also when no answer came.
    checked_ms INTEGER,
    failed     INTEGER NOT NULL DEFAULT 0 CHECK (failed IN (0, 1)),
    -- The newest version it was told of, and the one the admin got a notice of.
    version    TEXT,
    told       TEXT
) STRICT;
INSERT INTO server_update (id) VALUES (1);

-- How the interface shows a computer.
ALTER TABLE devices ADD COLUMN look_group TEXT;
ALTER TABLE devices ADD COLUMN look_icon TEXT NOT NULL DEFAULT 'computer';
ALTER TABLE devices ADD COLUMN look_color TEXT NOT NULL DEFAULT 'none';
ALTER TABLE devices ADD COLUMN look_position INTEGER NOT NULL DEFAULT 0;
