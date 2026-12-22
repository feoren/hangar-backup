---
title: "ADR 0005: Image of a whole disk"
type: decision
status: proposed
superseded_by:
tags: [image, agent, server, restore, windows, vss]
sources: []
created: 2026-12-22
updated: 2026-12-22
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
