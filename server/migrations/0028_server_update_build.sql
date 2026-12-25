-- When a question went out that nobody has answered yet: `checked_ms` is only of finished ones.
ALTER TABLE server_update ADD COLUMN asked_ms INTEGER;
-- The build number of `version`, when the title of the release names it.
ALTER TABLE server_update ADD COLUMN build INTEGER;
