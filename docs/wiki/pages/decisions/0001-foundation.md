---
title: "ADR 0001: Foundation of Hangar Backup"
type: decision
status: accepted
superseded_by:
tags: [scope, architecture, storage, encryption, agent, web]
sources: ["[[source-mapped-file-times]]"]
created: 2026-12-13
updated: 2026-12-18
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

  Without a backup to compare with, the run is a full one. Because equal chunks are stored once, a
  full backup costs reading time, hardly any disk space; the web interface says so in plain words.
  A job has **one method** between its full backups, incremental or differential, chosen when it is
  made and kept **(owner, 2026-12-16)**. A job from before that had both keeps the incremental ones.
- **File names are data too.** File lists are stored as encrypted pages, never as plain text in the
  database. Jobs, device names and the chosen paths are settings and stay readable in SQLite.
- **One agent program, no window.** `hangar-backup-agent` runs as a service (Windows service,
  systemd, launchd). It connects to the server, never the other way round, so no port is opened on
  a device. One invite from the web interface connects it.
- **The agent keeps the schedule** in the device's own time zone and catches up once after a missed
  time. Manual runs, folder browsing and restores reach it as commands over a long poll. An order
  to list a folder lives only in memory, at most 20 seconds and no longer than the request that
  asked, and what a device lists is never kept.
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

## Formats
- Chunk file `chunks/<first two hex digits>/<name>`: version byte, 24 random bytes, then
  **AES-256-GCM (owner, 2026-12-16)** over the zstd-compressed bytes, with the version byte and the name
  as associated data. The keys are derived from the master key with HKDF-SHA-256 and a label per
  purpose, and from those key and nonce of each file with its random bytes as salt: the 12 byte nonce of
  AES-GCM is too short to draw at random for every file there will ever be.
- Version 1 was XChaCha20-Poly1305 with the random bytes as nonce. It still opens, and the next full
  backup seals the chunks it names anew, as long as the disk has room and can be written. File lists
  are sealed anew where a backup has the same list again; the others and the settings stay as they are.
  There is no way back: a server from before version 2 cannot open what a newer one has sealed, and
  does not know the method of a job.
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
- An entry of a file has a `changed_ns`: when the system last noted any change (`ctime` on Unix,
  `ChangeTime` on Windows, the modification time where there is neither). It is missing when the file
  changed less than a minute before it was opened, or while it was read: a later change could then
  have the same times (FAT notes them every two seconds, Linux notes writes to a file mapped into
  memory once until they are on the disk). Such a file is read again.
- SQLite (`hangar-backup.db`) knows runs, the names of their pages and how many a snapshot has, so
  a missing page is an error and never looks like the end of the list. Whether a chunk is there,
  only the files tell. The database knows which device sent which chunk and its length: a device
  learns about no others and can name no others in a file list, otherwise it could ask for the
  files of another one or fetch them through a snapshot of its own. Equal chunks of two devices are
  stored once all the same; they only travel twice.
- Every chunk a page names must be there with its length when the page arrives, and nothing is
  deleted while a run is running, so a snapshot with all its pages is complete. Damage only reading
  finds: a full run has the server read every chunk it names, and asks for damaged ones again. An
  incremental run takes over what the last one had, damage included, until the next full one. A chunk
  that is gone altogether does not count as had: its files are read again.
- Warnings and messages of a run name files, so they are stored encrypted beside the pages. The
  path a run works on is only kept in memory.
- A run cut off by the end of the server or of the line has failed. The pages it had sent stay until
  the job's next snapshot, at most 7 days, and the sweep spares what they name. See below.
- `/config/master.key` holds the recovery key as text: `HBK1-` and groups of four hex digits, 32
  byte key and 4 byte checksum. Saving it is copying this file, restoring is writing it back.
- The database remembers which key it belongs to. With a missing or wrong key, or with backups but
  no database, the server does not start and changes neither key nor database nor backups, instead
  of starting anew.
- A chunk counts as stored only after it was written to a temporary file, synced and renamed.
- Deleting marks every chunk of the remaining snapshots and sweeps the rest, never while a backup
  runs: a running one relies on chunks no finished snapshot names yet. A starting backup stops the
  sweep, and one unreadable file list stops it before anything is deleted.

