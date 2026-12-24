#!/bin/sh
# `apt purge` takes the connection too, as `uninstall --delete-data` does. rpm has no purge.
set -eu
if [ "${1:-}" = purge ]; then
    # The unit is there when another installation uses the data, or the service could not be removed.
    if [ -e /etc/systemd/system/hangar-backup-agent.service ]; then
        echo "Hangar Backup: an agent is still installed, so /var/lib/hangar-backup-agent stays." >&2
        echo "Remove both with: sudo hangar-backup-agent uninstall --delete-data" >&2
    else
        rm -rf /var/lib/hangar-backup-agent
    fi
fi
