#!/bin/sh
# deb: "configure" (also after an upgrade); rpm: 1 (installed) or 2 (upgraded).
set -eu
case "${1:-configure}" in
    configure | 1 | 2) ;;
    *) exit 0 ;;
esac
program=/usr/lib/hangar-backup-agent/hangar-backup-agent
if [ -d /run/systemd/system ]; then
    "$program" install --from-package
else
    echo "Hangar Backup: systemd does not run here; finish the installation on the running system with:"
    echo "  sudo $program install --from-package"
fi