- **Manifest** `manifests/<number>.manifest`: everything the database knows about one snapshot, its
  device and its job, encrypted with a key of its own and tied to the number. It is written before
  the database calls the run a snapshot, and goes before any chunk of a deleted snapshot does.

## Manifests and the database
- **Whatever only a manifest knows comes back.** At the start and before each sweep the server takes
  snapshots in that the database has never heard of, with their device and job. So an older copy of
  the database costs no backup, and no new run gets the number of an existing one. What was deleted on
  purpose stays noted in the database for good, so neither it nor a removed device comes back with
  an old file. The manifests of a removed device go at once, also while a backup runs.
- **Then the retention rests.** The rules in an older copy, and those in the manifests, may be older
  than what the admin has set since. So after taking in unknown snapshots nothing is deleted by a
  rule until the admin confirms in the web interface that the rules are right. When no backup was made
  since the copy, nothing shows that it is old, and its rules count at once.
- **One doubt stops the sweep.** A manifest that cannot be read and belongs to no known snapshot, a
  file list other than the one its manifest names, or a snapshot without a manifest whose files are
  gone: nothing is deleted, and the web interface says so and names the snapshot when deleting it
  helps. An older copy of the database lists what was deleted since; that is the last case. A manifest
  that nobody can use is given up with `discard-manifest <number>`.
- **A lost database is made anew** with `rebuild-database`, from the manifests. Devices stay connected
  and need not send anything again. The password, the history of failed runs and jobs without a
  backup are gone. It never replaces a database that is there. It names the devices that may connect
  again: the manifests do not tell which tokens the admin has taken back since.

## Schedule
- The agent notes for each job up to when every time is done (`schedule.json` in its folder). A time
  counts from the moment the agent first saw that schedule, so a new or changed job has missed
  nothing. Several missed times make one backup, of the kind that reads most.
- A backup that the end of the agent cut off is due again. One that failed otherwise waits for the
  next time; a broken line is tried again at once, see below.
- A time the clocks skip in spring is the one after the jump, one that comes twice in autumn the first.
- The suggestion for a new job is incremental on six days and full on the seventh, keeping the last 10
  and those of 90 days. The form warns about a schedule without a full backup.

## Service
- `install` copies the agent and its icon, connects with an invite and registers a service that runs as
  the system: LocalSystem on Windows, root under systemd and launchd. It needs these rights to read the
  files of every user and to restore them with their owners. After a crash it starts again within
  minutes, except when the server has removed the device.
- **What decides what it does lies where only administrators write.** On Windows that is below
  `C:\Program Files`, because below `ProgramData` any user could make the folder first and keep rights
  in it. Access, schedule and log are closed to users; the status for the icon is open to read. Whoever
  made a file gets no rights by that, since programs of an administrator without elevation have the
  same user. No connection is taken over from a user's folder either: it could name a foreign server.
- Folders of the system and helper programs are asked for or named in full, never found through the
  environment, which a user can change for programs an administrator starts.
- **Reading follows no link below the path of a job**, also when somebody exchanges a folder between
  looking and opening: on Unix every file is opened from folder to folder, on Windows it says itself
  where it lies. Otherwise a user could have files backed up as their own that they may not read. Names,
  sizes and times are read the same way.
- A link above the path of a job is followed only when it belongs to the system, an administrator or the
  agent's own user, because whoever owns a folder on the way could put one there long before. On Unix
  the folder that holds the link must be closed to others too. On Windows whoever may write to a folder
  can turn it into a link, and it keeps its owner: the service follows none that others may change. Owner,
  rules and target are read from one handle. On a share the server's own names are accepted.
- The agent's program lies in a folder of its own (`service`) that users cannot read. Who may read a
  program could hold it open and so block an update.
- **An update stops the old service only when the new one lies ready**, and brings the old one back when
  anything after that fails, also when the new one does not start. Owner and rules of the folders are set again each time.
- The status for the icon holds one word and nothing about the jobs; the journal beside it holds the
  names of the jobs and their last backups, see "Icon beside the clock". It is written by a thread of its
  own: whoever may read a file on Windows can also make its writer wait.
