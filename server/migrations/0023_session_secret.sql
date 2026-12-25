-- A session is now opened by two secrets: the token in its cookie, which the browser also sends to
-- every other port of the host, and a secret that the page alone knows and sends in a header. A
-- session is one tab: the tabs of a browser share the token, and each has a secret of its own.
-- Sessions from before have only the token, so all of them end: everybody signs in once more after
-- the update.
DROP TABLE sessions;
CREATE TABLE sessions (
    secret_hash  BLOB    PRIMARY KEY CHECK (length(secret_hash) = 32),
    token_hash   BLOB    NOT NULL CHECK (length(token_hash) = 32),
    created_ms   INTEGER NOT NULL,
    last_used_ms INTEGER NOT NULL,
    member_id    INTEGER REFERENCES members (id) ON DELETE CASCADE
) STRICT, WITHOUT ROWID;
-- Whoever is locked, changes the password or is removed has all of theirs ended.
CREATE INDEX sessions_by_member ON sessions (member_id);
-- Signing in looks for the token the browser has, and signing out ends every tab with it.
CREATE INDEX sessions_by_token ON sessions (token_hash);
