#!/bin/bash
# Makes the bootable image and the files beside it from /work. Runs in the Dockerfile.
set -euo pipefail
stick=/stick
work=/work
system=$work/system
iso=$work/iso
out=/out
label=HBRESCUE   # at most 11 characters: a FAT stick has to be able to carry it too
name=hangar-backup-rescue-amd64
SOURCE_DATE_EPOCH=$(cat $work/epoch)
export SOURCE_DATE_EPOCH
version=$(cat /input/version)
mkdir -p "$iso/boot/grub" "$iso/EFI/BOOT" "$iso/live" "$iso/licenses" "$out"

# --- the signed parts, checked ------------------------------------------------------------------
# A missing or badly signed part ends the build: without this the stick would start only on
# computers without Secure Boot and nobody would notice here.
shim=/usr/lib/shim/shimx64.efi.signed
mok=/usr/lib/shim/mmx64.efi.signed
grub=/usr/lib/grub/x86_64-efi-signed/gcdx64.efi.signed
kernel=$(echo $work/kernel/boot/vmlinuz-*)
for part in "$shim" "$mok" "$grub" "$kernel"; do
  [ -s "$part" ] || { echo "a signed part is missing: $part" >&2; exit 1; }
done
# Microsoft's signature on the shim. The test boots it with Microsoft's keys, which is the proof.
sbverify --list "$shim" 2> /dev/null > $work/shim-signatures
grep -E '^ - .*CN=Microsoft (Corporation UEFI CA 2011|UEFI CA 2023)$' $work/shim-signatures \
  || { echo "the shim is not signed by Microsoft" >&2; exit 1; }
# Debian's signature on the rest, with the key this very shim trusts: struct { size of db, size of
# dbx, offset of db, offset of dbx }, then the certificate.
objcopy -O binary --only-section=.vendor_cert "$shim" $work/vendor.bin
read -r size _ offset _ < <(od -A n -t u4 -N 16 $work/vendor.bin)
dd if=$work/vendor.bin of=$work/debian.der iflag=skip_bytes,count_bytes skip="$offset" count="$size" status=none
openssl x509 -inform der -in $work/debian.der -out $work/debian.pem
[ "$(openssl x509 -in $work/debian.pem -noout -subject)" = "subject=CN=Debian Secure Boot CA" ] \
  || { echo "the shim does not carry Debian's key" >&2; exit 1; }
for part in "$mok" "$grub" "$kernel"; do
  sbverify --cert $work/debian.pem "$part" > $work/verified 2>&1 || true
  grep -qx 'Signature verification OK' $work/verified \
    || { echo "not signed by Debian: $part" >&2; exit 1; }
  echo "signed by Debian: ${part##*/}"
done

