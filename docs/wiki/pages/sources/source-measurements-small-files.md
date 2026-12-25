---
title: Measurements for many small files
type: source
tags: [measurement, performance, restore, backup]
sources: []
raw: raw/2026-12-25-measurements-small-files.md
retrieved: 2026-12-25
created: 2026-12-25
updated: 2026-12-25
---

# Measurements for many small files

Own measurement on Windows 11 (Ryzen 9 9900X, NVMe, NTFS), release build, 8,000 files of 1 to
8 KiB, three alternating runs before and after. The machine was busy with other builds. Details in
the raw source.

## Key points
- **Full backup:** 26 to 39 s before, 15 to 16 s after (about 500 to 550 files/s). The server takes
  more small chunks at once and the agent sends more of them.
- **Restore:** 39 to 44 s before, 13 to 14 s after (about 580 to 630 files/s). Small new files are
  written, synced and named on up to 16 threads; each file is still synced before it gets its name.
- **Why it was slow:** every file waits for the disk several times, and both sides waited for one
  file after the other.
- **Unchanged:** large files (1 GiB), incremental runs and memory (peak about 60 MiB).
- **Leftovers:** looking for 17 temporary names costs about 0.18 ms for each folder that was there
  before, against about 1.6 ms for each restored file.

## Significance for Hangar Backup
- Replaces the per-file figures of [[source-measurements-0.1.0]] for backup and restore.
- Not measured: Linux, hard disks, network shares (where 17 lookups a folder may weigh more), a
  real network.

> [!question] Unverified
> Cost of the lookups on a network share.
