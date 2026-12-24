---
title: "ADR 0005: Image of a whole disk"
type: decision
status: accepted
superseded_by:
tags: [image, agent, server, restore, windows, vss]
sources: []
created: 2026-12-22
updated: 2026-12-25
---

# ADR 0005: Image of a whole disk

## Context
Step 11 of [[0002-roadmap]] **(owner, 2026-12-15)**: a full backup of a disk as an image, later ones
with the changed blocks only, and two ways back: from a boot stick that writes the disk back without
the installed system, and single drives, folders and files out of the image while the system runs.
The agent already has a service with system rights (step 8) and Windows shadow copies (step 9,
`agent/src/shadow/`).

What the platforms offer (sources under Evidence):

- Windows reads a volume consistently through a shadow copy. The EFI system partition cannot be part
  of a shadow copy set and has to be read from the live volume. A set holds up to 64 volumes; all
  volumes of one disk belong into one set so that they fit together.
- `FSCTL_GET_VOLUME_BITMAP` tells used clusters, needs a volume handle and administrator rights and is
  outdated as soon as the volume is written to.
  > [!question] Unverified
  > Whether it works on the device of a shadow copy.
- Windows has no public interface that tracks changed blocks of a physical computer; Veeam ships a
  filter driver of its own, and by default reads the volume again and compares.
  > [!question] Unverified
  > That no such interface exists; only Veeam's own driver is documented.
- Proxmox Backup stores block images in fixed chunks (4 MiB) indexed by position; unchanged blocks
  hash the same and are not sent again.
- Debian's official live images boot with Secure Boot through the signed shim; a stick built with
  `live-build` is signed only if every signed binary was found, otherwise it is silently unsigned.
- The `ntfs` crate (0.4.0, MIT or Apache-2.0, no `unsafe`) reads NTFS through any `Read + Seek`, but
  not compressed or encrypted files, reparse points or security descriptors.
- Windows PE needs a license from Microsoft for a recovery medium.

## Options
1. **Changed blocks:** a filter driver of our own, the USN journal, or reading the whole volume again
   and sending only blocks whose hash the server does not know.
2. **Boot stick:** Windows PE, a Debian live system, Alpine or Buildroot.
3. **Files out of the image:** the `ntfs` crate over the stored blocks, a VHDX to attach, or Linux
   `ntfs3` on the stick.

## Decision
Version 1 of the image, in this order; every slice ends with a restore that compares the whole
image byte for byte, in a virtual disk under `tests/.tmp/` or a VM, never on a real disk of the owner.

1. **Scope:** Windows, GPT, NTFS, the disk that holds the running system. Other disks, MBR, Linux and
   macOS later. macOS likely never: the system volume of a current Mac is sealed by Apple.
2. **Backing up:** all NTFS volumes of the disk in one shadow copy set; the EFI system partition and
   partitions without a shadow copy read raw from the live disk; the partition table and disk
   identity (`IOCTL_DISK_GET_DRIVE_LAYOUT_EX`) kept beside the blocks. Crash consistent, like the file
   backups of [[0001-foundation]]; writers follow with the application consistent copies of step 9.
3. **Blocks:** fixed blocks of 1 MiB at their place in the volume, stored as chunks in the existing
   store; an image is a list of chunk ids per partition. Every run reads every block again and sends
   only blocks the server does not know: no driver, no journal that can miss a change, and the same
   rule as the files: "a backup counts only when it restores". Blocks of zeros are kept as such,
   without a chunk. Reading only used clusters is left for later, after it is measured.
4. **Encryption:** a BitLocker volume is read unlocked, through the shadow copy, so the image holds
   the files in the clear and lies under the server's encryption, which the admin can read
   (**(owner)** [[0001-foundation]]: the admin may do everything). A locked volume ends the run with
   an error that names its drive. After a restore BitLocker has to be turned on again; the interface
   says so.
5. **Way back from the stick:** a Debian live system with the signed shim, GRUB and kernel, the agent
   in a restore mode, wired network only, built in CI and tested with Secure Boot under OVMF. The
   target disk must be the same size or larger; the stick checks that before it writes, asks the
   admin to confirm the disk by model, size and serial number, and writes the partition table first,
   then the blocks, then checks every block by its hash.
6. **Files out of the image:** the server reads the stored image with the `ntfs` crate over a reader
   that fetches blocks by position, with a small cache; browsing and downloading reuse the pages of
   step 6. Files the crate cannot read are shown with a warning, never as empty files. The parser
   reads data an agent sent and is fuzzed before release.
7. **Later:** used clusters only, a journal to read less, a smaller target disk, other hardware with
   drivers added, WLAN on the stick, VHDX export, Linux images, other disks.

