#!/bin/bash
# Makes the running system in /work/system and the packages beside it. Runs in the Dockerfile.
set -euo pipefail
stick=/stick
work=/work
system=$work/system
units=$system/etc/systemd/system
mkdir -p "$work/debs"
# Every file gets the time of the snapshot: the same input gives the same image.
SOURCE_DATE_EPOCH=$(date -u -d "$(sed -E 's/^(....)(..)(..)T(..)(..)(..)Z$/\1-\2-\3 \4:\5:\6/' <<< "$SNAPSHOT")" +%s)
export SOURCE_DATE_EPOCH
echo "$SOURCE_DATE_EPOCH" > "$work/epoch"
list() { sed -E '/^(#|$)/d' "$1"; }

# --- the packages of the running system ---------------------------------------------------------
# Without the right to mount, which this container does not have, mmdebstrap leaves /proc and /sys
# out; the packages here install without them.
mmdebstrap --mode=root --skip=check/canmount --variant=essential --format=directory \
  --include="$(list $stick/image/packages.txt | paste -sd,)" \
  --aptopt='APT::Install-Recommends "false"' --aptopt='Acquire::Check-Valid-Until "false"' \
  --aptopt='Acquire::Retries "5"' --aptopt='APT::Update::Error-Mode "any"' \
  --customize-hook='cd "$1/var/lib/apt/lists" && sha256sum --strict -c /etc/apt/releases.sha256' \
  --dpkgopt='path-exclude=/usr/share/man/*' --dpkgopt='path-exclude=/usr/share/info/*' \
  --dpkgopt='path-exclude=/usr/share/locale/*' --dpkgopt='path-exclude=/usr/share/bug/*' \
  trixie "$system" - < /etc/apt/sources.list

# --- kernel, drivers and firmware ---------------------------------------------------------------
kernel=$(apt-cache show --no-all-versions linux-image-amd64 | sed -nE 's/^Depends: (linux-image-[^ ]+) .*/\1/p')
[ "$(wc -w <<< "$kernel")" = 1 ] || { echo "not exactly one kernel: $kernel" >&2; exit 1; }
mapfile -t firmware < <(list $stick/image/firmware.txt)
(cd "$work/debs" && apt-get download -q "$kernel" "${firmware[@]}")
dpkg-deb -x "$work"/debs/linux-image-*.deb "$work/kernel"
for deb in "$work"/debs/firmware-*.deb; do dpkg-deb -x "$deb" "$work/firmware"; done
python3 -B $stick/image/kernel.py "$work/kernel" "$work/firmware" "$system" "$work/missing-firmware.txt"

# --- keyboards and fonts ------------------------------------------------------------------------
share=$system/usr/share/hangar-rescue
mkdir -p "$share/keymaps" "$share/fonts"
while IFS=$'\t' read -r name layout variant label; do
  options=(-layout "$layout")
  [ "$variant" = - ] || options+=(-variant "$variant")
  case $layout in *,*) options+=(-option grp:alt_shift_toggle) ;; esac
  ckbcomp "${options[@]}" 2> /dev/null > "$share/keymaps/$name.map"
  [ "$(wc -l < "$share/keymaps/$name.map")" -gt 100 ] || { echo "no keyboard $name" >&2; exit 1; }
  printf '%s\t%s\n' "$name" "$label" >> "$share/keymaps/list"
done < <(list $stick/image/keymaps.txt)
for size in 16 24x12 32x16; do cp "/usr/share/consolefonts/Uni2-Terminus$size.psf.gz" "$share/fonts/"; done

# --- our own files ------------------------------------------------------------------------------
install -m 0755 -t "$system/usr/bin" /input/hangar-backup-agent $stick/system/bin/hangar-rescue-*
install -D -m 0755 $stick/system/session.sh "$system/usr/lib/hangar-rescue/session"
install -m 0644 -t "$units" $stick/system/units/*
(cd $stick/system/etc && find . -type f -exec install -D -m 0644 {} "$system/etc/{}" \;)
install -m 0644 /input/version "$share/version"
echo hangar-rescue > "$system/etc/hostname"
printf '127.0.0.1 localhost hangar-rescue\n::1 localhost\n' > "$system/etc/hosts"
ln -sf /run/systemd/resolve/resolv.conf "$system/etc/resolv.conf"
: > "$system/etc/machine-id"
# The clock never starts before the day of the snapshot (PID 1 and systemd-timesyncd read this).
touch -d "@$SOURCE_DATE_EPOCH" "$system/usr/lib/clock-epoch"

# --- nothing that starts by itself but what the stick needs -------------------------------------
find "$units" -mindepth 1 \( -name '*.wants' -o -name 'dbus-org.*' \) -prune -exec rm -r {} +
ln -sfn /etc/systemd/system/hangar-rescue.target "$units/default.target"
# Generators would look for swap, root and other partitions, for logins and for SSH.
mkdir -p "$system/etc/systemd/system-generators"
for generator in "$system"/usr/lib/systemd/system-generators/*; do
  ln -s /dev/null "$system/etc/systemd/system-generators/${generator##*/}"
done
# pstore and the boot seed would write to the computer's firmware, tpm2 to its security chip.
for unit in getty@.service serial-getty@.service console-getty.service container-getty@.service \
  autovt@.service debug-shell.service emergency.service rescue.service ctrl-alt-del.target \
  systemd-logind.service fstrim.service fstrim.timer systemd-pstore.service \
  systemd-boot-random-seed.service systemd-boot-update.service systemd-bless-boot.service \
  systemd-tpm2-setup.service systemd-tpm2-setup-early.service systemd-rfkill.service \
  systemd-rfkill.socket systemd-growfs@.service systemd-growfs-root.service sleep.target \
  systemd-networkd-wait-online.service dpkg-db-backup.timer; do
  ln -sfn /dev/null "$units/$unit"
done
sed -i 's/^root:[^:]*:/root:*:/' "$system/etc/shadow"
# Nothing of this may have come along with a dependency.
for tool in sshd mdadm lvm dmsetup cryptsetup mkfs.ext4 e2fsck ntfsfix; do
  found=$(find "$system" -name "$tool" -print -quit)
  [ -z "$found" ] || { echo "must not be on the stick: $found" >&2; exit 1; }
done
