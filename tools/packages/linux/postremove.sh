#!/bin/sh
# `apt purge` takes the connection too, as `uninstall --delete-data` does. rpm has no purge.
set -eu
if [ "${1:-}" = purge ]; then
    rm -rf /var/lib/hangar-backup-agent
fi
