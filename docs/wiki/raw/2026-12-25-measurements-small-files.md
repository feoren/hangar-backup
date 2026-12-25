# Measurements: many small files, before and after working on several files at once

Own measurement, 2026-12-25.

- Machine: Windows 11 Pro build 26300, Ryzen 9 9900X, NVMe (Kingston), NTFS.
- Toolchain: rustc 1.100.0, release build.
- Version: 0.2.0 under development.
- Command: `HANGAR_MEASURE_FILES=8000 <measure executable> --ignored --nocapture --exact many_small_files`
  (`agent/tests/measure.rs`, agent and real server in one process).
- Tree: 8,000 files of 1 to 8 KiB in 81 folders, 35 MiB of noise, below `tests/.tmp/`.
- Other builds ran on the machine at the same time (load 60 to 100 %), so single runs scatter.
  Before and after were run alternating, three times each. Every run compared names, contents and
  times of what was restored.

## Full backup and restore (seconds, files per second)

| Run | Full before | Full after | Restore before | Restore after |
| --- | --- | --- | --- | --- |
| 1 | 39.4 (203) | 16.0 (499) | 43.4 (184) | 12.9 (620) |
| 2 | 25.8 (310) | 15.4 (519) | 39.1 (205) | 12.7 (630) |
| 3 | 35.0 (229) | 14.6 (548) | 43.9 (182) | 13.9 (576) |

- Peak memory of the whole process: 46 to 58 MiB before, 50 to 61 MiB after.
- Unchanged incremental run (1.8 to 2.3 s) and second full backup (1.8 to 5.8 s on both sides):
  no difference beyond the scatter.

## After the rework of the same day

Bounded waits for the temporary names, threads started before the files, three restore runs:
12.8, 12.1 and 15.0 s, peak 51 to 60 MiB; full backup 11.9, 15.5 and 22.6 s on the same runs.

## Large files

`HANGAR_MEASURE_MIB=1024`, `--exact large_files_and_a_copy`, two runs each: full backup 4.9 and
4.0 s before, 5.0 and 3.3 s after; restore 6.2 and 6.0 s before, 6.8 and 6.0 s after.

## Where the time went before

Measured with temporary instrumentation in the same setup: the server needed 22 ms for a chunk,
15.5 ms of it waiting for its turn to write; the agent wrote one file after the other at 4.1 ms a
file.

## Cost of looking for leftovers

A restore removes the 17 temporary names in every folder that was there before. Measured with a
small program: `symlink_metadata` on names that are not there, in a folder of 100 files, 1,000
rounds: 8 to 12 microseconds for one name, 175 to 187 microseconds for 17.
