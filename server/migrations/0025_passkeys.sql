-- Signing in with a passkey, and links that ask for a password.
CREATE TABLE passkeys (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    -- NULL is the admin, as with the sessions.
    member_id     INTEGER REFERENCES members (id) ON DELETE CASCADE,
    -- What the authenticator calls it. Of one person alone: a sign-in names nothing else.
    credential    BLOB    NOT NULL UNIQUE CHECK (length(credential) BETWEEN 1 AND 1023),
    -- SubjectPublicKeyInfo in DER.
    public_key    BLOB    NOT NULL CHECK (length(public_key) BETWEEN 1 AND 1024),
    -- ES256, EdDSA and RS256 (RFC 9053).
    algorithm     INTEGER NOT NULL CHECK (algorithm IN (-7, -8, -257)),
    -- Stays 0 with those that do not count, as most synchronised ones.
    counter       INTEGER NOT NULL CHECK (counter BETWEEN 0 AND 4294967295),
    -- Whether it may be kept in more than one place. Settled when it is made, so another word later is
    -- not from the same passkey.
    backup_eligible INTEGER NOT NULL CHECK (backup_eligible IN (0, 1)),
    name          TEXT    NOT NULL,
    created_ms    INTEGER NOT NULL,
    last_used_ms  INTEGER
) STRICT;
-- For the list of a person, and when a member goes.
CREATE INDEX passkeys_by_member ON passkeys (member_id);

-- Wrong passwords for a link that has one, which is sealed in `file`. Counted before one is checked,
-- and given back when it was right. 21 is a link that the twentieth wrong one ended.
ALTER TABLE shares ADD COLUMN guesses INTEGER NOT NULL DEFAULT 0 CHECK (guesses >= 0);
