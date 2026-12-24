#!/usr/bin/env bash
# Installs, reinstalls and removes the .pkg on a throwaway Mac (a CI runner), without a server.
# NEVER run it on a Mac that matters: it installs a daemon.
set -euo pipefail
[ -n "${CI:-${GITHUB_ACTIONS:-}}" ] || { echo "only for CI: this installs a daemon" >&2; exit 1; }
package=$1
base="/Library/Application Support/Hangar Backup"
daemon=/Library/LaunchDaemons/com.feoren.hangar-backup.agent.plist
ok() { echo "ok  $1"; }

installer -pkg "$package" -target /
test -x "$base/hangar-backup-agent"
test -x "$base/hangar-backup-tray"
test -f "$daemon"
[ "$(stat -f '%Lp %Su' "$base/data")" = "700 root" ]
ok "installed without a connection"

launchctl bootstrap system "$daemon"
sleep 10
state=$(launchctl print system/com.feoren.hangar-backup.agent)
if grep -q 'state = running' <<< "$state"; then exit 1; fi
grep -q 'not connected' "$base/data/agent.log"
ok "without a connection the daemon ends"

installer -pkg "$package" -target /
test -x "$base/hangar-backup-agent"
ok "installed again"

"$base/hangar-backup-agent" uninstall --delete-data
test ! -e "$daemon"
test ! -e "$base/data"
ok "removed"