- The Windows programs bring the C runtime along and take libraries from the system's folder only, so
  one that lies beside a downloaded agent is not loaded with the administrator's rights.
- No option of the systemd unit may hide a folder: it would be missing in the backups without a word.

## Icon beside the clock
- A program of its own, `tray/`: a service has no desktop. It shows, and since
  2026-12-22 its window also starts a backup **(owner)**; everything else is managed in the web
  interface **(owner, 2026-12-15)**. Logo and dot are drawn at build time as in Hangar Drive.
- **Green** saved, **yellow** a backup is missing, **red** failed, **blue** running **(owner)**. Yellow
  also stands for a backup with gaps, one that was cancelled or cut off, one whose time passed ten
  minutes ago, also while the server does not answer, and a job that names other folders since.
  Gray, as in Hangar Drive: the agent is not running or has no job. Blue comes first, then red, then
  yellow. The tooltip says the same in words.
- The agent writes `status.json` in its folder and touches it every few seconds. A file older than 90
  seconds says that no agent is running. It holds no names, and what was noted for another server does not count. The agent only knows the backups it made
  itself: one the admin deletes on the server does not change the color.
- A click opens a window with the state, a chart of the new data of the last backups, the jobs and
  the history **(owner, 2026-12-17)**. The agent writes `journal.json` beside `status.json` for it,
  readable by every user of the computer like the state, names included **(owner, 2026-12-17)**: the
  names the admin gave the jobs and, for the last 60 backups, kind, result, times, counts and sizes.
  Never a path, the name of a file or an error text. It outlives the agent, so the window also shows the history while the agent is stopped.
- **Starting a backup from the window (2026-12-22):** the icon asks the agent through a named pipe
  on Windows and a socket in the status folder on macOS (`agent/src/ask.rs`). The request is the
  number of a job, the answer one word, nothing else passes. With a service everybody signed in at
  the computer may ask, not over the network; an agent run by hand takes only its own user. Only
  jobs that are switched on start, not one that runs or waits already, and each at most once a
  minute: any program of any user may ask, and each backup costs the server room and
  the computer time. The agent chooses the kind: the job's own method, full for an image; without a backup
  to build upon the server makes it a full one, as always. What waits is dropped when the admin
  switches the job off. A file the icon drops was turned down: the agent would
  read a folder that everybody can write to. The Linux service opens no channel, it has no icon.
- The window uses the colors of the logo, coral, navy and cream, with the values of the web interface.
- The window is the web view of the system (WebView2, WKWebView) through `wry`, as in Hangar Drive. It
  loads only the pages built into `hangar-backup-tray` from a scheme of its own, under a policy that
  allows no other source; navigation elsewhere, new windows, downloads, developer tools, its context
  menu and browser keys are off. The figures come from the icon as JSON through the script, never
  from a network. It follows the system's light or dark mode. Without WebView2 the icon goes on alone.
- Not on Linux yet: the libraries need GTK and its development files there.

## Retention
- A snapshot stays when `keep_last` or `keep_days` keeps it. The newest and the newest full one always
  stay, and with no rule set nothing is deleted.
- **A poor snapshot pushes no sound one out.** Poor is one without files, or one with warnings and less
  than half the files of the largest. Each rule is applied twice, to all snapshots and to the sound ones
  alone. Warnings alone do not make a snapshot poor: one file that is always locked would otherwise
  keep everything for ever.
- **The server counts, the device only reports (2026-12-22).** The files of a snapshot are counted
  by the server from its file lists, not taken from the device's statistics. Lists from before the
  count, or taken over from manifests, are counted first; until all lists of a job are counted, the
  job keeps everything.
- **`keep_last` keeps the last 14 days in any case (2026-12-22).** Otherwise a device that was taken
  over could start enough runs to push every real backup out. The 14 days count by the server's clock
  from the start of a run.
- **What somebody at the device starts takes no room from the others in `keep_last` (2026-12-22).**
  Such runs carry the trigger `local`. The rule keeps the last ones of all, and the last ones without
  these: otherwise any user of a device could push the weekly backups of months out by starting a few.
