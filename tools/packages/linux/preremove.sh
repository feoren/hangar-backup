#!/bin/sh
# Only when the package is removed, not when it is upgraded. deb: "remove"; rpm: 0.
set -eu
case "${1:-remove}" in
    remove | 0) ;;
    *) exit 0 ;;
esac
# The service and the installed program go, the connection stays. A failure does not keep the
# package on the computer.
if [ -d /run/systemd/system ]; then
    /usr/lib/hangar-backup-agent/hangar-backup-agent uninstall ||
        echo "Hangar Backup: the service was not removed; see the message above." >&2
else
    echo "Hangar Backup: systemd does not run here; the service stays." >&2
fi
