-- A boot stick is an actor of its own, and an entry can say where it used its code from. SQLite cannot
-- change a CHECK, so the table is made again.
CREATE TABLE activity_with_sticks (
    id        INTEGER PRIMARY KEY AUTOINCREMENT,
    at_ms     INTEGER NOT NULL,
    role      TEXT    NOT NULL CHECK (role IN ('admin', 'member', 'stick')),
    member_id INTEGER,
    member    TEXT,
    deed      TEXT    NOT NULL,
    about     TEXT,
    count     INTEGER,
    subject   INTEGER,
    -- Of a stick alone; goes with the entry.
    address   TEXT    CHECK (address IS NULL OR role = 'stick')
) STRICT;
INSERT INTO activity_with_sticks
    (id, at_ms, role, member_id, member, deed, about, count, subject)
    SELECT id, at_ms, role, member_id, member, deed, about, count, subject FROM activity;
DROP TABLE activity;
ALTER TABLE activity_with_sticks RENAME TO activity;
-- As before, see 0015.
CREATE INDEX activity_by_person ON activity (role, member_id, id);
CREATE INDEX activity_by_deed ON activity (role, member_id, deed, at_ms);
CREATE INDEX activity_by_time ON activity (at_ms);

-- Whether the notices know that a stick used a code.
ALTER TABLE devices ADD COLUMN stick_told INTEGER NOT NULL DEFAULT 1 CHECK (stick_told IN (0, 1));
