#!/bin/sh
# Hangar Backup: exports every MariaDB or MySQL database before the backup.
# The job backs up the folder "export/mariadb" beside "hooks".
# No password belongs in here: on Linux the user "root" usually needs none. Otherwise put a file
# "my.cnf" beside this program, as the manual of the database says.
# This runs as root: programs are taken only from folders of the system. A full path named here has
# to lead to a program that only root can change.
set -eu
umask 077
PATH=/usr/sbin:/usr/bin:/sbin:/bin
[ "$(uname)" != Linux ] || PATH=/usr/local/sbin:/usr/local/bin:$PATH
export PATH
here="$(dirname "$0")"
out="$here/../export/mariadb"
mkdir -p "$out"
dump="$(command -v mariadb-dump || command -v mysqldump)"
if [ -f "$here/my.cnf" ]; then
    set -- "--defaults-extra-file=$here/my.cnf"
else
    set --
fi
"$dump" "$@" --all-databases --single-transaction --routines --events >"$out/all.sql.part"
mv "$out/all.sql.part" "$out/all.sql"
