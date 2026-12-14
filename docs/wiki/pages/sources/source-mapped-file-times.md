---
title: Times of files mapped into memory
type: source
tags: [file-system, change-detection, windows, linux]
sources: []
raw: raw/2026-12-14-mapped-file-times.md
retrieved: 2026-12-14
created: 2026-12-14
updated: 2026-12-14
---

# Times of files mapped into memory

Own measurement: a program changes a file through a memory mapping, waits, changes it again and
closes it. Do the modification time and the second time (`ctime`, `ChangeTime`) tell?

## Key points
- **Windows 11 (build 26300), NTFS:** no. Neither write changes either time, also not 45 seconds
  after the file was closed.
- **Linux 6.18 (WSL 2), ext4:** the first write does. A second one 5 seconds later does not, one
  70 seconds later does: the system notes a page again only after it was written to the disk.

## Significance for Hangar Backup
- A file counts as unchanged later only if its last change was a minute old when it was read
  ([[0001-foundation]]).
- On Windows only a full backup sees such writes while the size stays the same, so a schedule needs
  full backups too ([[0002-roadmap]]).

> [!question] Unverified
> macOS, network drives and other file systems.
