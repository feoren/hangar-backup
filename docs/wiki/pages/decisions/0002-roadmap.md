---
title: "ADR 0002: Order of work up to 0.1.0"
type: decision
status: accepted
superseded_by:
tags: [roadmap, release]
sources: []
created: 2026-12-13
updated: 2026-12-22
---

# ADR 0002: Order of work up to 0.1.0

## Context
The repository starts with the wire types, a server that only answers its health check, an agent
that only names its version and an empty web page. Each step below ends with something that runs.

## Options
Server, agent and web one after the other, or thin slices through all three.

## Decision
Thin slices, in this order:

1. **Store:** master key, encrypted chunk store, SQLite with migrations, sweep; tested with damaged,
   missing and swapped chunks. **Done 2026-12-13** (`server/src/store/`). No route uses it yet; the
   sweep is called from step 7 on.
2. **Sign-in and devices:** setup code, password, session, invites, device tokens, own certificate.
   **Done 2026-12-13** on the server; the web interface sets up, signs in and out. Invites, devices
   and the recovery key follow there with step 6, the agent's side with step 3.
3. **First backup:** agent connects, full backup of one folder, finish check on the server.
   **Done 2026-12-13.** Jobs are made through the HTTP API until step 6. Measured is nothing yet:
   a full run makes the server read everything it names, and every chunk is flushed on its own.
4. **First restore:** to a folder and to the original place; single file as a download in the
   browser. From here on every change is tested with a restore. **Done 2026-12-13**, ordered through
   the HTTP API until step 6; the rules are in [[0001-foundation]]. macOS is built for but untested.
5. **Incremental and differential**, warnings for unreadable files, resume after a broken line.
   **Done 2026-12-14**, ordered through the HTTP API until step 6; the rules are in
   [[0001-foundation]]. A run that the device's own shutdown ended is not started again by itself:
   the schedule of step 7 does that.
6. **Web interface:** overview, devices, jobs with folder picker and schedule, history, browsing and
   restoring snapshots, storage, settings; 12 languages. **Done 2026-12-14**, without the schedule
   and retention: their fields come with step 7, until then the job form says that backups start by
   hand. Deleting a snapshot says that the space comes back later.
   The sign-in's reviews left for this step: an invite for `localhost` works on no other computer,
   so the interface has to warn; the focus goes to the heading after signing in. For restores: say
   before overwriting what that means, and show failed files before restored ones; one that ends
   early should also say which files had failed until then. An order that cannot be read must not
   block the device's other commands.
7. **Schedule and retention** with the sweep. A full backup from time to time belongs to every
   suggestion: other kinds cannot see every change on Windows. First the manifests of
   [[0001-foundation]]: without them the sweep deletes snapshots an older database does not
   know. An empty or incomplete snapshot must not push good ones out, and a run that ignores its
   cancel must not block the sweep for good. **Done 2026-12-15**; the rules are in
   [[0001-foundation]].
8. **Services:** Windows service, systemd, launchd; installation in one step on each platform
   ([[0004-setup-download]]: an installer for Windows, one line for Linux and macOS). With
   system rights: walk folders by handle (`openat`) when backing up, and on Windows when restoring
   too ([[0001-foundation]]), warn when a target folder on Windows was there already and others may
   change it, protect the access file with an access list on
   Windows and check its owner, start helper programs by their full path. **Done 2026-12-16** for
   Windows and Linux; on Linux the installation itself and on macOS everything is untested. The rules
   are in [[0001-foundation]]. Still open: the warning about a target folder others may change, a check
   of who owns the access file, files that a user's program holds back with an oplock and that slow a
   run on Windows (shadow copies of step 9 help), and hard links to files of others.
9. **Windows shadow copies.** Built 2026-12-18 (`agent/src/shadow/`): a file that another program
   holds open without sharing, or with a locked range, is read from a shadow copy of the Volume
   Shadow Copy Service, bound by hand, context `FILE_SHARE_BACKUP`. It is made at the first locked
   file, once per run, for the volumes of the job's paths, tried again while another program makes
   a set, and released when the run ends. Only locked files are read from it: the real path comes
   from the walk's own checks, the copy is opened name by name without links and compared with the
   live file by its number and its count of names. Without administrator or system rights the file
   is skipped with a warning that gives the reason; the memory files of Windows are passed over. The
   real shadow copy is tested on the Windows CI runner only (`HANGAR_REQUIRE_VSS=1`). **Done 2026-12-18**: the first
   such run on `windows-latest` made, read and released a real shadow copy. Still open: application consistent copies with writers, and volumes mounted
   below a folder of a job (their locked files are skipped with a warning).
10. **Release:** tests for a full disk and for a download damaged in the middle; one slow client must
    not hold the only place for large pages, nor a few the places for answers; an attempt limit
    that cannot keep the admin out (behind Docker Desktop all clients share one address; a cookie
    for known browsers with a count of its own); a backup of a USB stick (vfat) and of sshfs under
    Linux, whose files may have no lasting numbers, so a run could take them for lost; a file
    replaced between looking and opening should be looked at once more; a half filled job form that
    survives the end of the session; security review,
    self-hosting guide, measurements (also of the file list an incremental run loads), signed
    packages, also because an administrator installs the agent from a folder with downloads.
    **Built 2026-12-22:** minimum rates instead of fixed places for slow clients, a signed cookie
    that gives a known browser a count of its own, 507 for a full disk or database with nothing half
    written, a download that breaks off when a chunk is damaged, file numbers not trusted on FAT,
    exFAT, FUSE, SMB and 9p, a file replaced before it is opened looked at once more, the job form
    kept across the end of a session, a security review with its fixes (retention counted by the
    server, `keep_last` keeps 14 days, trusted proxies, chunks written anew on first sending, HSTS)
    and the [self-hosting guide](../../../self-hosting.md) with a tested backup of the server itself.
    Measured 2026-12-22 ([[source-measurements-0.1.0]]): about 600 small files a second backed
    up and 440 restored, 390 MiB/s for large ones, an unchanged incremental run of 100 000 files in
    12 s; the cost is per file. Still open: signed packages (needs a code signing certificate), and vfat and sshfs
    measured on a real device.
11. **Image of a whole disk (owner, 2026-12-15):** a full backup as an image, later ones with the
    changed blocks only, and two ways back: from a boot stick that starts without the operating
    system, connects to the server and writes the disk back; and single drives, folders and files
    out of the image while the system runs. Needs the service with system rights (step 8) and shadow
    copies (step 9). Format, platforms and how the stick is made: [[0005-disk-image]], proposed 2026-12-22.
    **Slice 1 built 2026-12-22:** block image of one file or device, back up and write back with
    byte-for-byte check, retention and sweep aware; no VSS, partition table, stick or interface yet.
    **Slice 2a built 2026-12-22:** partition table read from the bytes, plan of the disk, free
    clusters left unread, bitmap call (Windows); shadow copy and virtual-disk tests planned as 2b.

## Consequences
Server, agent and web can be worked on in parallel once the wire types are fixed for a slice. A
change of the wire types is agreed first, in `crates/hangar-backup-protocol` and `docs/http-api.md`.

## Evidence
[[0001-foundation]].
