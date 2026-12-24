#!/bin/bash
# What the first console shows: starts the rescue program and, when it ends, asks what to do. The
# program may answer that itself with its exit code; see README.md.
program=/usr/bin/hangar-backup-agent
version=$(cat /usr/share/hangar-rescue/version)
export HOME=/root TERM=linux LANG=C.UTF-8 PATH=/usr/bin:/usr/sbin
export HANGAR_RESCUE=1 HANGAR_RESCUE_VERSION=$version
cd /

# Interrupts are for the program; with "trap ''" it would inherit being deaf to them.
trap : INT QUIT

# Ends the session for good: the program must not start again while the computer goes down.
leave() {
  trap '' INT QUIT
  systemctl "$1"
  exec sleep infinity
}

# In QEMU, and only there, the automatic test reads what happens from the serial port.
note() {
  [ "$(cat /sys/class/dmi/id/sys_vendor 2> /dev/null)" = QEMU ] || return 0
  echo "hangar-rescue: $*" > /dev/ttyS0
}

screen() {
  read -r _ height < <(tr , ' ' < /sys/class/graphics/fb0/virtual_size 2> /dev/null)
  size=16
  [ "${height:-0}" -lt 1000 ] || size=24x12
  [ "${height:-0}" -lt 1600 ] || size=32x16
  setfont -C /dev/tty1 "/usr/share/hangar-rescue/fonts/Uni2-Terminus$size.psf.gz"
}

udevadm settle --timeout=20
screen 2> /dev/null
echo 'Looking for the disks of this computer ...'
# USB disks take a few seconds to appear. The stick itself is one of them: once it is there, the
# others that were there from the beginning should be too. Not for ever: it may be pulled out already.
# A disk that does not answer costs 5 seconds each time, so the clock counts, not the rounds.
end=$((SECONDS + 8))
while [[ $(hangar-rescue-medium) != *$'\tstick'* ]] && [ $SECONDS -lt $end ]; do sleep 0.5; done
udevadm settle --timeout=20
hangar-rescue-keyboard set us 2> /dev/null
# Byte 0x1ec of the boot parameters: what the kernel's start code found (3: Secure Boot is on).
note "secure boot $(od -A n -t u1 -j 492 -N 1 /sys/kernel/boot_params/data 2> /dev/null | tr -d ' ')"

while :; do
  stty sane susp undef quit undef
  printf '\033c'
  note "program starts"
  "$program" rescue
  code=$?
  note "program ended with $code"
  stty sane susp undef quit undef
  case $code in
    10) continue ;;
    11) choice=2 ;;
    12) choice=3 ;;
    *) choice= ;;
  esac
  while [ -z "$choice" ]; do
    printf '\033[0m\n\nHangar Backup Rescue %s has ended (code %s).\n\n' "$version" "$code"
    printf '  1  Start it again\n  2  Restart the computer\n  3  Switch the computer off\n\n'
    printf 'Type 1, 2 or 3 and press Enter: '
    read -r choice || sleep 1
    case $choice in 1 | 2 | 3) ;; *) choice= ;; esac
  done
  case $choice in
    2) leave reboot ;;
    3) leave poweroff ;;
  esac
done
