---
title: "ADR 0002: Order of work up to 0.1.0"
type: decision
status: accepted
superseded_by:
tags: [roadmap, release]
sources: []
created: 2026-12-13
updated: 2026-12-25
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
   are in [[0001-foundation]]. **Rest built 2026-12-22**, all of it tested without administrator
   rights:
   - *Target folder others may change (Windows):* a folder that was there before a restore, and the
     folder the admin chose, is asked who may do what with it (`real::exposure`, the access list
     read from the open handle). It is named in the result's warnings, with the first path and the
     count, when somebody besides the system, the administrators, the TrustedInstaller and the
     agent's user may write, append, delete, delete what is in it, or change its rules, or when
     somebody else owns it (an owner can always change the rules). A warning and no abort, as on
     Unix, because the admin chose the target; what is denied to somebody is not weighed against
     what is allowed, which can only be too strict. Folders the restore makes are private anyway.
   - *Access file:* the file is made with its rules from the first moment (system, administrators,
     the user who made it) and not with what the folder above hands on. Made by an elevated
     administrator it is made as the administrators' (`O:BA`), because the service runs as the
     system and trusts only the system, the administrators and itself, and a file owned by one
     single administrator (UAC off, built-in administrator) would keep it from starting for good;
     without the right to do so (`ERROR_INVALID_OWNER`) it belongs to the user who made it, which is
     the one who runs the agent. The elevated case needs administrator rights to test and has an
     ignored test. At every start of the agent, and when an installation would keep an existing
     connection, `Access::check_protected` and `Access::load_protected` open the file once, never
     through a link, look at that handle and read from it, and look at the folder it lies in as
     well. **The start is refused** when it is a link, when somebody besides the system, the
     administrators and the agent's user owns it or may change it, or when its folder belongs to
     somebody else or others may change what is in it (they could replace the file). Decided so,
     and not only warned, because whoever can change the file names the server that gets all data
     and gives the agent, which runs as the system, its orders; a refused start costs one visible
     failure, a warning would cost the machine. A file others may read (the token) is made private
     again on the same handle (Windows: the rules of a new file, Unix: mode 0600), and only logged
     when that is not possible. Connecting again writes a new file and so repairs the rest. Unix:
     root or the agent's user must own file and folder and neither group nor others may write.
     `Access::save` makes a missing folder private on Windows. An installation that keeps a
     connection first runs `Access::take_over`: a file of an old installation (UAC off, the
     built-in administrator) belongs to the one user who installed it, whom the installing token
     trusts but the service does not. If the owner is exactly the user of the installing token
     (`may_take_over`, compared as SID text), nobody else can change the file, and its folder is
     closed, owner and rules are set to the administrators' on the handle that was looked at
     (opened with `WRITE_OWNER`); any other owner stays refused. The elevated way has an ignored
     test and is `[UNVERIFIED]` on a machine without administrator rights.
   - *Oplocks:* a program that holds a file with an oplock is asked to let go when the agent opens
     the file, and the open waits for its answer. Measured: with a holder that never answers the
     open did not return in over ten minutes, so any user could stall a whole run with files of
     their own; this was a gap. The wait is now cut off after 10 s (`real::bounded`: a thread that
     calls `CancelSynchronousIo`, repeated until it hits), the file counts as held by another
     program, and so goes the way of step 9 (shadow copy, else a warning with the reason). Because
     10 s for each of very many such files is hours, all cut-off waits while one path of a job is
     read (one `Within`, made per path of the job) share a budget of 60 s, after which every open
     waits 20 ms at most and a held file is told at once. The same cut-off covers replacing and removing a name and opening a file for reading
     in a restore or an image (`Dir::open_file`). A restore has a budget of its own, shared by all
     the folders it opens (`place::Budget`, the same sum as above); an image takes one per call.
     Tests: `read::tests` and `place::windows::tests`; with a holder that answers late the file is
     read whole and equal; twelve files that nobody gives up take about the budget and not twelve
     times the patience, for reading and for twelve replaced target files in two folders.
   - *Target folder, handed-on rules:* for a folder, the rules that are only handed on to what is
     made in it (inherit-only for files or subfolders) count as well, because what a restore makes
     there gets them; the creator-owner entry is trusted. Whether others may read is not warned
     about. A restore believes the marker of an interrupted earlier restore only in a folder that
     others may not write in.
   - *Hard links:* reading is no gap: a second name needs the right to write the file's attributes
     (tested), so nobody can lead the agent to a file of somebody else that they could not change,
     and what is read is stored under the path of the name. Restoring writes a new file and
     replaces the name, never the content behind it (tested with a second name of a file). One gap
     was found and closed: to replace a read-only file Windows needs the mark off, which belongs
     to the file and not the name, so a second name of a read-only file of somebody else lost its
     mark; now a file with more than one name is left alone and the entry fails with a warning.
   Still open of step 8: nothing on Windows that does not need administrator rights.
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
    **N3 of the release review, 2026-12-22:** cookies do not tell ports apart, so every HTTPS
    service on the same host name receives the session cookie. Over HTTPS it is now
    `__Host-hangar_backup_session` (the known browser's `__Secure-hangar_backup_browser`); the
    names without prefix are no longer read there and are taken away at sign-in, migration 0009
    ends every earlier session, and the self-hosting guide and `SECURITY.md` ask for a host name of
    its own. Binding the session to the address was rejected: a service on the same host replays
    from a trusted proxy's address and may name any client in `X-Forwarded-For`, and changing
    addresses would sign the admin out. **Second secret built 2026-12-25:** a session is one tab;
    signing in also gives a secret the page keeps in `sessionStorage` (per port and tab) and sends as
    a header, so the cookie alone opens nothing (migration 0023 ends every earlier session). The
    price, accepted by the owner: a new tab signs in anew. Downloads and previews, which a browser
    loads without a header, use a ticket for one address, once, within a minute, with the cookie.
    Rejected: loading them with `fetch` into a blob (a ZIP of many GB would have to fit into the
    browser) and a service worker that adds the header (needs a trusted certificate, which a
    server with its own certificate does not have).
    **0.1.0 published 2026-12-23** (`v0.1.0`, build 82): programs for Windows and macOS and the image
    for amd64 and arm64. The arm64 half took most of an hour under QEMU.
11. **Image of a whole disk (owner, 2026-12-15):** a full backup as an image, later ones with the
    changed blocks only, and two ways back: from a boot stick that starts without the operating
    system, connects to the server and writes the disk back; and single drives, folders and files
    out of the image while the system runs. Needs the service with system rights (step 8) and shadow
    copies (step 9). Format, platforms and how the stick is made: [[0005-disk-image]], proposed 2026-12-22.
    **Slice 1 built 2026-12-22:** block image of one file or device, back up and write back with
    byte-for-byte check, retention and sweep aware; no VSS, partition table or stick yet. The web
    interface makes and writes back images of files; drives are not offered until tested on real ones.
    **Slice 2a built 2026-12-22:** partition table read from the bytes, plan of the disk, free
    clusters left unread, bitmap call (Windows); shadow copy and virtual-disk tests planned as 2b.

12. **0.2.0:** order of work and decisions in [[0006-watching-over-backups]] and [[0007-restoring-with-ease]];
    all slices built by 2026-12-24. **Slice E (owner, 2026-12-24)**: whole disks with the rescue
    stick ([[0005-disk-image]], slice 3), installation packages for Linux, Windows and macOS that are
    signed once there are keys (`docs/code-signing.md`), and hardening tests (full disk of the server
    and of the computer, cut-off downloads, vfat and sshfs; `tools/hardening`).
    **Security audit 2026-12-24 (owner's wish):** four reviews of the whole tool, fixes, and reviews of
    the fixes. The lessons are in [[security-audit-0.2.0]].
    **Built 2026-12-25:** small files on several threads ([[source-measurements-small-files]]), the
    service of the agent in modules, `web/src/wire.ts` made from the protocol, the image for ARM
    built on its own runner, a check of the macOS code with every push, and telling of a standstill
    ([[0006-watching-over-backups]]). Not checked: real devices, and both workflows on GitHub.
13. **0.3.0 (owner, 2026-12-25):** thirteen ideas that make the everyday work easier, built together.
    Finding and getting back: a search through all computers, a calendar of the backups, photos as
    tiles, one file shared by link. Overview: a check of what the protection lacks, filters of the
    history, what to do about gaps, quick search. Setting up: settings in tabs with a search, an
    emergency sheet, a job transferred to other computers, a preview of the retention.
    **A link to a file** is the first thing the server gives to somebody without an account: one file
    of one backup, for at most 30 days, counted in one statement, with places and memory of its own.
    It needs no password again, as the same session can download the file anyway; a new password of
    the admin, turning on the second factor and `reset-password` end all links.
    Left for later: a notice when a link is made, and a limit of the pixels of a tile, as a small file
    can unfold to a huge picture in the browser. Not published on its own; its features come with 0.4.0.
14. **0.4.0 (owner, 2026-12-25):** seventeen more ideas, built together. Setting up: first steps, groups
    of excludes, a size preview, a check before deleting. Looking: live progress, a timeline,
    comparing versions, a storage map, groups of computers, an overview to arrange. Trust: passkeys,
    links to folders with a password, encrypted exports (`docs/export-format.md`). Upkeep, with the
    decisions in [[0009-upkeep]]: the emergency drill, silent gaps, news of the server version.
    **The check before deleting never promises too much:** only the newest undamaged backup of a job
    counts, by exact path, kind, size and time; every doubt counts as not backed up.
    **A passkey replaces only the sign-in.** Where the server asks for the password again, it still does.
    Left out: an entry in the file managers of Linux and macOS (the agent's folder is readable by root
    only, and Nautilus and Automator would need extensions of their own). Published 2026-12-26 as
    0.4.0-295.
15. **0.5.0 (owner, 2026-12-26):** every page of the web interface sorted anew, see [[0010-calm-pages]], and
    notices to Discord, a notice when a link to a file or folder is created, and U+FFFD for signs that can
    falsify a name. A one-time link stays used up after a broken download: the server cannot know how much
    arrived. Built, not published.

## Consequences
Server, agent and web can be worked on in parallel once the wire types are fixed for a slice. A
change of the wire types is agreed first, in `crates/hangar-backup-protocol` and `docs/http-api.md`.

## Evidence
[[0001-foundation]].
