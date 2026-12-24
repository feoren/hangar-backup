# Rescue stick

Builds `hangar-backup-rescue-amd64.iso`: a Debian live system that starts
`hangar-backup-agent rescue` on the first console. For people who use it:
[docs/rescue-stick.md](../../docs/rescue-stick.md).

```sh
# The agent for Linux x86_64, linked statically
docker build -f server/Dockerfile --target linux-agent --output type=local,dest=tests/.tmp/agent .

bash tools/rescue-stick/build.sh --agent tests/.tmp/agent/hangar-backup-agent-linux-x86_64 \
  --version 0.2.0 --out tests/.tmp/rescue --sources
bash tools/rescue-stick/test.sh tests/.tmp/rescue --real

# The thorough test, with a program that looks at the system from inside
bash tools/rescue-stick/build.sh --test-program --version 0.2.0 --out tests/.tmp/rescue-test
bash tools/rescue-stick/test.sh tests/.tmp/rescue-test
```

Docker is all that is needed, the test also needs `/dev/kvm` (Docker Desktop on Windows has it). No
container is privileged, so none sees the disks of the machine it runs on.

## How it is made

| File | What it does |
| --- | --- |
| `Dockerfile` | the moment of Debian everything comes from (`SNAPSHOT`), build and test containers |
| `image/releases.sha256` | the signed indexes of that moment; any other ends the build |
| `image/system.sh`, `packages.txt` | the running system, and what must not start in it |
| `image/kernel.py`, `modules.txt`, `firmware.txt` | which drivers and firmware |
| `image/iso.sh`, `init`, `grub.cfg`, `sources.txt` | checks the signatures, the bootable image, its list of sources |
| `image/sources.sh` | with `--sources`: the source code of all packages on the stick |
| `system/` | the files of the running system: session on the console, helpers, units |
| `test/` | the machine in QEMU and the test program |

GRUB loads the whole system into memory, inside the initial ramdisk. Linux therefore never searches
the disks of the computer for the stick, which would mean mounting them. The kernel on the stick has
no driver for ext4, XFS, NTFS, FAT, LVM or software RAID; the build stops when one gets in, and when
a signed part is missing or not signed by the key the shim trusts.

The same input gives the same image, byte for byte.

**Never publish the image without its `.sources.tar`** of the same build. Many packages are under the
GPL, which asks for their source code. The archive holds the source packages of everything on the
stick, from the same moment of Debian and with their checksums checked, and these scripts. From
1.9 GB on it comes in parts, `.sources.tar.01` and so on, because GitHub takes files below 2 GiB.

**Security updates:** raise `SNAPSHOT` in the `Dockerfile` (a moment listed on
<https://snapshot.debian.org>) and the digest of the base image before each release, write the new
`image/releases.sha256`, then run both tests. Dependabot does not watch this folder: it would raise
the digest without the moment.

```sh
# Bash. Look at the dates it prints: security and updates are at most a few days older than the moment.
moment=20261220T000000Z
for suite in debian/trixie debian/trixie-updates debian-security/trixie-security; do
  url=snapshot.debian.org/archive/${suite%/*}/$moment/dists/${suite#*/}/InRelease
  curl -fsSL "https://$url" -o InRelease
  grep ^Date: InRelease >&2
  echo "$(sha256sum < InRelease | cut -c 1-64)  ${url//\//_}"
done > tools/rescue-stick/image/releases.sha256
rm InRelease
```

## What the program finds

It is `/usr/bin/hangar-backup-agent rescue`, as root, with the first console (`/dev/tty1`) as input
and output, UTF-8, at least 100 by 37 characters; only where BIOS gives no
graphics, 80 by 25.

Environment: `HANGAR_RESCUE=1`, `HANGAR_RESCUE_VERSION`, `TERM=linux`, `LANG=C.UTF-8`, `HOME=/root`,
`PATH=/usr/bin:/usr/sbin`.

What its exit code does:

| Code | Then |
| --- | --- |
| 10 | it starts again at once |
| 11 | the computer restarts |
| 12 | the computer switches off |
| any other, also a crash | a menu in English: start again, restart, switch off |

Helpers in the `PATH`. They end with 0, with 2 for a wrong argument (reason on standard error):

| Command | What it does |
| --- | --- |
| `hangar-rescue-keyboard list` | lines `name<TAB>label` |
| `hangar-rescue-keyboard set <name>` | at once, for the console; `us` at the start |
| `hangar-rescue-net list` | a line per wired card, tabs between: name, hardware address, cable (`1` or `0`), driver, addresses with commas, gateways with commas |
| `hangar-rescue-net wait [seconds]` | until a card has an address and a gateway; 1 when the time (30) is over |
| `hangar-rescue-net static <card> <address>/<bits> <gateway or -> <name servers with commas or ->` | a fixed address, IPv4 or IPv6 |
| `hangar-rescue-net dhcp <card>` | back to DHCP, which every card starts with |
| `hangar-rescue-net time <server or ->` | another time server, `-` for the usual ones |
| `hangar-rescue-clock` | `synchronized` or `unverified`, then the time in UTC |
| `hangar-rescue-clock set <YYYY-MM-DD> <HH:MM>` | sets the clock of the stick in UTC, not that of the computer; 2 also for a time before the day of `SNAPSHOT` |
| `hangar-rescue-medium` | the disks that are never a target, a line each: `path<TAB>stick` or `path<TAB>unreadable`; takes up to 5 seconds when a disk does not answer |

- **Never offer a disk that `hangar-rescue-medium` prints**, and ask it again each time the disks are
  listed: USB disks appear late, and the stick may be plugged in again. It goes by the name of the
  file system, `HBRESCUE`, so it also finds the stick of another version. `unreadable` means that the
  disk gave an error or no answer, so nobody knows whether it is the stick: name it to the user as
  broken, do not offer it. When the command itself fails, offer no disk at all.
- Certificates: `/etc/ssl/certs/ca-certificates.crt`. Name servers: `/etc/resolv.conf`.
- `synchronized` means that a time server answered, not that the time can be trusted: the answer is
  not signed, and anybody on the network can give it. Never show it as checked or safe.
  `unverified` means that no time server answered. The clock then is the computer's, which Windows
  keeps in local time, and at least that of the day of `SNAPSHOT`.
- The console shows Latin (all European languages and Turkish), Greek and Cyrillic letters, frames
  `─│┌┐└┘├┤`, blocks `█░▒` and arrows. It cannot show Japanese, Chinese, Korean, Arabic, Hebrew,
  Indic and Thai letters, emoji and `✓`. Every letter in the ten other languages of `web/src/i18n/`
  is there.
- Ctrl+C reaches the program, Ctrl+Z, Ctrl+\ and Ctrl+Alt+Del do nothing.
- Everything the program writes to a file is in memory, at most half of it, and is gone afterwards.