- The days count back from the newest snapshot, not from today: a computer that is off keeps what it
  has. After a break longer than the days, the first new snapshot does not yet push the old ones out,
  the second does. One from the future was made with a wrong clock and is no measure.
- The sweep reads every file list. So it runs when something was deleted, else once a day, and rests 20
  times as long as it took.

## Comparing with earlier backups
- **The disk decides, the list only saves reading.** A file is taken over when it is there now with
  the size and both times of the earlier list. What is gone is not in the new snapshot, and what the
  earlier one lacked is read, however old it is: after a drive was away everything on it is read
  again.
- **No older version in the place of a newer one.** A file that changed and cannot be read is
  missing and named in a warning. The earlier backups still have the version before. One that did
  not change is complete without being opened.
- **Both times, because programs put the modification time back** (containers of encrypted disks, for
  one). A changed owner, a new hard link or a restore also changes the second time; that costs
  reading, not space.
- **The server compares nothing**, it hands out the earlier list page by page, only of the two runs
  the running one builds upon, and only to its device. It leaves out files that lack a chunk and
  passes over damaged pages, so a fault on its disk costs reading and not the backup.
- **A run that broke off is gone on with.** The agent starts it again by itself once the server
  answers, up to five runs for one order. The new run takes over what the earlier one of the same
  kind had listed. Full runs go on only with full ones: other kinds list files nobody has read. Who
  orders a full one wants every file read again, so it goes on only within the same order; there the
  server has read or written every chunk it takes over and does not read them once more. The admin's
  cancel ends it for good. An agent that was stopped itself waits for the next order.
- **What an unfinished restore left behind** (`.hangar-backup-restore.tmp`, the numbered
  `.hangar-backup-restore.tmp.<n>` of small files written side by side, and `.new`) is left out
  without a word. A folder of that name, which no restore makes, is named in a warning.

## Restoring
- **A file list is untrusted on both sides.** The server takes pages only in order, sorted, without
  duplicates, with nothing below a file or link, nothing outside the job's paths and no folder
  missing except above those. The agent checks the same again, because the list may come from
  another device, and ends the restore at the first breach.
- **Access hangs on the command.** A device reads only what its open restore chose and the folders on
  the way, and only until it answers or the admin withdraws the order. Commands and their results
  name files, so they are stored encrypted like reports, tied to their number.
- **No link is followed under a name from the file list**, not even one the agent wrote itself: the
  list of an earlier restore says where that one leads. On Unix every folder is opened from the one
  above it. Links are followed only on the way to the folder the admin chose and, at the original
  place on the device the backup is from, above the chosen path, or above the job's path when
  everything was chosen; they and the folder they are in must belong to root or the agent's user,
  and nobody else may write in that folder. On Windows none is followed. Links are written as they
  were, never resolved, and not carried between Windows and the others; a junction comes back as a
  symbolic folder link.
- **Nothing half written, nothing deleted.** A file is written beside its place, checked, flushed and
  moved there. "Keep" never replaces anything, "overwrite" replaces files and links only: a folder
  in the way of a file, or the reverse, is a warning. What is there but not in the backup stays.
- **Another folder** keeps the whole path: `C:/a` becomes `<folder>/C/a`, `//nas/share/a` becomes
  `<folder>/nas/share/a`. So nothing meets, whatever was chosen.
