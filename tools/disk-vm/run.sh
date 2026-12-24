#!/bin/sh
# Runs the tests of the agent that need real disks in a virtual machine (QEMU). The disks are
# image files of the machine; nothing of the computer is opened but /dev/kvm. From the repository:
#   docker run --rm --name hb-e-disks --device /dev/kvm -v "$PWD:/src:ro" rust:1.100.0-trixie \
#     sh /src/tools/disk-vm/run.sh
set -eu

export DEBIAN_FRONTEND=noninteractive
apt-get update -qq
apt-get install -y -qq qemu-system-x86 linux-image-cloud-amd64 busybox-static gdisk e2fsprogs \
    dmsetup kmod cpio >/dev/null

cd /src
# The server is built for the tests and embeds the web interface; any page will do here.
[ -e web/dist/index.html ] || { echo "web/dist is missing: build the web interface first"; exit 1; }
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-/tmp/target}"
cargo test --locked -p hangar-backup-agent --lib --no-run >/tmp/build.log 2>&1 || {
    cat /tmp/build.log
    exit 1
}
test_binary=$(sed -n 's/.*Executable .*(\(.*\))$/\1/p' /tmp/build.log | head -1)

root=/tmp/root
mkdir -p $root/bin $root/usr/sbin $root/proc $root/sys $root/dev $root/tmp $root/mnt $root/run
put() {
    cp -L --parents "$1" $root
    ldd "$1" 2>/dev/null | grep -o '/[^ ]*' | while read -r library; do
        cp -L --parents "$library" $root
    done
}
cp /bin/busybox $root/bin/busybox
for name in sh mount umount sync mkswap swapon swapoff modprobe poweroff mkdir sleep; do
    ln -s busybox $root/bin/$name
done
for tool in sgdisk mke2fs dmsetup; do
    put "$(command -v $tool)"
done
cp /etc/mke2fs.conf --parents $root
put "$test_binary"
cp "$test_binary" $root/bin/agent-tests
kernel=$(ls /boot/vmlinuz-* | tail -1)
version=${kernel#/boot/vmlinuz-}
mkdir -p $root/lib/modules
cp -a /lib/modules/"$version" $root/lib/modules/

cat >$root/init <<'INIT'
#!/bin/sh
export PATH=/bin:/usr/sbin:/usr/bin:/sbin
mount -t proc proc /proc
mount -t sysfs sys /sys
mount -t devtmpfs dev /dev
for module in virtio_pci virtio_blk ext4 dm_mod; do modprobe $module; done
sleep 1
if HANGAR_DISK_MACHINE=1 /bin/agent-tests --ignored --nocapture virtual_machine; then
    echo HANGAR-VM-PASSED
else
    echo HANGAR-VM-FAILED
fi
poweroff -f
INIT
chmod +x $root/init
(cd $root && find . | cpio -o -H newc --quiet | gzip -1) >/tmp/initramfs.gz

disks=""
for disk in A:64 B:64 C:96 SMALL:32; do
    name=${disk%:*}
    truncate -s "${disk#*:}M" /tmp/$name.img
    disks="$disks -drive file=/tmp/$name.img,format=raw,if=none,id=$name"
    disks="$disks -device virtio-blk-pci,drive=$name,serial=HBTEST-$name"
done
accel=""
[ -w /dev/kvm ] && accel="-enable-kvm -cpu host"
# shellcheck disable=SC2086
timeout 900 qemu-system-x86_64 $accel -m 2048 -smp 2 -nographic -no-reboot \
    -kernel "$kernel" -initrd /tmp/initramfs.gz -append "console=ttyS0 quiet panic=-1" \
    $disks | tee /tmp/vm.log
grep -q HANGAR-VM-PASSED /tmp/vm.log
