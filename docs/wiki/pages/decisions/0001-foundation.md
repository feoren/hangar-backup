---
title: "ADR 0001: Foundation of Hangar Backup"
type: decision
status: accepted
superseded_by:
tags: [scope, architecture, storage, encryption, agent, web]
sources: []
created: 2026-12-13
updated: 2026-12-13
---

# ADR 0001: Foundation of Hangar Backup

## Context
The owner's request (2026-12-13): a server in Docker, a web interface that manages and controls
everything, one agent each for Windows, Linux and macOS, and full, incremental and differential
backups. Data is encrypted, and the admin may do everything. The project belongs to the Hangar
family and follows Hangar Drive's structure.

Points marked **(owner)** are the owner's words. Everything else is the recommendation this project
starts with; change it here when a better reason turns up.

## Options
1. **Who can read the backups:** only the devices (end-to-end, like Hangar Drive), or the server
   too, which keeps everything encrypted on disk.
2. **How the three kinds are stored:** archives with a chain (restoring needs the full backup and
   every later part), or a store of unique chunks with a complete file list per backup.
3. **Agent:** a desktop app per platform, or one background program controlled from the web.
4. **Who keeps the schedule:** the server starts the jobs, or the agent does.

## Decision
- **The server may read, the disk may not.** Encrypted on the way and at rest; the admin sees and
  restores every file in the web interface **(owner)**. The server holds the key. Consequence: whoever
  takes over the running server or gets disk and key together can read the backups. The key
  therefore lives in its own volume (`/config`), apart from the backups (`/data`), and the web
  interface asks the admin to save it as a recovery key.
- **Unique chunks, complete lists.** Files are cut by content into chunks of 256 KiB to 4 MiB
  (about 1 MiB), identified by SHA-256 and stored once, compressed and then encrypted. Every snapshot
  lists all files. Each one restores on its own, and deleting an old one never breaks a newer one.
- **The kinds decide what is read again:**

  | Kind | Reads | Compared with |
  | --- | --- | --- |
  | Full | every file | nothing |
  | Incremental | files whose size or times changed | the last successful backup |
  | Differential | files whose size or times changed | the last successful full backup |

  Without a backup to compare with, the run is a full one; until step 5 of [[0002-roadmap]] every
  run is. Because equal chunks are stored once, a
  full backup costs reading time, hardly any disk space; the web interface says so in plain words.
- **File names are data too.** File lists are stored as encrypted pages, never as plain text in the
  database. Jobs, device names and the chosen paths are settings and stay readable in SQLite.
- **One agent program, no window.** `hangar-backup-agent` runs as a service (Windows service,
  systemd, launchd). It connects to the server, never the other way round, so no port is opened on
  a device. One invite from the web interface connects it.
- **The agent keeps the schedule** in the device's own time zone and catches up once after a missed
  time. Manual runs, folder browsing and restores reach it as commands over a long poll.
- **TLS without a domain.** The server makes its own certificate at the first start; the invite
  carries its fingerprint and the agent accepts exactly that one. Behind a reverse proxy with a
  public certificate the normal check applies. The agent refuses plain HTTP except to loopback.
  The certificate lies in `/config/server.pem` and never changes by itself: whoever loses that
  folder restores the master key with the recovery key, but has to invite every device again.
  The protection of every agent is as good as the admin's first visit: whoever stands in between
  then can exchange the invites as well. So log and README ask to compare the fingerprint first.
- **aws-lc-rs instead of ring** for TLS, unlike Hangar Drive: its key exchange (X25519MLKEM768)
  also withstands a later quantum computer, and rustls advises against ring since 0.23.48.
- **One admin account.** The first visit needs the setup code from the server's log, so nobody else
  can claim a fresh server. Password with Argon2id, session cookie `HttpOnly` and `SameSite=Strict`.
  Who lost the password needs access to the server itself: `reset-password` leads back to the setup
  and leaves devices and backups alone.
- **Tokens and codes** are 256 random bits (the setup code 80, because it is typed), and the
  database knows only their SHA-256. Guessing is limited per address and altogether.
- **Stack:** Rust workspace (axum, SQLite through sqlx) as in Hangar Drive, React 19 and TypeScript
  strict for the web interface, built into the server's image. License MIT like Hangar Drive.

## Formats (version 1)
- Chunk file `chunks/<first two hex digits>/<name>`: version byte, 24 byte random nonce,
  XChaCha20-Poly1305 over the zstd-compressed bytes, with the version byte and the name as
  associated data. The keys are derived from the master key with HKDF-SHA-256 and a label per
  purpose.
