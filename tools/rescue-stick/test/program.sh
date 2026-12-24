#!/bin/bash
# Stands in for `hangar-backup-agent rescue` in an image made for test.sh: looks at the system from
# inside and reports to run.py over the serial port, "test: <what> <value>". Never in a release.
port=/dev/ttyS0
say() { echo "test: $*" > $port; }
lines() { local what=$1; shift; "$@" 2>&1 | while IFS= read -r line; do say "$what $line"; done; }
turn=$(($(cat /run/hangar-test 2> /dev/null || echo 0) + 1))
echo $turn > /run/hangar-test

printf '\033[1mHANGAR RESCUE TEST PROGRAM, start %s\033[0m\n\n' "$turn"
printf 'Größe, Çalışma, źródło, Ελληνικά, Восстановление, português\n┌──┐ │ └──┘ → … „“ ’\n'
say "start $turn"
case $turn in 2) exit 10 ;; 3) sleep 1; exit 12 ;; esac

say "arguments $*"
say "user $(id -u)"
say "environment $HANGAR_RESCUE $HANGAR_RESCUE_VERSION $TERM $LANG"
say "secure-boot $(od -A n -t u1 -j 492 -N 1 /sys/kernel/boot_params/data | tr -d ' ')"
mount -t securityfs securityfs /sys/kernel/security 2> /dev/null
say "lockdown $(cat /sys/kernel/security/lockdown)"
lines kernel-says grep -iE 'secure ?boot|lockdown' <(dmesg)
say "memory $(awk '/MemTotal|MemAvailable/ { print $2 }' /proc/meminfo | paste -sd' ')"
say "clock-at-start $(hangar-rescue-clock)"

# Nothing of the computer's disks is in use.
lines mount cat /proc/mounts
lines swap tail -n +2 /proc/swaps
lines module grep -E '^(dm_|md_|raid|ext4|xfs|btrfs|vfat|ntfs|nbd|iscsi)' /proc/modules
lines failed systemctl list-units --failed --plain --no-legend
lines disk ls /sys/block
lines medium hangar-rescue-medium
for file in /sys/block/*/holders/*; do [ ! -e "$file" ] || say "holder $file"; done

# Network by DHCP, then by hand, then the clock from a time server.
listening() { awk 'FNR > 1 && ($4 == "0A" || FILENAME ~ /udp|raw/) { split($2, a, ":"); print FILENAME, $2, $3, $4 }' /proc/net/{tcp,tcp6,udp,udp6,raw,raw6}; }
hangar-rescue-net wait 30; say "dhcp-wait $?"
lines dhcp hangar-rescue-net list
lines name-server grep nameserver /etc/resolv.conf
mapfile -t cards < <(hangar-rescue-net list | cut -f 1)
card=${cards[0]}
say "cards ${#cards[@]}"
for wrong in "nope 10.0.2.77/24 - -" "$card 10.0.2.777/24 - -" "$card 10.0.2.77 - -" "$card 10.0.2.77/33 - -" \
  "$card 10.0.2.77/24 gate -" "$card 10.0.2.77/24 - 1.1.1.1,x"; do
  # shellcheck disable=SC2086
  hangar-rescue-net static $wrong 2> /dev/null; say "refused $?"
done
for wrong in '' "${cards[0]}"$'\n'"${cards[1]}" "${cards[0]}"$'\n' "nope"$'\n'"${cards[0]}"; do
  hangar-rescue-net static "$wrong" 10.0.2.77/24 - - 2> /dev/null; say "refused $?"
done
hangar-rescue-net static "${cards[1]}" 10.0.3.77/24 - -; say "second-card $?"
hangar-rescue-net static "$card" 10.0.2.77/24 10.0.2.2 10.0.2.3; say "static-set $?"
hangar-rescue-net wait 30; say "static-wait $?"
lines static hangar-rescue-net list
if (exec 3<> /dev/tcp/10.0.2.2/8000) 2> /dev/null; then say "server reached"; else say "server missed"; fi
hangar-rescue-net time 10.0.2.2; say "time-set $?"
for _ in $(seq 40); do case $(hangar-rescue-clock) in synchronized*) break ;; esac; sleep 0.5; done
say "clock $(hangar-rescue-clock)"
hangar-rescue-clock set 2026-02-31 10:00 2> /dev/null; say "clock-refused $?"
hangar-rescue-clock set 2020-01-01 10:00 2> /dev/null; say "clock-refused $?"
hangar-rescue-clock set "$(date -u +%Y-%m-%d)" "$(date -u +%H:%M)"; say "clock-set $?"
# A connection of our own has to show up in the list, or the list proves nothing.
exec 4<> /dev/udp/10.0.2.2/9
lines listening listening
exec 4>&-
hangar-rescue-net dhcp "$card"; hangar-rescue-net wait 30; say "dhcp-again $?"
lines dhcp-again-list hangar-rescue-net list
lines listening listening
say "certificates $(grep -c BEGIN /etc/ssl/certs/ca-certificates.crt)"

for name in $(hangar-rescue-keyboard list | cut -f 1); do hangar-rescue-keyboard set "$name" || say "keyboard-broken $name"; done
hangar-rescue-keyboard set ../x 2> /dev/null; say "keyboard-refused $?"
hangar-rescue-keyboard set $'de\nus' 2> /dev/null; say "keyboard-refused $?"
hangar-rescue-keyboard set de; say "keyboard $?"
printf '\nType: '
say "type now"
IFS= read -r typed; say "typed $typed"
exit 3
