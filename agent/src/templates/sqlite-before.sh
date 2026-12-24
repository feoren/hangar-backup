#!/bin/sh
# Hangar Backup: copies SQLite databases in a consistent state before the backup.
# The job backs up the folder "export/sqlite" beside "hooks".
# This runs as root: programs are taken only from folders of the system. A full path named here has
# to lead to a program that only root can change.
set -eu
umask 077
PATH=/usr/sbin:/usr/bin:/sbin:/bin
[ "$(uname)" != Linux ] || PATH=/usr/local/sbin:/usr/local/bin:$PATH
export PATH
sqlite3=sqlite3
out="$(dirname "$0")/../export/sqlite"
mkdir -p "$out"
number=0
# Read-only: a database opened for writing plays back the journal that lies beside it, which whoever
# may write there could have made up to delete another file. After a crash of the application this
# fails until the application has cleaned up itself.
copy() {
    [ -f "$1" ] || exit 3
    # No link, neither the database nor its folder: whoever may write there could name one that
    # only root may read.
    if [ -L "$1" ] || [ -L "$(dirname -- "$1")" ]; then exit 4; fi
    number=$((number + 1))
    "$sqlite3" -readonly -bail -cmd '.timeout 30000' "$1" ".backup '$out/$number.db'"
}
# Name your databases here, one line each, for example: copy /var/lib/app/app.db

[ "$number" -gt 0 ] || exit 2
