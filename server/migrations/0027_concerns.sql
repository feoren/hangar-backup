-- Whether a backup had a new or changed file, against the one before it. NULL where nobody compared
-- them: the first of a job, those of before this version, and images.
ALTER TABLE runs ADD COLUMN brought INTEGER CHECK (brought IN (0, 1));

-- What looks as if a job no longer backs up what it should. A row goes once that is over; one that
-- the admin dismissed stays until then, so the same is not told again.
CREATE TABLE concerns (
    -- Never given twice: a late answer must not dismiss another one.
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    job_id       INTEGER NOT NULL REFERENCES jobs (id) ON DELETE CASCADE,
    kind         TEXT    NOT NULL,
    -- A path of the job, as its settings have it; '' for the whole job.
    path         TEXT    NOT NULL DEFAULT '',
    -- Of the backup that showed it.
    at_ms        INTEGER NOT NULL,
    dismissed_ms INTEGER,
    told         INTEGER NOT NULL DEFAULT 0 CHECK (told IN (0, 1)),
    -- Begins with the job: also the way to all of one job.
    UNIQUE (job_id, kind, path)
) STRICT;
