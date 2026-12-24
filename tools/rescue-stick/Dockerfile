# The rescue stick: a Debian live system that boots with Secure Boot, runs from memory and starts
# `hangar-backup-agent rescue`. Built by build.sh and tested by test.sh; see README.md.
#
# Everything comes from Debian, frozen at one moment by snapshot.debian.org, and apt checks Debian's
# signatures. To take in security updates raise SNAPSHOT, and with it the digest of the base image.
# No step needs a privileged container: nothing is mounted, no loop device is used.

FROM debian:trixie-slim@sha256:faa19aad47c2bab02ff384beff2e98af8a452d6a089015a639b502e123d48979 AS debian
ARG SNAPSHOT=20261220T000000Z
ENV SNAPSHOT=$SNAPSHOT DEBIAN_FRONTEND=noninteractive LC_ALL=C.UTF-8 TZ=UTC
# Plain HTTP: the image has no certificates yet, and the packages are checked by signature. An old
# snapshot has run past its "Valid-Until", which is the point of it.
RUN set -eu; \
    rm -f /etc/apt/sources.list.d/*; \
    base=http://snapshot.debian.org/archive; \
    printf '%s\n' \
      "deb $base/debian/$SNAPSHOT trixie main non-free-firmware" \
      "deb $base/debian/$SNAPSHOT trixie-updates main non-free-firmware" \
      "deb $base/debian-security/$SNAPSHOT trixie-security main non-free-firmware" \
      > /etc/apt/sources.list; \
    printf '%s\n' 'Acquire::Check-Valid-Until "false";' 'Acquire::Retries "5";' \
      'APT::Install-Recommends "false";' > /etc/apt/apt.conf.d/90rescue; \
    apt-get update -q

FROM debian AS build
RUN apt-get install -y -q mmdebstrap python3-minimal sbsigntool openssl binutils \
      grub-common grub-pc-bin grub-efi-amd64-signed shim-signed xorriso mtools dosfstools \
      squashfs-tools busybox-static kmod cpio xz-utils console-setup console-setup-linux xkb-data
COPY . /stick/
# The program, the licenses of Hangar Backup and the version, put there by build.sh.
COPY --from=input . /input/
RUN bash /stick/image/system.sh
RUN bash /stick/image/iso.sh

# docker build --target iso --output type=local,dest=<folder>
FROM scratch AS iso
COPY --from=build /out/ /

# QEMU with the firmware that has Microsoft's Secure Boot keys enrolled; test.sh runs it.
FROM debian AS test
RUN apt-get install -y -q qemu-system-x86 qemu-utils ovmf python3 python3-virt-firmware \
      e2fsprogs dosfstools fdisk
COPY test/ /test/
ENTRYPOINT ["python3", "-B", "/test/run.py"]
