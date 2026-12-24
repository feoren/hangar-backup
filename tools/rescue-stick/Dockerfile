# The rescue stick: a Debian live system that boots with Secure Boot, runs from memory and starts
# `hangar-backup-agent rescue`. Built by build.sh and tested by test.sh; see README.md.
#
# Everything comes from Debian, frozen at one moment by snapshot.debian.org, and apt checks Debian's
# signatures. To take in security updates raise SNAPSHOT, and with it the digest of the base image and
# image/releases.sha256; see README.md, "Security updates".
# No step needs a privileged container: nothing is mounted, no loop device is used.

FROM debian:trixie-slim@sha256:faa19aad47c2bab02ff384beff2e98af8a452d6a089015a639b502e123d48979 AS debian
ARG SNAPSHOT=20261220T000000Z
ENV SNAPSHOT=$SNAPSHOT DEBIAN_FRONTEND=noninteractive LC_ALL=C.UTF-8 TZ=UTC
# Plain HTTP: the image has no certificates yet, and the packages are checked by signature. An old
# snapshot has run past its "Valid-Until", which is the point of it; so that nobody on the way can
# hand out an even older one, the signed indexes have to be exactly those of releases.sha256.
COPY image/releases.sha256 /etc/apt/releases.sha256
RUN set -eu; \
    rm -f /etc/apt/sources.list.d/*; \
    base=http://snapshot.debian.org/archive; \
    printf '%s\n' \
      "deb $base/debian/$SNAPSHOT trixie main non-free-firmware" \
      "deb $base/debian/$SNAPSHOT trixie-updates main non-free-firmware" \
      "deb $base/debian-security/$SNAPSHOT trixie-security main non-free-firmware" \
      > /etc/apt/sources.list; \
    printf '%s\n' 'Acquire::Check-Valid-Until "false";' 'Acquire::Retries "5";' \
      'APT::Update::Error-Mode "any";' \
      'APT::Install-Recommends "false";' > /etc/apt/apt.conf.d/90rescue; \
    apt-get update -q; \
    cd /var/lib/apt/lists; \
    [ "$(ls -- *_InRelease | wc -l)" = 3 ]; \
    sha256sum --strict -c /etc/apt/releases.sha256

FROM debian AS build
RUN apt-get install -y -q mmdebstrap python3-minimal sbsigntool openssl binutils \
      grub-common grub-pc-bin grub-efi-amd64-signed shim-signed xorriso mtools dosfstools \
      squashfs-tools busybox-static kmod cpio xz-utils console-setup console-setup-linux xkb-data
COPY image/ /stick/image/
COPY system/ /stick/system/
# The program, the licenses of Hangar Backup and the version, put there by build.sh.
COPY --from=input . /input/
RUN bash /stick/image/system.sh
RUN bash /stick/image/iso.sh

# docker build --target iso --output type=local,dest=<folder>
FROM scratch AS iso
COPY --from=build /out/ /

# The source code of what is on the stick: docker build --target sources
FROM debian AS source-code
COPY . /stick/
COPY --from=input . /input/
COPY --from=build /out/hangar-backup-rescue-amd64.sources.txt /work/SOURCES.txt
# GitHub takes files below 2 GiB.
ARG SOURCES_LIMIT=1900000000
RUN bash /stick/image/sources.sh /work/SOURCES.txt /out "$SOURCES_LIMIT"

FROM scratch AS sources
COPY --from=source-code /out/ /

# QEMU with the firmware that has Microsoft's Secure Boot keys enrolled; test.sh runs it.
FROM debian AS test
RUN apt-get install -y -q qemu-system-x86 qemu-utils ovmf python3 python3-virt-firmware \
      e2fsprogs dosfstools fdisk
COPY test/ /test/
ENTRYPOINT ["python3", "-B", "/test/run.py"]