### Slice 1: block image of one source (built 2026-12-22)
Backs up and writes back the image of one file or device, byte for byte checked. No shadow copy, no
partition table, no stick yet. The web interface (2026-12-22) offers it for files only: a drive as
source is refused in the form until one was backed up, written back and compared on each system, and
the form says that nothing may write to the file meanwhile, since there is no shadow copy.

- **An image is the content of a job, not a run kind.** `JobSettings.image: Option<ImageSettings
  { source }>` is fixed for the job's life like the method (changing it is 409 `content`). Reason: the
  kind of a run (full, incremental, differential) says what it builds upon, and an image never builds
  upon anything, since every run reads everything again; a run kind would leave two meaningless
  values and let a schedule ask for them. An image job has no `paths` or `excludes`, only full
  schedules, and its runs are always `Full` without baseline or resumes. Runs and snapshots tell
  themselves apart by their job (`Run.image`).
- **Block list.** `ImagePage { page, parts, first, blocks }`: parts have a byte length, blocks are
  1 MiB (the last of each part shorter, so lengths are implied), each a chunk id or zeros (`null`).
  A page holds at most 16384 blocks (16 GiB), so 1 TiB is 64 pages; at most 128 parts and 2^26
  blocks (64 TiB). Every page carries the parts and its `first` block, so sweep, adopt, rebuild and
  restore read any page alone.
- **Storage.** Pages are sealed JSON in the same page store and `run_pages` table as file lists,
  told apart by the first byte (`[` files, `{` image). No migration, manifests unchanged;
  `run_pages.files` counts blocks, so retention's soundness check works as it is. The store reads
  both through `Listing`; sweep, retention, adopt and rebuild name the chunks of an image via
  `refs()`, so nothing an image names is swept.
- **Checks on upload.** Same parts on every page, `first` equal to the next expected block, page
  numbers without gaps, no block past the image, only chunks this device sent with the length of the
  block, and no snapshot until every block is covered. File and image page routes do not mix (409
  `wrong_list`).
- **Agent.** `image::read` reads the source in 1 MiB blocks, zero blocks get no chunk, the rest go
  through the existing uploader (`missing_chunks`), repeated data in a short window is sent once.
  A regular file or block device is accepted; the Windows device length uses
  `IOCTL_DISK_GET_LENGTH_INFO`. [UNVERIFIED] on a real device: only files are tested.
- **Restore.** `Action::RestoreImage` and `POST /snapshots/{id}/restore-image` with an explicit
  absolute target. **Only files are written in this slice; a device (`\\.\...`, `/dev/...`, any
  special file) is refused by the agent** (`TargetError::Device`), because writing to one without a
  lock, a mount check and protection of the system disk could destroy the running system. An
  existing target needs `overwrite`, must be a regular file at least as large as the image, may not be
  a link (not followed), and may not be a source being read (agent registry by what the name leads
  to, case-insensitive on Windows; server by name, 409 `in_use`).
  - The folder is opened with `place::resolve` like a file restore (links only where nobody else
    could have put them) and held open; every name is used inside it. The image is written to
    `<name>.hangar-backup-image.tmp` in that folder, always, also over an existing file; it is created
    for the agent's user alone (Unix mode 0600, Windows protected DACL for SYSTEM, administrators and
    the owner, given at creation by `CreateFileW` and shared neither for deleting nor renaming),
    synced, read back block by block against the list through the held folder, and only then moved: a new file with no-replace (`RENAME_NOREPLACE` or link, `MoveFileExW` without
    replacing), an existing one only if it is still the file that was looked at (same key). A larger
    existing file keeps the bytes behind the image (they are copied into the new file). Any
    difference or failure removes the temporary file and leaves what was there. No folder is made.
  - Read-back goes through the page cache of the OS, so it proves what the OS returns, not what the
    hardware stored. [UNVERIFIED] on Linux and macOS (Unix branches written to the same pattern as
    the file restore, tested on Windows only unless noted in the report).