- **Names the system cannot hold** (on Windows reserved names, `\`, `:`, a dot or space at the end)
  and names it cannot tell apart are warnings, never renamed and never written over each other, also
  when the first of them was there already. A name that is only the short name (8.3) of something
  else on Windows is one of them.
- **Setuid and setgid** come back only at the original place on the device the backup is from, and
  only with the owner they had. Otherwise another user of the target could get rights nobody gave.
- **Owners are numbers** and mean the same people only on the device they are from. In a folder on
  another device everything stays with the agent's user, with a warning. At the original place of
  another device they are set all the same: that is how somebody moves to a new computer.
- **Folders the list does not bring along** are on Unix made for the agent's user only. On Windows a
  new target folder on a drive is closed to all but the system, the administrators and its owner,
  because below `C:/` every user could change it otherwise; on a share, and at the original place,
  new folders take over the rules of the one above. At the original place there is a warning.
- A folder that is already there gets its time and permissions back only with "overwrite" and when it
  was chosen. When its time was still the one from the backup, it gets that back, but never its
  permissions: somebody may have tightened them since. One that belongs to a stranger is a warning.
- **An interrupted restore** starts over when the agent is back; with "keep" it skips what is done. A
  folder a restore made holds a marker, `.hangar-backup-restore.new`, until it is finished, so it
  still gets its time and permissions after a stop or a crash, from this order or the next one into
  the same folder. When neither comes, it stays closed to others and keeps the marker. A crash in
  the moment between making the folder and the marker, or taking the marker away and setting them,
  is not noticed. On Unix the marker counts only in a folder that is still as the agent made it.
- **"Keep both" (2026-12-18)** is the third choice beside keep and overwrite, for "the version from
  yesterday back": a file or link that is there already stays, and the one from the backup comes
  beside it as `Report (restored 2026-12-17).docx`, counting up (`... (2)`) when the name is taken.
  - *Same means no copy:* a file of the same size and modification time, or a link of the same
    time, is the file the backup has. Restoring a whole folder would otherwise copy every unchanged
    file. These count as `kept`. The content is not read (only size and time, and the target of a
    link), so a changed file with its old size and time passes as the same. A name that is taken
    by a copy of an earlier restore counts for nothing: the next number is used, so a restore that
    goes on after a cut may copy a file twice. File systems that round times (FAT, HFS+) or a restore from Linux to Windows lose
    nanoseconds and then get copies; that errs on the safe side.
  - *The word and the date:* the web interface sends the word (`copy_label`) in its own language,
    because it is the admin who reads the names and the agent has no language; the server fixes the
    date when it gives the order, by the clock of the browser (`offset_minutes`), so an order that
    comes again after a stop gives the same names and finds its earlier copies instead of making
    `(2)` of them. Word and date are untrusted on both sides: letters, digits, spaces and hyphens
    only, at most 24 and 48 characters (`hangar_backup_protocol::copy`), checked by the server and
    again by the agent. The name is cut in front of its extension so it never passes 255 bytes
    (Windows counts UTF-16 units, Unix bytes; bytes are never fewer), a copy is placed without
    replacing (`RENAME_NOREPLACE` or the Windows move without replace) and never remembered as a
    name of the list, so a later entry cannot be mistaken for it.
  - *Older agents:* the order has a field they do not know, and an order they cannot read would
    block their other commands in the same poll. So agents name what they can in the poll
    (`features=keep_both`, kept in `devices.features`), and the server refuses `keep_both` with 409
    `unsupported` for a device that did not name it; the interface asks `can_keep_both` of the device.
- **Search and progress (2026-12-18).** The search reads the file list page by page (at most 50 pages,
  about 160 ms in a release build, an answer) and holds nothing between answers; measurements are in
  `docs/http-api.md`. A restore tells its progress now and then (`POST /agent/v1/commands/{id}/progress`);
  the server holds it in memory only and counts what the order takes in a task of its own after the
  first word. The server's answer 409 to such a word is also how a withdrawn restore stops at once.
  A withdrawn command has its own result `cancelled`; the texts of the device no longer stand for it.

## Non-goals of version 1
Databases and mail servers, several admins or roles,
copies to cloud storage, a desktop app.

Images of whole disks were one of them until the owner asked for them **(owner, 2026-12-15)**: step 11
of [[0002-roadmap]].

## Consequences
- Files on Windows that another program holds open without sharing, or with a locked range, are
  read from a shadow copy (Volume Shadow Copy Service, context `FILE_SHARE_BACKUP`, no writers):
  made at the first such file, once per run for the volumes of the job, and released when the run
  ends. Only locked files are read from it. It is crash consistent, not application consistent: a
  database is read as after a power failure. Without administrator or system rights, or on a volume
  that cannot have one, the file is skipped with a warning that gives its path and the reason. The
  files `pagefile.sys`, `swapfile.sys` and `hiberfil.sys` in the root of a drive are passed over like
  excluded paths, since they can never be read and are no loss; a folder of such a name is backed up
  as usual.
- An entry keeps path, kind, modification time, on Unix mode, owner and group as numbers, on Windows
  read-only, hidden and system. Creation times and hard links (as links) are not kept.
- A path of the job that is itself a link, empty, excluded or gone gives a warning, and a drive that
  vanishes during a run never looks like deleted files: an unplugged drive must not become a good
  backup that later pushes real ones out. On Windows a folder exchanged for another one of the
  same name goes unnoticed: its number is only to be had with unsafe code.
- **Windows does not note writes to a file mapped into memory** ([[source-mapped-file-times]]):
  neither time changes, also after the file was closed. If its size stays the same too, only a full
  backup sees them. Some databases write like that. So the suggested
  schedule has a full backup every week.
- An incremental run loads the whole file list of the earlier one, for a million files a few hundred
  megabytes. A copy on the device would save that and be one more thing to go wrong: measure first.
- Access lists, extended attributes and alternate data streams are not kept in version 1; the
  documentation must say so.
- Losing the key means losing the backups: the reminder in the web interface stays until the admin
  saved it.
- A device's token may add backups but must not delete or read those of another device.
- Turning back disk and database together to an older state stays unnoticed.
- A device whose runs never end, or begin again and again, keeps the sweep from deleting anything. A
  longest time for a run would hit real first backups, so the web interface says after two days that
  no space comes back (counted from the server's start); cancelling the run or removing the device helps.
- A download in the browser is cut off, noticeably, when its snapshot is deleted and swept meanwhile.
- A device decides itself what it backs up. One that somebody has taken over can push its own good
  backups out with many new ones of the same size; `keep_days` makes that take longer. It never reaches
  those of other devices.
- On Windows the restore works with paths and holds the folders on the way, so nobody can move or
  delete one. An empty folder could still be turned into a junction where it stands, and so lead an
  agent with system rights elsewhere. So before anything in a folder is changed the agent keeps a
  file open in it that nobody can delete or move, `.hangar-backup-restore.<random>.guard`, and that
  says itself where it lies. It goes when the agent closes it; after a power failure one may stay.
  A drive that cannot tell where its files lie is refused. A share that cannot is not checked.
- A device may hold up to 8 large answers of a restore in the server's memory by reading slowly, at
  worst 512 MiB, and a few devices together all 32 places.
- The admin can write files to every device through a restore, so the admin session is the most
  valuable secret of the system.

## Evidence
- `crates/hangar-backup-protocol` (wire types with tests) and `docs/http-api.md` (routes).
- `server/src/store/` with its tests and `server/tests/store.rs`: damaged, cut, missing and swapped
  files, wrong keys, a lost database, runs that start during a sweep.
- `server/src/store/manifest.rs`, `adopt.rs` and `server/tests/manifests.rs`: an older copy of the
  database, a lost one, damaged and swapped manifests, a server that ends in between.
- `agent/src/status.rs`, `tray/` and `agent/tests/real_server.rs`: what the icon shows. Run on Windows,
  not on macOS.
- `server/src/store/retention.rs`, `server/tests/retention.rs` and `agent/src/schedule.rs`: rules, time zones
  and missed times.
- `agent/` with `agent/tests/real_server.rs`: agent and real server together, contents, names, times
  and modes compared after a backup, healing of a damaged chunk, a server restart during a run.
- `agent/src/restore.rs`, `agent/src/place/`, `agent/tests/restore.rs` (with the real server) and
  `agent/tests/hostile.rs` (bad file lists, names, contents); `server/src/commands.rs`,
  `restores.rs` and `server/tests/restore.rs`. Run on Windows and Linux.
- `agent/src/changed.rs`, `earlier.rs`, `server/src/store/earlier.rs` and
  `agent/tests/incremental.rs`: every kind restored and compared, a modification time put back, a
  lost chunk, a locked file, a drive that was away, a server that stopped in the middle.
- `server/src/admin.rs`, `devices.rs`, `attempts.rs`, `tls.rs`, `serve.rs` and
  `server/tests/access.rs`: sign-in, invites and tokens over real TLS connections.

> [!question] Unverified
> - Chunk size and speed on real data, and memory of the sweep with millions of chunks: measure
>   before the first release.
> - That size and both times reveal every change on network drives and on macOS.
