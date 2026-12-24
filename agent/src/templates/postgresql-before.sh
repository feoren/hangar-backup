#!/bin/sh
# Hangar Backup: exports every PostgreSQL database before the backup.
# The job backs up the folder "export/postgresql" beside "hooks".
# No password belongs in here: on Linux the user "postgres" needs none; elsewhere put it into
# ~/.pgpass of the account the agent runs as.
# This runs as root: programs are taken only from folders of the system. A full path named here has
# to lead to a program that only root can change.
set -eu
umask 077
PATH=/usr/sbin:/usr/bin:/sbin:/bin
[ "$(uname)" != Linux ] || PATH=/usr/local/sbin:/usr/local/bin:$PATH
export PATH
pg_dumpall=pg_dumpall
out="$(dirname "$0")/../export/postgresql"
mkdir -p "$out"
if command -v runuser >/dev/null && id postgres >/dev/null 2>&1; then
    runuser -u postgres -- "$pg_dumpall" >"$out/all.sql.part"
else
    "$pg_dumpall" --username=postgres --no-password >"$out/all.sql.part"
fi
mv "$out/all.sql.part" "$out/all.sql"
