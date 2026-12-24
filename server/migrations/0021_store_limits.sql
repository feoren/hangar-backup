-- What a device can do to the store, and a run that stands still.

-- What a run wrote to the disk and no measurement of its device has counted yet: the limit of a
-- device holds in the middle of a backup too, and what broken runs left behind counts until it is
-- swept. A row goes with the measurement that counts the backup, or with the sweep.
CREATE TABLE fresh_bytes (
    run_id INTEGER PRIMARY KEY REFERENCES runs (id) ON DELETE CASCADE,
    device_id INTEGER NOT NULL REFERENCES devices (id) ON DELETE CASCADE,
    bytes INTEGER NOT NULL CHECK (bytes >= 0)
) STRICT;
-- Summed up with every chunk of a device that has a limit.
CREATE INDEX fresh_bytes_by_device ON fresh_bytes (device_id, bytes);

-- Two more reasons to give a run up. A CHECK cannot be widened, so the column is made anew; nothing
-- else names it.
ALTER TABLE runs ADD COLUMN given_up TEXT
    CHECK (given_up IN ('silent', 'server_stopped', 'agent_stopped', 'stalled', 'quota'));
UPDATE runs SET given_up = ended_by WHERE ended_by IS NOT NULL;
ALTER TABLE runs DROP COLUMN ended_by;
ALTER TABLE runs RENAME COLUMN given_up TO ended_by;
