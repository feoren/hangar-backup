-- Several people. The admin stays where it is: `meta` holds its password, and everywhere below no
-- member means the admin, so its sessions and its second factor go on.

-- AUTOINCREMENT: the id of a removed member never names another one. `name_key` is the name as it
-- is compared. `password` is Argon2id and missing until the member has set one; `invite_hash` is
-- the SHA-256 of the code that lets it do so once.
CREATE TABLE members (
    id                INTEGER PRIMARY KEY AUTOINCREMENT,
    name              TEXT    NOT NULL,
    name_key          TEXT    NOT NULL UNIQUE,
    password          BLOB,
    locked            INTEGER NOT NULL DEFAULT 0 CHECK (locked IN (0, 1)),
    created_ms        INTEGER NOT NULL,
    last_seen_ms      INTEGER,
    invite_hash       BLOB    UNIQUE CHECK (length(invite_hash) = 32),
    invite_expires_ms INTEGER,
    CHECK ((invite_hash IS NULL) = (invite_expires_ms IS NULL)),
    CHECK (password IS NULL OR invite_hash IS NULL)
) STRICT;

CREATE TABLE member_devices (
    member_id INTEGER NOT NULL REFERENCES members (id) ON DELETE CASCADE,
    device_id INTEGER NOT NULL REFERENCES devices (id) ON DELETE CASCADE,
    PRIMARY KEY (member_id, device_id)
) STRICT, WITHOUT ROWID;
-- For the end of a device.
CREATE INDEX member_devices_by_device ON member_devices (device_id);

-- What a member may see right now. Every query for a member asks this, so one that is locked or
-- has no password has no rights anywhere.
CREATE VIEW granted AS
    SELECT member_id, device_id FROM member_devices JOIN members ON members.id = member_id
    WHERE locked = 0 AND password IS NOT NULL;

ALTER TABLE sessions ADD COLUMN member_id INTEGER REFERENCES members (id) ON DELETE CASCADE;
CREATE INDEX sessions_by_member ON sessions (member_id);

-- One second factor for each person.
CREATE TABLE second_factors (
    id         INTEGER PRIMARY KEY,
    member_id  INTEGER REFERENCES members (id) ON DELETE CASCADE,
    sealed_key BLOB    NOT NULL,
    last_step  INTEGER NOT NULL
) STRICT;
-- Over an expression: NULLs alone are never equal in a unique index. No member has the id 0.
CREATE UNIQUE INDEX second_factors_by_person ON second_factors (COALESCE(member_id, 0));
CREATE INDEX second_factors_by_member ON second_factors (member_id);
INSERT INTO second_factors (sealed_key, last_step) SELECT sealed_key, last_step FROM second_factor;
DROP TABLE second_factor;

ALTER TABLE recovery_codes ADD COLUMN member_id INTEGER REFERENCES members (id) ON DELETE CASCADE;
CREATE INDEX recovery_codes_by_member ON recovery_codes (member_id);

-- The member who gave an order. No foreign key on purpose: the order of a member that was removed
-- must not become one of the admin, who alone has none here.
ALTER TABLE commands ADD COLUMN ordered_by INTEGER;

-- Who did what, for the admin. Never names of files. `member` is the name at that time, so an entry
-- outlives its member; `subject` tells apart what is noted only once an hour.
CREATE TABLE activity (
    id        INTEGER PRIMARY KEY AUTOINCREMENT,
    at_ms     INTEGER NOT NULL,
    role      TEXT    NOT NULL CHECK (role IN ('admin', 'member')),
    member_id INTEGER,
    member    TEXT,
    deed      TEXT    NOT NULL,
    about     TEXT,
    count     INTEGER,
    subject   INTEGER
) STRICT;
-- For the newest rows of a person, which bound the list.
CREATE INDEX activity_by_person ON activity (role, member_id, id);
-- For what is noted once an hour.
CREATE INDEX activity_by_deed ON activity (role, member_id, deed, at_ms);
CREATE INDEX activity_by_time ON activity (at_ms);
