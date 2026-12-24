#!/bin/sh
# Inside the privileged container: a FAT stick made of a file, on a loop device of its own.
# Only that device is ever touched: a privileged container also sees the machine's real ones.
set -eu
image=/work/stick.img
mkdir -p /work /mnt/usb
truncate -s 256M "$image"
mkfs.vfat -n HBSTICK "$image" >/dev/null
device=$(losetup --find --show "$image")
cleanup() {
    umount /mnt/usb 2>/dev/null || true
    losetup --detach "$device"
}
trap cleanup EXIT
losetup --associated "$image" | grep -q "^$device:" || { echo "not our loop device" >&2; exit 1; }
mount -t vfat -o utf8 "$device" /mnt/usb
export HB_USB=/mnt/usb
export HB_USB_REMOUNT="umount /mnt/usb && mount -t vfat -o utf8 $device /mnt/usb"
/target/hardening/removable --ignored --exact a_usb_stick_with_fat --nocapture
