-- Whoever takes over the session of the admin must not be able to silence the server first and to
-- change the lock period then (ADR 0007, part D).

-- Whether the notices know that the period was made longer.
ALTER TABLE lock_state ADD COLUMN raise_told INTEGER NOT NULL DEFAULT 1 CHECK (raise_told IN (0, 1));

-- The channel itself, sealed as the settings are, for a notice to one that was taken out or changed
-- since. NULL for one of the settings.
ALTER TABLE notice_outbox ADD COLUMN former BLOB;
