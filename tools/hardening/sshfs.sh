#!/bin/sh
# Inside the client container: the folder of the SSH server, mounted with sshfs as a user would.
set -eu
mkdir -p /mnt/ssh
mount_it="sshfs -o IdentityFile=/keys/id,StrictHostKeyChecking=no,UserKnownHostsFile=/dev/null root@hb-e-sshd:/srv /mnt/ssh"
tries=0
until $mount_it 2>/dev/null; do
    tries=$((tries + 1))
    [ "$tries" -lt 50 ] || { $mount_it; exit 1; }
    sleep 0.2
done
trap 'fusermount3 -u /mnt/ssh' EXIT
export HB_SSHFS=/mnt/ssh
export HB_SSHFS_REMOUNT="fusermount3 -u /mnt/ssh && $mount_it"
/target/hardening/removable --ignored --exact a_drive_over_sshfs --nocapture
