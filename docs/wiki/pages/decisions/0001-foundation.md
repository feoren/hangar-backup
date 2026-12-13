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
  (about 1 MiB), named by SHA-256 and stored once, compressed and then encrypted. Every snapshot
  lists all files. Each one restores on its own, and deleting an old one never breaks a newer one.
- **The kinds decide what is read again:**

  | Kind | Reads | Compared with |
  | --- | --- | --- |
  | Full | every file | nothing |
  | Incremental | files whose size or times changed | the last successful backup |
  | Differential | files whose size or times changed | the last successful full backup |

  Without a backup to compare with, the run is a full one. Because equal chunks are stored once, a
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
- **One admin account.** The first visit needs the setup code from the server's log, so nobody else
  can claim a fresh server. Password with Argon2id, session cookie `HttpOnly` and `SameSite=Strict`.
- **Stack:** Rust workspace (axum, SQLite through sqlx) as in Hangar Drive, React 19 and TypeScript
  strict for the web interface, built into the server's image. License MIT like Hangar Drive.

## Formats (version 1)
- Chunk file `objects/<first two hex digits>/<id>`: version byte, 24 byte random nonce,
  XChaCha20-Poly1305 over the zstd-compressed bytes, with the version byte and the id as associated
  data. The key is derived from the master key with HKDF-SHA-256 and a label per purpose.
- File list pages are stored the same way under the id of their own content, so unchanged pages of
  two snapshots take space once.
- A chunk counts as stored only after it was written to a temporary file, synced and renamed.
- Deleting marks every chunk of the remaining snapshots and sweeps the rest, never while a backup
  runs: a running one relies on chunks no finished snapshot names yet.

## Non-goals of version 1
Images of whole disks and bare-metal restore, databases and mail servers, several admins or roles,
copies to cloud storage, a desktop app.

## Consequences
- Open files on Windows need Volume Shadow Copy; until that is built they are reported as skipped.
- Access lists, extended attributes and alternate data streams are not kept in version 1; the
  documentation must say so.
- Losing the key means losing the backups: the reminder in the web interface stays until the admin
  saved it.
- A device's token may add backups but must not delete or read those of another device.
- The admin can write files to every device through a restore, so the admin session is the most
  valuable secret of the system.

## Evidence
- `crates/hangar-backup-protocol` (wire types with tests) and `docs/http-api.md` (routes).

> [!question] Unverified
> - Chunk size and speed on real data, and memory of the sweep with millions of chunks: measure
>   before the first release.
> - That size and times alone reveal every change on all three platforms (tools that reset the
>   modification time); the inode change time or the file index may be needed as well.
