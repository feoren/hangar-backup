-- The boot stick: a code that works once opens a session that reads the images of one computer.

-- One per device: a new code takes the place of the earlier one.
CREATE TABLE rescue_codes (
    device_id  INTEGER PRIMARY KEY REFERENCES devices (id) ON DELETE CASCADE,
    -- SHA-256 of the code in the spelling it is shown in.
    code_hash  BLOB    NOT NULL UNIQUE CHECK (length(code_hash) = 32),
    expires_ms INTEGER NOT NULL
) STRICT;

-- AUTOINCREMENT: the id of a session that ended never names another one.
CREATE TABLE rescue_sessions (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    device_id  INTEGER NOT NULL UNIQUE REFERENCES devices (id) ON DELETE CASCADE,
    token_hash BLOB    NOT NULL UNIQUE CHECK (length(token_hash) = 32),
    expires_ms INTEGER NOT NULL
) STRICT;

-- The session of the stick that reads the image, NULL for what the device itself was asked for. While
-- such a row has no result it keeps the image from being deleted, as every restore does. No foreign
-- key: the history stays when the session ends.
ALTER TABLE commands ADD COLUMN rescue_session INTEGER;

CREATE INDEX commands_by_rescue ON commands (rescue_session, snapshot_id)
    WHERE rescue_session IS NOT NULL;

-- Whether the notices know that a code was made.
ALTER TABLE devices ADD COLUMN rescue_told INTEGER NOT NULL DEFAULT 1 CHECK (rescue_told IN (0, 1));