- The name is HMAC-SHA-256 of the chunk's id with a key of its own, not the id itself: the plain
  SHA-256 would tell whoever steals the disk which known files are in the backups. The sizes of the
  chunk files stay visible, and with public cutting rules the sizes of a large known file are
  almost a fingerprint. So the cutting rules get a seed from the master key, the same for every
  device of a server: the cuts are not public, and equal files of two devices still share chunks.
  It does not hide everything: a file below 256 KiB is one chunk, and its compressed size shows.
  The exact lengths in the database are masked with a key for the same reason.
- File list pages are JSON, stored the same way below `pages/`, with keys of their own, so a backed
  up file can never take the place of a page. Unchanged pages of two snapshots take space once. A
  page has at most 64 MiB, which limits a single file to 700,000 chunks or about 700 GB; a larger
  one is skipped with a warning.
- SQLite (`hangar-backup.db`) knows runs, the names of their pages and how many a snapshot has, so
  a missing page is an error and never looks like the end of the list. Whether a chunk is there,
  only the files tell. The database knows which device sent which chunk and its length: a device
  learns about no others and can name no others in a file list, otherwise it could ask for the
  files of another one or fetch them through a snapshot of its own. Equal chunks of two devices are
  stored once all the same; they only travel twice.
- Every chunk a page names must be there with its length when the page arrives, and nothing is
  deleted while a run is running, so a snapshot with all its pages is complete. Damage only reading
  finds: a full run has the server read every chunk it names, and asks for damaged ones again. An
  incremental run takes over what the last one had, damage included, until the next full one.
- Warnings and messages of a run name files, so they are stored encrypted beside the pages. The
  path a run works on is only kept in memory.
- A run cut off by the end of the server has failed. Its chunks stay until the next sweep, so the
  next run sends only what is missing.
- `/config/master.key` holds the recovery key as text: `HBK1-` and groups of four hex digits, 32
  byte key and 4 byte checksum. Saving it is copying this file, restoring is writing it back.
- The database remembers which key it belongs to. With a missing or wrong key, or with backups but
  no database, the server does not start and changes neither key nor database nor backups, instead
  of starting anew.
- A chunk counts as stored only after it was written to a temporary file, synced and renamed.
- Deleting marks every chunk of the remaining snapshots and sweeps the rest, never while a backup
  runs: a running one relies on chunks no finished snapshot names yet. A starting backup stops the
  sweep, and one unreadable file list stops it before anything is deleted.

## Non-goals of version 1
Images of whole disks and bare-metal restore, databases and mail servers, several admins or roles,
copies to cloud storage, a desktop app.

## Consequences
- Open files on Windows need Volume Shadow Copy; until that is built they are reported as skipped.
- An entry keeps path, kind, modification time, on Unix mode, owner and group as numbers, on Windows
  read-only, hidden and system. Creation times and hard links (as links) are not kept.
- A path of the job that is itself a link, empty, excluded or gone gives a warning, and a drive that
  vanishes during a run never looks like deleted files: an unplugged drive must not become a good
  backup that later pushes real ones out. On Windows a folder exchanged for another one of the
  same name goes unnoticed: its number is only to be had with unsafe code.
- Access lists, extended attributes and alternate data streams are not kept in version 1; the
  documentation must say so.
- Losing the key means losing the backups: the reminder in the web interface stays until the admin
  saved it.
- A device's token may add backups but must not delete or read those of another device.
- Losing the database means losing the list of snapshots, although the encrypted pages are still
  there. Worse, with an **older copy** of the database the next sweep deletes every newer snapshot.
  Before the sweep is ever called (step 7 of [[0002-roadmap]]) each snapshot therefore gets an
  encrypted manifest beside its pages, which the sweep compares and from which the database can be
  rebuilt. It also shows when somebody swapped pages in the database. Turning back disk and
  database together stays unnoticed.
- The admin can write files to every device through a restore, so the admin session is the most
  valuable secret of the system.

## Evidence
- `crates/hangar-backup-protocol` (wire types with tests) and `docs/http-api.md` (routes).
- `server/src/store/` with its tests and `server/tests/store.rs`: damaged, cut, missing and swapped
  files, wrong keys, a lost database, runs that start during a sweep.
- `agent/` with `agent/tests/real_server.rs`: agent and real server together, contents, names, times
  and modes compared after a backup, healing of a damaged chunk, a server restart during a run.
- `server/src/admin.rs`, `devices.rs`, `attempts.rs`, `tls.rs`, `serve.rs` and
  `server/tests/access.rs`: sign-in, invites and tokens over real TLS connections.

> [!question] Unverified
> - Chunk size and speed on real data, and memory of the sweep with millions of chunks: measure
>   before the first release.
> - That size and times alone reveal every change on all three platforms (tools that reset the
>   modification time); the inode change time or the file index may be needed as well.
