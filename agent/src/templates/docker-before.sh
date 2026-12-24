#!/bin/sh
# Hangar Backup: stops containers before the backup; "docker-after.sh" starts them again.
# The job backs up the folders the containers keep their data in.
# Name your containers here, separated by spaces, for example: containers="nextcloud nextcloud-db"
containers=""
# This runs as root: programs are taken only from folders of the system. A full path named here has
# to lead to a program that only root can change.
set -eu
umask 077
PATH=/usr/sbin:/usr/bin:/sbin:/bin
[ "$(uname)" != Linux ] || PATH=/usr/local/sbin:/usr/local/bin:$PATH:/snap/bin
export PATH
docker=docker
[ -n "$containers" ] || exit 2
list="$(dirname "$0")/../docker-stopped.txt"
for name in $containers; do
    running="$("$docker" inspect --format '{{.State.Running}}' "$name")"
    [ "$running" = "true" ] || continue
    # Noted on the disk before it is stopped: whatever happens now, it is started again.
    printf '%s\n' "$name" >>"$list"
    sync
    "$docker" stop "$name" >/dev/null
done