- **Source.** The folder is resolved the same way and the file opened by its name without following a
  link (Unix `O_NOFOLLOW`, Windows reparse points refused); names under `/dev/` and `\\.\` are
  devices and opened as given (non-blocking, no controlling terminal; on Unix only a block device is
  accepted there), since `/dev/disk/by-id/...` are links by design. Pipes and other special files
  under a plain name are refused without being waited for. The owner of the
  parent folder is not checked: with the last name never followed, a link put there cannot lead the
  agent anywhere.
- **What a later slice needs for devices as target:** lock and dismount the volumes on Windows
  (`FSCTL_LOCK_VOLUME`, `FSCTL_DISMOUNT_VOLUME`) and open the disk exclusively on Linux (`O_EXCL` on
  a block device) after checking `/proc/self/mountinfo`; refuse the disk that holds the running
  system always; compare the identity of the disk with what the admin chose, an `expect { len,
  serial }` in the order, instead of a path that may name another disk after a reboot; and identity
  comparison of "target is source" by device id and inode or volume serial and file index instead
  of by name.
- **Compatibility.** Feature `image` in `AGENT_FEATURES`; an agent without it is not given image
  jobs or orders, and creating such a job for it is 409 `unsupported`.
- **Left for later slices:** VSS, stick, drives in the interface, browsing files out of an image (see slice 2).

### Slice 2: the disk with its partitions (2a built 2026-12-22, 2b planned)
Slice 2 splits where the machine in use decides: what needs no operating system call and no
administrator is built and tested (2a); what needs a shadow copy and a real or virtual disk is
planned (2b) and marked [UNVERIFIED] until it has run on a machine that may do it. The machine the
slice was built on has no administrator rights, a stopped shadow copy service and no Hyper-V module,
so no virtual disk could be attached here: nothing of 2b ran.

**Decision: the image of a disk stays every byte of the disk in order** (one part, blocks of 1 MiB,
slice 1). The partition table, the EFI system partition, the reserved partition, the gaps and the
backup table at the end are bytes of that disk; reading them raw and restoring the whole disk brings
the table back with the blocks, so no second place keeps the layout and nothing can disagree with
it. What slice 2 changes is **where the bytes of a block are read from**, not the format or the wire.

2a, built (`agent/src/disk.rs`, unit tests with synthetic disks, no wire change):
- **Partition table from the bytes**, not from `IOCTL_DISK_GET_DRIVE_LAYOUT_EX`: the same on every
  system, testable on a file, and checked as a restore would depend on it. GPT (sector 512 or 4096):
  signature, both checksums (CRC-32), the header at sector 1, usable sectors inside the disk, list
  size limits, record, header and list outside the usable sectors, every partition inside the
  usable sectors, no overlap. MBR: no overlap, inside the disk and after the record, `0xEE` without
  a GPT is an error. Limits of 2a: an MBR is read in sectors of 512 bytes, and the logical
  partitions inside an extended partition are not followed (the extended partition is read from
  the disk as it is); 2b has to settle both before a run uses the plan. A first sector that is the boot sector of a volume, or data,
  has no table and is read as it is. A table that is there and wrong is an error, never a guess; the
  caller decides whether to read raw instead.
- **Plan** (`plan`): the disk cut into stretches that cover all of it; only an NTFS partition (type
  basic data and `NTFS    ` in its first sector) is read from a volume, EFI, reserved, other file
  systems and gaps from the disk.
- **`Blocks`**: what an image is read from (`Source` and the following). `Composite` reads each
  stretch from its source: a volume that is shorter than its partition gives the rest from the disk;
  a read error is an error. `Used` leaves free clusters unread: `is_free` makes `image::read` store
  zeros for a block that holds only free clusters, without reading it. A cluster the map does not
  know is read. The restored volume then has zeros where the free space was, which is the same file
  system, not the same bytes: slice 2 compares the used clusters and the whole disk outside
  volumes byte for byte.
- `volume_clusters` (Windows): `FSCTL_GET_NTFS_VOLUME_DATA` and `FSCTL_GET_VOLUME_BITMAP` read into
  `Clusters`. Not measured here: opening a volume for reading needs an administrator.
  > [!question] Unverified
  > Whether `FSCTL_GET_VOLUME_BITMAP` works on the device of a shadow copy (the open question
  > above). If it does not, a volume is read whole; a bitmap of the live volume is never used for a
  > shadow copy, since it is out of date as soon as the volume is written to.

2b, planned, in this order, each with the test that decides it:
1. **Which volume is which partition:** `FindFirstVolumeW` and `IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS`
   (disk number, starting offset equals the partition's offset, length equals). A partition without a
   volume (not mounted, BitLocker locked: first sector `-FVE-FS-` is already told by the sniff) ends
   the run with an error that names the partition number, never a raw copy that looks like success.
2. **One shadow set** for all NTFS volumes of the disk, through `agent/src/shadow/windows.rs`: a
   `Snapshot` made from volume roots that gives the device path of each, released when the run ends.
3. **Opening** `\\?\GLOBALROOT\Device\HarddiskVolumeShadowCopyN` for reading, size by
   `IOCTL_DISK_GET_LENGTH_INFO`, then `Used` with the bitmap of that device, or the volume whole
   where the bitmap is refused.
4. **The job:** a field on `ImageSettings` (for example `disk`), validation (disk sources only),
   a feature in `AGENT_FEATURES`, `docs/http-api.md`, `web/src/api.ts`.
5. **Tests on a virtual disk** under `tests/.tmp/` only: `CreateVirtualDisk` and `AttachVirtualDisk`
   (administrator), partition and format with `diskpart` run from an argv array, write files, back up,
   write the image to a second virtual disk (needs the device target of a later slice) and compare
   the disk outside volumes byte for byte and the volumes by `chkdsk` and by the files. Without
   administrator rights these tests are skipped and say so; `HANGAR_REQUIRE_VSS` makes a skip a
   failure on the runner.
6. **Measurements to file as a source:** the bitmap on a shadow copy, the time of a shadow copy for a
   used disk, how many blocks the bitmap saves on a typical system disk.

### Slice 3: whole disks, files out of them, rescue stick (built 2026-12-24 for 0.2.0)
2b was built with these changes to the plan. What the user sees is in `docs/agent.md` (Whole disks)
and `docs/rescue-stick.md`; here is only why.

- **A disk is an identity, never a path:** serial number and size, on Windows without a serial number
  an EUI-64 or NAA identifier. Two disks that cannot be told apart cannot be chosen. A path may name
  another disk after a restart, and a restore to the wrong disk cannot be taken back.
- **Doubt closes.** When anything of the computer does not answer (a volume, a drive, the mount table),
  nothing is offered as a target and the backup of a disk fails.
- **Linux came along, but only for disks not in use**, held exclusively for the run. There is no
  consistent copy of a mounted file system without LVM or btrfs, and an inconsistent image that looks
  like success breaks the first rule. macOS stays out.
- **The table is wiped first and written last**, so a restore that breaks off leaves nothing that
  starts. Every block is read back past the cache of the system.
- **The sector size is stored with the image**; a target with another one is refused.
- **The stick has a code of its own** instead of the password: once, one hour, one computer, reading
  only. The code carries the start of the certificate's fingerprint, so a false server gets nothing.
- **The stick** is Debian 13 with the signed shim, runs from memory, mounts nothing, has no login and
  no open port. Its packages come from a pinned snapshot, which a release refuses when it is too old.
- **Files out of an image** are read in the server process by the `ntfs` crate, bounded in memory,
  time and places. The crate is hardly maintained; a process of its own for it stays an idea.
- **The admin only** opens and restores images: an image holds every byte of a computer, also what the
  file backups leave out.

Tested: virtual machines under QEMU with Secure Boot (backup, stick, same and larger disk, start of
the restored system, server gone meanwhile, wrong certificate), a small Linux as the system.
> [!question] Unverified
> The stick on real computers; the way back of a Windows system disk; BitLocker; the backup of a
> Windows disk with shadow copies outside the CI runner.

## Consequences
- An image run reads the whole disk every time: a few minutes for a fast NVMe disk, much longer for
  a hard disk; the job's schedule has to allow for that, and the interface shows the progress.
- The stick is a delivery of its own, with a Linux kernel to keep patched and GPL licenses to ship
  with it.
- Wire types, `docs/http-api.md` and `web/src/api.ts` gain the kind "image", the partition table and
  the block lists.
- Compressed NTFS files cannot be fetched one by one in version 1; the whole image still restores.

## Evidence
Collected 2026-12-22, not yet measured here:

- [FSCTL_GET_VOLUME_BITMAP](https://learn.microsoft.com/en-us/windows/win32/api/winioctl/ni-winioctl-fsctl_get_volume_bitmap)
- [Volume Shadow Copy Service](https://learn.microsoft.com/en-us/windows-server/storage/file-server/volume-shadow-copy-service)
- [VSS automated system recovery](https://learn.microsoft.com/en-us/windows/win32/vss/using-vss-automated-system-recovery-for-disaster-recovery)
- [Veeam, changed block tracking driver](https://helpcenter.veeam.com/docs/agentforwindows/userguide/backup_cbt_driver.html)
  and [default tracking](https://helpcenter.veeam.com/docs/agentforwindows/userguide/backup_cbt_default.html)
- [Veeam, BitLocker](https://helpcenter.veeam.com/docs/agentforwindows/userguide/bitlocker.html)
- [Proxmox Backup, technical overview](https://pbs.proxmox.com/docs/technical-overview.html)
- [Debian, Secure Boot](https://wiki.debian.org/SecureBoot),
  [debian-live list 2025/01](https://lists.debian.org/debian-live/2025/01/msg00012.html)
- [ntfs crate](https://github.com/ColinFinck/ntfs)
- [AttachVirtualDisk](https://learn.microsoft.com/en-us/windows/win32/api/virtdisk/nf-virtdisk-attachvirtualdisk)

To measure before slice 2: the bitmap on a shadow copy device, whether the shadow copy holds the end
of the volume with the backup boot sector, read and hash speed with 1 MiB blocks, and whether a
crash consistent image of Windows boots.
