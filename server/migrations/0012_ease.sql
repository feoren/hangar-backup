-- Getting files back with ease (ADR 0007): trials of a restore, and jobs taken over by another device.

-- After how many days each job is tried again; null for only by hand.
CREATE TABLE trial_state (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    every_days INTEGER
) STRICT;
INSERT INTO trial_state (id, every_days) VALUES (1, 7);

-- The last trial of a job. `untried`: it could not be made, which says nothing about the backup;
-- `untried_times` counts on how many days in a row, and `counted_ms` is when it last went up. `sealed`
-- is the `TrialResult`, encrypted because its message may name files.
CREATE TABLE trials (
    job_id INTEGER PRIMARY KEY REFERENCES jobs (id) ON DELETE CASCADE,
    outcome TEXT NOT NULL CHECK (outcome IN ('good', 'wrong', 'untried')),
    untried_times INTEGER NOT NULL,
    counted_ms INTEGER,
    finished_ms INTEGER NOT NULL,
    sealed BLOB NOT NULL
) STRICT;

-- Whether a notice was about trials that could not be made, so that one that went wrong is still told.
ALTER TABLE troubles ADD COLUMN untried INTEGER NOT NULL DEFAULT 0 CHECK (untried IN (0, 1));
ALTER TABLE notice_outbox ADD COLUMN untried INTEGER NOT NULL DEFAULT 0 CHECK (untried IN (0, 1));

-- A trial reads a backup as a restore does, but is none in the list of restores.
ALTER TABLE commands ADD COLUMN trial INTEGER NOT NULL DEFAULT 0 CHECK (trial IN (0, 1));

-- Jobs that stay turned off until the restore ordered with them is through. `failed`: it was not
-- complete, so only the admin turns the job on. `restoring_off`: one that was off and stays so, but
-- cannot be backed up until then either. No foreign key: an answered command is forgotten after
-- some days, and the job still says how it went. `from_job` is what the job is a copy of, so that a
-- move that is sent twice makes nothing twice.
CREATE TABLE held_jobs (
    job_id INTEGER PRIMARY KEY REFERENCES jobs (id) ON DELETE CASCADE,
    command_id INTEGER NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('restoring', 'restoring_off', 'restore_failed')),
    from_job INTEGER REFERENCES jobs (id) ON DELETE SET NULL
) STRICT;
CREATE INDEX held_jobs_by_command ON held_jobs (command_id);

-- The search over all backups asks for each list page whether a newer backup has it too. Without the
-- index that reads all pages of all backups.
CREATE INDEX run_pages_by_object ON run_pages (object);
