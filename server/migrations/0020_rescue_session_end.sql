-- The session of a stick goes on while it reads, up to this time. 0 for one from before: it ends as
-- it was said to.
ALTER TABLE rescue_sessions ADD COLUMN ends_ms INTEGER NOT NULL DEFAULT 0;
