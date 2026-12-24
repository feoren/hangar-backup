-- What a computer can be told from afar: a pause, a limit, waking up and a new agent; and the report
-- of the week.

-- The backups of the device are paused since then, until then or until somebody goes on.
ALTER TABLE devices ADD COLUMN pause_since_ms INTEGER;
ALTER TABLE devices ADD COLUMN pause_until_ms INTEGER;
ALTER TABLE devices ADD COLUMN paused_by TEXT CHECK (paused_by IN ('admin', 'device'));
-- When somebody last paused them or went on, by the clock of the server: a device may tell its own
-- change much later, and what was changed last counts.
ALTER TABLE devices ADD COLUMN pause_changed_ms INTEGER NOT NULL DEFAULT 0;

ALTER TABLE devices ADD COLUMN wake INTEGER NOT NULL DEFAULT 0 CHECK (wake IN (0, 1));

ALTER TABLE devices ADD COLUMN quota_bytes INTEGER CHECK (quota_bytes > 0);
-- What the chunks of its backups take on the disk, when that was measured, the newest backup it had
-- then and which ones: newer ones only add to it, but once one of them is gone it says nothing more.
ALTER TABLE devices ADD COLUMN used_bytes INTEGER NOT NULL DEFAULT 0;
ALTER TABLE devices ADD COLUMN used_ms INTEGER;
ALTER TABLE devices ADD COLUMN used_until INTEGER;
ALTER TABLE devices ADD COLUMN used_of TEXT;

-- What its agent was built for, such as `linux-x86_64`.
ALTER TABLE devices ADD COLUMN target TEXT;

-- The run waits for the end of a pause.
ALTER TABLE runs ADD COLUMN held INTEGER NOT NULL DEFAULT 0 CHECK (held IN (0, 1));
-- A failed run that is no trouble of the device: it waited too long in a pause, or never began because
-- of the limit.
ALTER TABLE runs ADD COLUMN stopped_for TEXT CHECK (stopped_for IN ('paused', 'quota'));

-- The version an order to replace the agent is for; the order itself is encrypted.
ALTER TABLE commands ADD COLUMN updates_to TEXT;
-- When such an order was first handed out. From then on it cannot be withdrawn: the agent would not
-- hear of it.
ALTER TABLE commands ADD COLUMN handed_ms INTEGER;

-- An overdue job whose device is paused, and the figures of a weekly report as JSON.
ALTER TABLE notice_outbox ADD COLUMN paused INTEGER NOT NULL DEFAULT 0 CHECK (paused IN (0, 1));
ALTER TABLE notice_outbox ADD COLUMN report TEXT;

-- One row: for which time the last weekly report was, and since when the current plan holds.
CREATE TABLE weekly_state (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    sent_ms INTEGER NOT NULL DEFAULT 0,
    planned_ms INTEGER NOT NULL DEFAULT 0
) STRICT;
INSERT INTO weekly_state (id) VALUES (1);
