#!/bin/sh
# Hangar Backup: starts the containers "docker-before.sh" stopped. The agent runs it after every
# backup, also a failed one, and after a crash or a restart, until it succeeds.
# This runs as root: programs are taken only from folders of the system. A full path named here has
# to lead to a program that only root can change.
PATH=/usr/sbin:/usr/bin:/sbin:/bin
[ "$(uname)" != Linux ] || PATH=/usr/local/sbin:/usr/local/bin:$PATH:/snap/bin
export PATH
docker=docker
list="$(dirname "$0")/../docker-stopped.txt"
[ -f "$list" ] || exit 0
# Docker may still be starting after the computer did.
try=0
until "$docker" version >/dev/null 2>&1 || [ "$try" -ge 24 ]; do
    try=$((try + 1))
    sleep 5
done
"$docker" version >/dev/null 2>&1 || exit 6
failed=0
# Each name leaves the list as soon as it is done with: one that is stopped by hand later stays so,
# and one that cannot be started holds up no other.
for name in $(sort -u "$list"); do
    if ! "$docker" inspect "$name" >/dev/null 2>&1; then
        # Removed or renamed: told once, with exit code 8.
        [ "$failed" -ne 0 ] || failed=8
    elif ! "$docker" start "$name" >/dev/null; then
        failed=6
        continue
    fi
    # 1 means that no other name is left; more, that the new list could not be written, and then
    # the old one stays: a container must not be forgotten over a full disk. The others still start.
    rest=0
    grep -vxF -- "$name" "$list" >"$list.part" || rest=$?
    [ "$rest" -le 1 ] && mv -f -- "$list.part" "$list" || failed=6
done
[ -s "$list" ] || rm -f -- "$list"
exit "$failed"
