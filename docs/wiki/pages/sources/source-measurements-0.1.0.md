---
title: Measurements for 0.1.0
type: source
tags: [measurement, performance, memory, dedup]
sources: []
raw: raw/2026-12-22-measurements-0.1.0.md
retrieved: 2026-12-22
created: 2026-12-22
updated: 2026-12-22
---

# Measurements for 0.1.0

Own measurement with `agent/tests/measure.rs`: the agent against the real server in one process on
Windows 11 (Ryzen 9 9900X, SSD, NTFS), release build, synthetic trees of noise below
`tests/.tmp/`. One run each, warm disk cache. Full output in the raw source.

## Key points
- **100,000 small files (1 to 8 KiB, 439 MiB):** full backup 166 s (601 files/s, 2.6 MiB/s),
  restore 228 s (439 files/s). The cost is per file, not per byte. Names, contents and times of
  all 100,000 files came back equal.
- **Incremental, nothing changed:** 12.0 s (8,357 files/s), no file read. **1 % changed
  (1,000 files):** 11.6 s, exactly those 1,000 files read and uploaded (4 MiB).
- **The earlier list an incremental run loads:** 101,001 entries on 51 pages, 30.4 MiB as JSON
  (315 bytes an entry), 5.5 MiB stored per snapshot on the server (pages, compressed and
  encrypted); reading all pages from the store takes 0.21 to 0.25 s. The agent loads it page by
  page ([[0001-foundation]]), so its memory does not grow with the list.
- **Memory (whole process: server, agent and test together):** peak 49 MiB after the full backup
  of 100,000 files, 54 MiB after the incremental runs and the restore; 87 MiB after backing up and
  restoring 4 GiB in 16 large files. No growth with the number of files that matters at this size.
- **2 GiB in 8 large files:** full backup 5.2 s (392 MiB/s), restore 9.9 s for 4 GiB written.
  Server: 2,052 MiB for 2,048 MiB of noise (factor 1.002, no compression gain on noise).
- **Dedup:** a second copy of the same 2 GiB in another folder added 0.1 MiB on the server and
  uploaded 0 bytes; the full run that read 4 GiB took 6.1 s (667 MiB/s).
- Server growth for three runs of the small-file job: 466 MiB against 457 MiB after the first;
  each further snapshot costs about 5.5 MiB of pages plus changed chunks.

Newer figures for many small files: [[source-measurements-small-files]].

## Significance for Hangar Backup
- Nothing is unreasonably slow or large for 0.1.0. The slowest part is per-file overhead of a full
  backup and a restore (about 1.7 and 2.3 ms a file on a fast local disk); a home folder with
  millions of small files would take hours, and a network link adds to it [UNVERIFIED: not
  measured over a real network].
- Memory is bounded by the page size of the list, which supports the choice of lists in pages
  ([[0001-foundation]]).
- Not measured: Linux and macOS, hard disks, a real network, files in the millions, several
  agents at once, the browser interface on a large snapshot.
- Step 10 of [[0002-roadmap]]: measurements done.
