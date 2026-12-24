-- Wrong codes of the second factor behind a right password. `known`: from a browser the person signed
-- in with before; those are counted apart, so whoever only knows the password locks nobody out.
CREATE TABLE wrong_codes (
    member_id INTEGER REFERENCES members (id) ON DELETE CASCADE,
    known     INTEGER NOT NULL CHECK (known IN (0, 1)),
    -- Since the last right one, or since there was none for a day.
    wrong     INTEGER NOT NULL DEFAULT 0,
    last_ms   INTEGER NOT NULL,
    -- No other code is looked at before.
    until_ms  INTEGER NOT NULL DEFAULT 0,
    -- The password was right, and no right code came since.
    asked_ms  INTEGER,
    -- The entry of the activity that counts these, and when it was made.
    entry     INTEGER,
    entry_ms  INTEGER
) STRICT;
-- NULL is the admin, and every NULL is another one to an index.
CREATE UNIQUE INDEX wrong_codes_of ON wrong_codes (COALESCE(member_id, 0), known);

-- Up to which entry of the activity the notices were told. What happened before is no news.
CREATE TABLE activity_told (
    id   INTEGER PRIMARY KEY CHECK (id = 1),
    last INTEGER NOT NULL
) STRICT;
INSERT INTO activity_told (id, last) SELECT 1, COALESCE(MAX(id), 0) FROM activity;

-- Of the member a notice is about.
ALTER TABLE notice_outbox ADD COLUMN member_name TEXT;

-- After the days of the second copy were made fewer: so many still hold until then, by the clock of
-- the lock period.
ALTER TABLE copy_state ADD COLUMN kept_days INTEGER;
ALTER TABLE copy_state ADD COLUMN kept_until_ms INTEGER;