# --- what is on it, with sources and licenses ---------------------------------------------------
format='${Package}\t${Version}\t${Architecture}\t${source:Package}\t${source:Version}\t${Built-Using} ${Static-Built-Using}\n'
{
  dpkg-query --admindir="$system/var/lib/dpkg" -W -f "$format"
  for deb in $work/debs/*.deb; do dpkg-deb --show --showformat="$format" "$deb"; done
  # Copied out of the packages of this container.
  dpkg-query -W -f "$format" busybox-static console-setup console-setup-linux grub-common grub-efi-amd64-signed \
    grub-pc-bin shim-signed shim-helpers-amd64-signed xkb-data
} | sed -E 's/[ \t]+$//' | LC_ALL=C sort -u > $work/packages
{
  # The tag of a release does not name the build: v0.2.0 for 0.2.0-231.
  tag=v$(sed -E 's/-[0-9]+$//' <<< "$version")
  sed "s/@VERSION@/$version/g; s/@TAG@/$tag/g; s/@SNAPSHOT@/$SNAPSHOT/g" $stick/image/sources.txt
  printf 'package\tversion\tarchitecture\tsource package\tsource version\tbuilt using\n'
  cat $work/packages
  echo
  cat $work/missing-firmware.txt
} > "$iso/SOURCES.txt"
while IFS=$'\t' read -r package _; do
  text=
  for root in "$system" $work/kernel $work/firmware ""; do
    if [ -s "$root/usr/share/doc/$package/copyright" ]; then
      text=$root/usr/share/doc/$package/copyright
      break
    fi
  done
  [ -n "$text" ] || { echo "no license text for $package" >&2; exit 1; }
  cp -L "$text" "$iso/licenses/$package.txt"
done < $work/packages
cp -rL "$system/usr/share/common-licenses" "$iso/licenses/common"
cp /input/LICENSE "$iso/licenses/hangar-backup.txt"
cp /input/THIRD_PARTY_LICENSES.md "$iso/licenses/hangar-backup-third-party.md"

# --- the system in one file, inside the initial ramdisk -----------------------------------------
# GRUB loads all of it into memory. So Linux never has to look for the stick on the disks of the
# computer, and the stick can be pulled out once it has started.
mkdir -p $work/initrd/{bin,modules,proc,sys,dev,medium,memory,system}
mksquashfs "$system" $work/initrd/system.squashfs -quiet -no-progress -no-exports -no-xattrs \
  -comp zstd -Xcompression-level 19 -b 1M -wildcards \
  -e 'usr/share/doc' 'usr/share/common-licenses' 'usr/share/lintian' 'var/cache/*' 'var/log/*' \
  'var/lib/apt' 'var/lib/dpkg/*-old' 'tmp/*' 'run/*' 'dev/*' 'etc/*-'
(cd $work/initrd && sha256sum system.squashfs > system.sha256)
cp /usr/bin/busybox $work/initrd/bin/busybox
install -m 0755 $stick/image/init $work/initrd/init
release=$(ls "$system/usr/lib/modules")
number=10
for module in loop squashfs overlay; do
  while read -r _ file; do
    number=$((number + 1))
    # The signature of a module is behind its bytes, inside the compression.
    xz -dc "$file" > "$work/initrd/modules/$number-$(basename "$file" .xz)"
  done < <(modprobe -d "$system/usr" -S "$release" --show-depends "$module" | grep '^insmod')
done
find $work/initrd -exec touch -h -d "@$SOURCE_DATE_EPOCH" {} +
(cd $work/initrd && find . | LC_ALL=C sort | cpio --quiet --reproducible -R 0:0 -o -H newc) > "$iso/live/initrd"
cp "$kernel" "$iso/live/vmlinuz"

# --- boot loaders -------------------------------------------------------------------------------
# The file GRUB finds the stick by: only this very build has it.
id=$(cat "$iso/live/initrd" "$iso/live/vmlinuz" /input/version | sha256sum | cut -c 1-32)
echo "$version $SNAPSHOT" > "$iso/live/$id"
sed "s/@ID@/$id/g; s/@VERSION@/$version/g" $stick/image/grub.cfg > "$iso/boot/grub/grub.cfg"
cat > $work/find.cfg <<EOF
search --no-floppy --file --set=root /live/$id
set prefix=(\$root)/boot/grub
configfile \$prefix/grub.cfg
EOF
cp /usr/share/grub/unicode.pf2 "$iso/boot/grub/"
# UEFI: the names the firmware and the shim look for.
cp "$shim" "$iso/EFI/BOOT/BOOTX64.EFI"
cp "$grub" "$iso/EFI/BOOT/grubx64.efi"
cp "$mok" "$iso/EFI/BOOT/mmx64.efi"
# BIOS: GRUB in one piece, from a stick (boot_hybrid.img) and from a DVD (El Torito).
grub-mkimage -O i386-pc-eltorito -o "$iso/boot/grub/bios.img" -p /boot/grub -c $work/find.cfg \
  biosdisk iso9660 part_msdos part_gpt fat search search_fs_file normal configfile linux gzio echo \
  test true all_video vbe vga gfxterm font halt reboot minicmd sleep
find "$iso" $work/find.cfg -exec touch -h -d "@$SOURCE_DATE_EPOCH" {} +
truncate -s 8M $work/efi.img
mkfs.fat --invariant -i 48425253 -n "$label" $work/efi.img > /dev/null
mmd -i $work/efi.img ::/EFI ::/EFI/BOOT ::/boot ::/boot/grub
mcopy -m -i $work/efi.img "$iso"/EFI/BOOT/* ::/EFI/BOOT/
mcopy -m -i $work/efi.img $work/find.cfg ::/boot/grub/grub.cfg

xorriso -as mkisofs -quiet -r -J -joliet-long -V "$label" -o "$out/$name.iso" \
  --grub2-mbr /usr/lib/grub/i386-pc/boot_hybrid.img --protective-msdos-label \
  -partition_offset 16 --mbr-force-bootable \
  -append_partition 2 C12A7328-F81F-11D2-BA4B-00A0C93EC93B $work/efi.img -appended_part_as_gpt \
  -c /boot/boot.cat \
  -b /boot/grub/bios.img -no-emul-boot -boot-load-size 4 -boot-info-table --grub2-boot-info \
  -eltorito-alt-boot -e '--interval:appended_partition_2:::' -no-emul-boot \
  "$iso"

size=$(stat -c %s "$out/$name.iso")
[ "$size" -lt 600000000 ] || { echo "the image has grown to $size bytes" >&2; exit 1; }
cp "$iso/SOURCES.txt" "$out/$name.sources.txt"
(cd "$out" && sha256sum "$name.iso" > "$name.sha256")
find "$out" -exec touch -d "@$SOURCE_DATE_EPOCH" {} +
echo "$name.iso: $size bytes"
