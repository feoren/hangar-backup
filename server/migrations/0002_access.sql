-- Who may do what. Secrets are stored only as SHA-256, the admin's password as Argon2id in
-- `meta` (`admin_password`).

CREATE TABLE sessions (
    token_hash   BLOB    PRIMARY KEY CHECK (length(token_hash) = 32),
    created_ms   INTEGER NOT NULL,
    last_used_ms INTEGER NOT NULL
) STRICT, WITHOUT ROWID;

CREATE TABLE invites (
    code_hash    BLOB    PRIMARY KEY CHECK (length(code_hash) = 32),
    expires_ms   INTEGER NOT NULL
) STRICT, WITHOUT ROWID;

-- AUTOINCREMENT: the id of a removed device never names another one.
CREATE TABLE devices (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    name          TEXT    NOT NULL,
    platform      TEXT    NOT NULL CHECK (platform IN ('windows', 'linux', 'macos')),
    os_version    TEXT    NOT NULL,
    agent_version TEXT    NOT NULL,
    token_hash    BLOB    NOT NULL UNIQUE CHECK (length(token_hash) = 32),
    enrolled_ms   INTEGER NOT NULL,
    last_seen_ms  INTEGER
) STRICT;
