---
kind: measurement
measured: 2026-12-22
---

# Measurements for 0.1.0: agent and server in one process

Source of the test: `agent/tests/measure.rs` (ignored, a measurement and not a check). Commit
`08f2ea8` plus the new test file, rustc 1.100.0, release build.

Commands:

```sh
cargo test --release -p hangar-backup-agent --test measure -- --ignored --nocapture --exact many_small_files
cargo test --release -p hangar-backup-agent --test measure -- --ignored --nocapture --exact large_files_and_a_copy
```

Machine: Windows 11 Pro (build 26300), AMD Ryzen 9 9900X (12 cores, 24 logical), NVMe-class SSD
(Kingston, NTFS), source, server data and restored copy on the same disk. The agent and the real
server (own TLS, loopback) run in the test process; the production timing of the agent, except
`settle` 5 s instead of 60 s and `poll_min_gap` 50 ms. Trees: noise that does not compress, written
below `tests/.tmp/`. Memory is the peak working set of the whole process (server, agent and test
together), read from the system after each step; it only grows. Times are from the order to the
end of the run as the test sees it (polled every 100 ms). The files are written just before, so
the disk cache is warm. One run each, no repetition [UNVERIFIED variance].

## Many small files (100,000 files of 1 to 8 KiB, 1,000 folders, 439 MiB)

```
running 1 test
platform windows x86_64, 24 logical CPUs, release build
test many_small_files has been running for over 60 seconds
100000 files made in 86.1 s, 439 MiB
  memory after start: peak 16 MiB, now 16 MiB (whole process)
full: Succeeded, 166.4 s; files 100000 folders 1001 bytes 439 MiB; read 100000 files 439 MiB; uploaded 439 MiB; skipped 0; 601 files/s, 2.6 MiB/s of the snapshot
  memory after the full backup: peak 49 MiB, now 38 MiB (whole process)
  server data after the full backup: 456.7 MiB (chunks 444.2 MiB, hangar-backup.db 3.0 MiB, hangar-backup.db-shm 0.0 MiB, hangar-backup.db-wal 3.9 MiB, hangar-backup.lock 0.0 MiB, manifests 0.0 MiB, pages 5.5 MiB)
  list of snapshot 1: 51 pages, 101001 entries, 30.4 MiB as JSON (315 bytes an entry), loaded in 0.21 s
incremental, nothing changed: Succeeded, 12.0 s; files 100000 folders 1001 bytes 439 MiB; read 0 files 0 MiB; uploaded 0 MiB; skipped 0; 8357 files/s, 36.7 MiB/s of the snapshot
  memory after the unchanged incremental run: peak 54 MiB, now 40 MiB (whole process)
incremental, 1 % changed: Succeeded, 11.6 s; files 100000 folders 1001 bytes 439 MiB; read 1000 files 4 MiB; uploaded 4 MiB; skipped 0; 8634 files/s, 37.9 MiB/s of the snapshot
  memory after the changed incremental run: peak 54 MiB, now 43 MiB (whole process)
  server data after three runs: 466.2 MiB (chunks 448.2 MiB, hangar-backup.db 3.1 MiB, hangar-backup.db-shm 0.0 MiB, hangar-backup.db-wal 3.9 MiB, hangar-backup.lock 0.0 MiB, manifests 0.0 MiB, pages 10.9 MiB)
  list of snapshot 3: 51 pages, 101001 entries, 30.4 MiB as JSON (315 bytes an entry), loaded in 0.25 s
restore: 228.0 s; 100000 files, kept 0, failed 0, 0 warnings
  restore speed: 439 files/s
  memory after the restore: peak 54 MiB, now 50 MiB (whole process)
compared 100000 files in 1001 folders (names, contents, times) in 8.9 s: equal
test many_small_files ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 1 filtered out; finished in 642.92s
```

## Large files and a copy (8 files of 256 MiB, 2 GiB; then the same bytes again in another folder)

```
running 1 test
platform windows x86_64, 24 logical CPUs, release build
2048 MiB in 8 files made in 2.3 s
  memory after start: peak 16 MiB, now 16 MiB (whole process)
full: Succeeded, 5.2 s; files 8 folders 2 bytes 2048 MiB; read 8 files 2048 MiB; uploaded 2048 MiB; skipped 0; 2 files/s, 392.1 MiB/s of the snapshot
  memory after the full backup: peak 87 MiB, now 26 MiB (whole process)
  server data after the full backup: 2052.3 MiB (chunks 2048.1 MiB, hangar-backup.db 0.2 MiB, hangar-backup.db-shm 0.0 MiB, hangar-backup.db-wal 3.9 MiB, hangar-backup.lock 0.0 MiB, manifests 0.0 MiB, pages 0.1 MiB)
  server size against the plain size: 1.002
copy made in 1.9 s
full with the copy: Succeeded, 6.1 s; files 16 folders 3 bytes 4096 MiB; read 16 files 4096 MiB; uploaded 0 MiB; skipped 0; 3 files/s, 667.1 MiB/s of the snapshot
  memory after the copy: peak 87 MiB, now 27 MiB (whole process)
  server data after the copy: 2052.4 MiB (chunks 2048.1 MiB, hangar-backup.db 0.2 MiB, hangar-backup.db-shm 0.0 MiB, hangar-backup.db-wal 3.9 MiB, hangar-backup.lock 0.0 MiB, manifests 0.0 MiB, pages 0.1 MiB)
  the copy of 2048 MiB added 0.1 MiB on the server; uploaded 0.0 MiB
restore: 9.9 s; 16 files, kept 0, failed 0, 0 warnings
  memory after the restore: peak 87 MiB, now 39 MiB (whole process)
compared 16 files (names, contents, times) in 1.2 s: equal
test large_files_and_a_copy ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 1 filtered out; finished in 41.84s
```
