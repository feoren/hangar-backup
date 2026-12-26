# Agent guide

What the agent does on a computer, how to install it by hand and what the icon beside the clock
shows. To add a computer the easy way, choose **Add computer** in the web interface, see the
[README](../README.md#3-back-up-a-computer).

## What it backs up

- A full backup reads every file. Incremental and differential ones go by size and times, which a
  few programs on Windows do not change when they write, so make a full one from time to time. Each
  job makes either incremental or differential ones between the full ones, as chosen when it is made.
- That needs a time of its own for the last change, which no program can put back. Where there is
  none to rely on, **every file is read by every backup**, so such drives take much longer; only
  what is new is uploaded. That is so for FAT and exFAT (most USB sticks and memory cards), for
  network shares (SMB), for FUSE mounts (sshfs, rclone, ntfs-3g) and for the Windows drives inside
  WSL. It goes by the list of those that have one: NTFS and ReFS on local drives under Windows;
  ext2 to ext4, XFS, Btrfs, ZFS, F2FS, bcachefs, HFS+, the kernel's NTFS driver, tmpfs, overlayfs
  and NFS under Linux; APFS, HFS+, ZFS and NFS under macOS.
- Installed as a service, the agent backs up the files of every user, also when nobody is signed in.
  Run by hand, it backs up what your user may read.
- Pipes, sockets and devices are left out, on Linux also `/proc`, `/sys`, `/dev` and `/run`.
- The files the agent writes into its own folders (its access to the server, its state, notes, logs,
  temporary files and the `trial` folder) are never backed up and cannot be browsed, under whatever
  name the folders are reached, also through links, shares and shadow copies. Everything else in
  these folders is backed up, such as the
  [programs in the hook folder](#programs-before-and-after-a-backup), their exports and, in a folder
  chosen with `HANGAR_BACKUP_AGENT_DIR` that holds your own files, those files. Leaving the agent's
  files out does not count as a gap: a job over the whole drive still succeeds. A path of a job that
  names the agent's folder itself is reported with a warning. An image of a whole disk holds every
  byte of it, these files included, which is why only the admin can open or restore one.
- On Linux and macOS a file with more than one name that not everybody may read is left out, with a
  warning that names it, when it belongs to somebody else than the folder it lies in, or when that
  folder is root's and its group or others may write to it: anybody may be able to give another
  user's file a second name there, and the agent, which reads as root, would hand it over with the
  backup. This cannot be told once the original is gone and one name is left (an editor replaced it):
  keep `fs.protected_hardlinks` on, as Linux distributions have it, and on macOS give accounts only
  to people who may read what the backup reads.

## After a restart

A backup that the agent, a restart of the computer or an update cut off goes on with the next start:
the cut off run shows as failed, and a new one sends only what is missing. Not when the admin
cancelled it or the job is gone or switched off, and at most 5 runs for one order; then its time
counts as done and the next one comes by the schedule. One gap: when the agent is cut off in the
instant in which the server has made the run and the agent has not yet noted it, it cannot tell that
the admin cancelled that very run afterwards, and backs up once more.

## When the agent ends

The service ends only when an administrator stops it, when the computer shuts down, for an update of
itself or when it is removed. Every other end is an error for the system, which starts the agent
again: Windows through the recovery actions of the service (after a minute, also when the agent did
not crash), Linux through systemd (`Restart=on-failure`, 60 seconds), macOS through launchd
(`KeepAlive` after an unsuccessful exit, at most every 60 seconds). Every installation and package
sets this up, also over an installed agent.

- The agent does several things at once: it asks the server, makes the backups, keeps the schedule,
  tells the server of pauses and listens to the icon. When one of these ends unexpectedly, the whole
  agent ends with an error, so that it never looks alive without backing up. The log names the part.
- An installation on a computer the server no longer knows does not call itself a success: the
  service is set up, and `install` ends with an error that says to connect the computer again
  (`install <invite> --replace`). The packages stay installed and print the same; the `.msi` has no
  place to show it, there the log has it.
- A computer that is not yet connected (installed by a package) ends the service at once and it stays
  stopped until `install <invite>`.
- When the server no longer knows the device (removed in the web interface, or a server brought back
  from an older copy), the service notes it in the log, waits an hour and ends with an error, so the
  system starts it and it asks again. Remove the agent with `uninstall` when it is no longer wanted.
- A stop sent by hand, such as `sc stop HangarBackupAgent`, `systemctl stop` or `kill` on Linux and
  macOS, counts as meant: the agent stays stopped until the computer starts again.

## Folders worth a backup, and drives

For its suggestions the web interface asks the device which documents, pictures, desktop, music,
videos, saved games and browser profiles each user has, also where a folder was moved, and which
drives there are. The agent only looks whether a folder is there: nothing is listed or opened, so
nothing is fetched from a cloud. A folder behind a link is not suggested, and neither is one on a
drive of another computer (Windows: a letter that is no local drive; Linux: a network or FUSE file
system; macOS does not check this). For the browsers it suggests to leave out their caches. When a
drive does not answer, the request fails after half a minute.

## A backup when a drive is connected

A job can back up as soon as a certain drive is there, at most once in the hours set for it, also
when the drive was there before the agent started. The drive is known by its volume, not by its
letter or mount point. When it comes back somewhere else than the paths of the job say, so that none
of them lies on it, no backup is made and the run says where the drive is; change the paths of the
job then. A job may have paths beside those on the drive: they are backed up with it. A drive that is
pulled out during the backup makes the run fail. The limits of the device put such a backup off like
a scheduled one. A backup for a drive that did not succeed is tried again after the hours set for
the job, or when the drive was away and is back.

The same goes for such a job when it runs on its schedule or by hand. A path means the drive when it
lies where the drive was last seen, or, before the agent ever saw it, on another removable drive.
While the drive is away or somewhere else, these paths are not read, whatever lies there: the run
fails when nothing else is left, and otherwise backs up the other paths and warns for these.

The volume tells drives apart, it does not prove which one it is: whoever can format a drive can
give it the same identifier. So keep old backups also by days, not only by number, and a wrong drive
cannot push the good ones out soon.

## The icon beside the clock

On Windows and macOS `hangar-backup-tray` shows the logo with a dot:

| Dot | Meaning |
| --- | --- |
| green | everything is backed up |
| yellow | a backup is missing or has gaps |
| red | the last backup failed |
| blue | a backup is running |
| gray | the agent is not running or has no job |

The line in the tooltip, the menu and the window says more where the dot cannot: **The backup server
is not reachable** (the dot is then not green) and **The backup agent is not running**.

The installation shows it at once on Windows, which may first hide it behind the arrow beside the
clock. A click opens a window with the state, the jobs, a chart of the last backups with the share
that succeeded, and the history; the right button opens its menu.

The icon also reminds you on the desktop when the last backup of a job failed, or when a job with a
schedule had no good backup for too long: 5 days, or, when its times lie further apart, the longest
time between two of them and one day more (a weekly job: 8 days). A job without a schedule is never
called too old, and one that is switched off is not reminded of at all. A backup with warnings counts
as good. Each trouble is told once and at most once a day. The first 10 minutes after it starts it stays
quiet about jobs, so the agent can catch up. While a due backup waits for the limits below, the icon
says why.

Two troubles that stop every backup are told within hours. They have their own limit of one notice a
day, each is told once until the agent reaches its server again, and neither is told while the
backups are paused or the computer has no job that is switched on.

- **The server has not answered for 4 hours.** Only time while the computer is awake counts, so
  after a start or after sleep the count begins anew. It also counts only in the network where the
  server last answered (the same first part of the computer's own address towards it, /24 or /64):
  a notebook that is elsewhere, or offline, is left alone. After a change of the home network the
  notice comes again once the server has answered there. The reminder about old backups still
  comes, wherever the computer is.
- **The agent's service has not run for 15 minutes** while the computer was awake. That is longer
  than its delayed start, an installation or an [update](#updating-itself) take. An agent started by
  hand with `run` is not watched.

On Windows the icon only asks an agent whose pipe belongs to the system or the administrators, or,
for an agent run by hand, to you with a folder of yours; otherwise it shows that none runs.

**Back up now** starts every job that is switched on, the button beside a job only that one.
Everybody signed in at the computer may do that, at most once a minute for each job, and for a job
with [programs before or after it](#programs-before-and-after-a-backup) no sooner than 15 minutes after
its last backup ended. **Pause backups** and **Resume** are in the menu and the window, see
[Pausing](#pausing); everything else is managed in the web interface.

## Limits

A path on a share such as `\\server\share`, typed for a job or browsed, makes the service sign in to
that computer with the account of this one. Name only computers you trust.

The admin can limit each device in the web interface: how fast backups send, and that scheduled
backups wait while the computer runs on its battery or on a metered connection. A backup that waited
is made once, as soon as the reason is gone. So a notebook that is rarely plugged in gets no
scheduled backup for as long as that lasts, and the server reports the job as overdue. A backup started
by hand that reads as much as the missed one stands for it. What somebody starts by hand begins at once, and a
running backup is not stopped. Windows tells a metered connection from version 2004 on, Linux only
with NetworkManager, macOS not at all. What a system does not tell counts as neither.

On a network drive Windows cannot end the wait for a file that another program holds back: the run
stays at that file until it is free. Backups and restores of files still report where they stand and
can be cancelled. A cancelled restore is left waiting, and no other restore of files begins until the
file is free. A restore of an image reports nothing while it waits. On such a drive, one file that
becomes held in the moment before it is replaced may still be replaced after the restore was
cancelled. While such a restore is left waiting, its message to the admin names the file, and the
agent's process ends only once the file is free, also when the service is stopped. Closing the
program that holds it or restarting the computer ends the wait.

## Pausing

The admin in the web interface, or whoever is signed in at the computer with the icon, can pause the
backups of a computer. The icon offers one hour, until it is six in the morning the next time, or
until somebody goes on; the web interface has its own times. This is not the same as a job that is
switched off.
While a computer is paused:

- Neither the schedule nor a connected drive starts a backup, and the icon starts none either. What
  was missed is made once, after the pause.
- A restore runs as always, and a backup that is held at that moment ends for it and is made after
  the pause. A trial restore waits.
- A running backup is held between two parts and goes on afterwards, with the files as they are then
  read. A cancel ends it at once. After 2 hours of waiting altogether the run ends as failed with the
  reason `paused`, and the backup is made after the pause, building on what was already sent.
- A job with a program before the backup is never held, since that program may have stopped something.
  Its run ends at once, the program after it runs, and the backup begins anew after the pause. After a
  pause made at the computer a job with programs begins no sooner than 15 minutes after that run.
  The same holds after a restart, after a run whose end the server could not be told, and for a drive
  that is taken out and put back.

A pause made with the icon counts at once, also without the server, and is told to it later with the
time since; of a change at the computer and one in the web interface the later one counts. The agent
keeps the pause across restarts and ends it by the clock of the computer, so the two clocks need not
agree. A server that knows of no pauses is told none, and the icon offers none. When the server cannot
be reached for longer than a request is retried (15 minutes), a held run breaks off and goes on later
like any other that lost the server.

## Trying out a restore

Now and then the server has the agent try a backup: it restores up to 5 files (200 MiB, or one larger
file) into the folder `trial` of its own data, which only the system, the administrators and the
agent's user may open, compares content, size and time with the backup and removes them again. Before
that it reads up to 15 originals, until enough of them are proven: the server gives out only files the
agent has shown to have, unchanged since the backup. It follows no link for that and fetches nothing
from a cloud service. When none is unchanged there is no trial, and the web interface says so. What a cut-off trial left is removed when the agent starts.

## Whole disks

The agent backs up a whole disk as an image and writes it back, on Windows and Linux. macOS has no
list of disks. Disks need the service (administrator or root rights). A disk is recognized by its
serial number and size, not by its path; a disk without a serial number, or two that cannot be told
apart, cannot be chosen. On Windows a disk without a serial number is only recognized by an
identifier that is unique in the world (EUI-64 or NAA). Disks on USB are marked as removable in the
list; many USB bridges report a serial number of their own, or the same one for every case, so
check size and model before writing to such a disk. When something of the computer does not answer
(a volume, a drive, the table of what is mounted), nothing is offered as a target and the backup of
a disk fails.

**Backing up.** Every byte of the disk goes into the image.

- Windows: the NTFS volumes of the disk, also the running system, are read from one set of shadow
  copies, and only their used clusters; free space is stored as zeros. Everything else (partition
  table, EFI partition, gaps, other file systems) is read from the disk. A volume of another file
  system, and every volume that is not read from a shadow copy, is locked for the run; when it is in
  use it is read all the same and the run ends with a warning that names it. A BitLocker volume has to be unlocked; the image then
  holds it in the clear, so BitLocker has to be turned on again after a restore. A locked volume
  fails the run. Dynamic disks, Storage Spaces and volumes that span disks are not supported.
- Linux: only a disk of which nothing is mounted, swapped on or held by LVM, RAID or dm-crypt. It
  is held exclusively while it is read, so nothing can be mounted from it, and the run fails when
  something is written to it meanwhile. The system a computer runs from is therefore never
  backed up this way. A disk for which the system counts no writes (`queue/iostats` is 0) is not
  backed up, because such a write would go unnoticed.

A run ends with a warning when the disk of that serial number and size has another partition table
(GPT disk GUID or MBR signature) than at the last backup.

**Writing back.** The target is chosen by its identity and has to be at least as large as the disk
of the image and have the same sector size; both are checked before anything is written. The sector
size is measured at the backup and stored with it: an image without it, such as one of a file or
device path, is not written to a whole disk. The disk of
the running system, the disk the agent runs from and a disk in use are refused. The partition tables
of the target are wiped first and written last, so a restore that breaks off leaves nothing that
could be started; order it again. When the agent is restarted during a restore, it goes on only
if the target still has the table it had when the order was taken, or none because writing had
begun. Every block is read back past the cache of the system and
compared. On a larger GPT disk the second table is moved to the end; the added space stays
unallocated.

## Programs before and after a backup

A job can name a program to run before and one to run after each backup, for example to dump a
database. The server only sends the name; the program itself has to lie in the `hooks` folder of the
agent, which the installation makes:

| System | Folder |
| --- | --- |
| Windows | `C:\Program Files\Hangar Backup\data\hooks` |
| Linux | `/var/lib/hangar-backup-agent/hooks` |
| macOS | `/Library/Application Support/Hangar Backup/data/hooks` |

- Windows runs `.exe` and `.ps1` files, Linux and macOS executable files. Names may hold letters,
  digits, `-`, `_` and `.` and start with a letter or digit.
- The folder and everything in it, also in folders below, may be changed only by the system and the
  administrators, and nothing in it may be a link: a program loads libraries and scripts from beside
  it. Otherwise nothing is run or offered, and the message names the file. On Windows a file that was
  moved there keeps its old rights; give everything to the administrators:
  `icacls <hooks> /setowner *S-1-5-32-544 /T` and `icacls <hooks>\* /reset /T`.
- While a program runs, what lies at the top of the folder cannot be changed (Windows). Write logs and
  other files somewhere else.
- It runs with the rights of the agent, without a shell and with no arguments. `HANGAR_BACKUP_JOB` is
  the name of the job, and for the program after also `HANGAR_BACKUP_RESULT` is `succeeded`,
  `warnings`, `failed` or `cancelled`. Its output is thrown away.
- The name of the job comes from the server. Use it as text only and never run it or build a command
  from it (no `Invoke-Expression`, no `eval`, always quote it). A name with control characters is not
  handed to a program, which then counts as failed.
- It may run for an hour, then it is ended with every program it started. When the agent is stopped,
  the program before is ended at once and the program after gets 20 more seconds. On Windows, what a
  running program started also ends when the agent is ended by force.
- When the program before fails (exit code other than 0), no backup is made and the run has failed.
  The program after runs in any case; when it fails, the run has a warning. A PowerShell script
  fails only with `exit` and another number than 0, or with an error that ends it.

### Ready programs for databases and containers

In a terminal as administrator, or with `sudo`:

```sh
hangar-backup-agent hook-template <postgresql|mariadb|sqlite|docker>
```

writes a program before and one after into the hook folder, never over a file that is there. The
command prints their names. Read the one before, fill in what it asks for, and name both in the job
under **Programs before and after**. On Windows the program is
`C:\Program Files\Hangar Backup\service\hangar-backup-agent.exe`.

| Kind | What it does | What you fill in |
| --- | --- | --- |
| `postgresql` | exports every database with `pg_dumpall` | a password, if needed, in `pgpass` of the account the agent runs as, never in the program |
| `mariadb` | exports every database with `mariadb-dump` or `mysqldump` | if needed, a file `my.cnf` beside the program |
| `sqlite` | copies the databases you name with `sqlite3`; on Windows put `sqlite3.exe` beside the program | the paths of the databases |
| `docker` | stops the containers you name and starts them after the backup | the names of the containers |

- The programs run as the system or root, so they take `pg_dumpall`, `mariadb-dump`, `docker` and
  `sqlite3` only from folders of the system, never from the `PATH`: on Windows from
  `C:\Program Files` (and `sqlite3.exe` from beside the program), on Linux and macOS from
  `/usr/bin` and the like (Linux also `/usr/local/bin`). What lies elsewhere, as with Homebrew, is
  not found; write its full path into the program, and only one that nobody but root can change.
  Homebrew's folder belongs to the user who installed it, who would then run programs as root.
- Docker Desktop installed for one user only lies in that user's folder and is not used: that user
  could replace it. Install it for all users.
- `sqlite` refuses a database that is a link or lies in a folder that is one (exit code 4; only the
  database and its folder are looked at, not the folders above). It opens the databases read-only,
  so a journal somebody put beside them is not played back
  with the rights of the agent. A database without a write-ahead log (WAL) may then fail after a
  crash of the application, until the application has cleaned up by itself, which usually means
  starting it once. The copies are named `1.db`, `2.db` and so on, in the order of your lines.
- Name only databases in folders that nobody but the system, the administrators and the
  application itself can write to: whoever can write there can put another file in the place of the
  database, and the copy of it goes into the backup.
- The exports go into `export/<kind>` beside the hook folder, which only the system and the
  administrators can open. Add that folder to the job; the program after empties it. To get an export
  back, restore it into a folder of your choice: no restore writes into the agent's own folders.
- A container that was removed or renamed while it was stopped is forgotten, and the run has a
  warning with exit code 8. Every container that started leaves the list at once, so one that you
  stop by hand later stays stopped.
- For `docker`, add the folders in which the containers keep their data to the job. A volume that
  only Docker knows the place of, as with Docker Desktop, is not reached this way.
- Each stopped container is noted before it is stopped. The program after starts them again, also
  after a failed backup. A container that stood still before stays so.
- That every program after is still owed until it has succeeded is noted on the disk. After a crash
  or a power cut, or when it failed, the agent runs it again: every 5 minutes for an hour and then
  once a day. Orders from the server go first, and one such try may take 5 minutes, not an hour.
  The next backup has a warning that names what is still owed, also when the program is gone
  meanwhile. This holds for every program after, not only these.

## Moving to a new computer

When a user folder has another name on the new computer, what the backup has in or below the old
folder is restored in or below the new one, and everything else where it came from. Folder names are
compared as a whole, on Windows without regard to case. Links in the backup stay as they are: one
that points into the old folder still does. Owners and permissions come back as on any other device,
and if two files of the backup would end up in one place, the second is left out and named.

## A new token for a computer

Versions before 0.2.0 backed up the agent's access file, which holds the token of the computer, when
a job covered its folder (such as `C:\`, `/` or `/var`). Who can download from such a backup can act
as that computer. To give it a new token:

1. In the web interface open **Settings** of the computer and choose **Detach**. The old token counts
   no more; the backups stay.
2. Choose **Add computer** and run `hangar-backup-agent install "<invite>" --replace` on it (run by
   hand: `connect` instead of `install`). It is a new computer for the server.
3. In **Settings** of the old entry choose **Move to a new computer** to take over its jobs, and give the new one to
   the members who had the old one.

## What a restore leaves alone

No restore, of files or of an image, writes into the agent's own folders (its data with the hook
folder and the access to the server, its status and its programs; on Linux and macOS also the files
that start it). Such entries are named in the result and left out, also when a whole drive is
restored. Everything else is written with the rights of the agent, so whoever controls the server
controls what a restore writes.

On Windows, restoring into a chosen folder that was there and that everyone who can sign in may open
(such as most folders on a second drive) ends with one warning that names it: what is restored there
is open to them too. A folder of one account is not warned about, and neither is a restore to the
original place, whose folders stay as they were.

An order with `no_links` is for somebody who does not have the rights of the agent. Such a restore
follows no link from the drive or `/` down: no symbolic link, no junction and, on Windows, no folder
that another program put a reparse point on, also above what was chosen and on the way to the folder
to restore into. Every folder on the way is opened without following links and held open while
something is written in it, so exchanging one meanwhile leads nowhere. What lies behind a link is left
out and the entry is named; a link that is itself in the backup is restored as a link. That has a
price:

- On macOS `/tmp`, `/var` and `/etc` are links. Choose `/private/tmp` and the like as the folder.
- On Windows nothing is restored to a share (`//server/share`), to a letter for one, or to a letter
  that stands for a folder: only the other computer knows what is a link there. The admin's own
  restores work there as before.
- On Linux and macOS a folder that is there already keeps its owner, permissions and time unless it
  belongs to the user it belonged to in the backup: somebody could have given a folder of another
  user that name. Where others than its owner and root can rename the folder, it also keeps them
  when the backup would let more people in or give it another group. The restore names each such folder.
  New folders and all files come back as they were. A folder that a restore left unfinished when it was
  cut off counts as new only for the same place and the same backup, otherwise as one that is there;
  one left by an agent before 0.2.0 always does.
- A restored link keeps the time of the restore where the system sets the time of a link only by its
  name, as Linux before 5.8 does, and the restore names it.

A restore on Linux and macOS holds every folder on the way open, so it goes only as many folders
deep as the agent may have files open, less 128 (896 with a limit of 1024, 128 with 256). What lies
deeper is named and left out; the rest is restored. A trial takes no path of more than 128 names.
Backups have no such limit on Windows and Linux; macOS takes no path of more than 1023 bytes, so a
backup there leaves out what lies deeper, with a warning.

## Earlier versions of a file

On Windows the installation adds **Earlier versions (Hangar Backup)** to the menu of files and
folders in the Explorer (on Windows 11 under **Show more options**), in the language of whoever
installed. It opens the web interface at that file, or at that folder in the newest backup that has
it, where you sign in as the admin. The agent itself hands out no old files. An agent that updates
itself adds what is new in the menu when it starts again.

There is no such entry on Linux and macOS: the server's address lies in a folder only root may read
on Linux, Nautilus has no menu entry for all users without an extension, and a quick action of macOS
is an Automator package of its own.

## Measuring and checking before deleting

The web interface can ask a device what a job would take, and whether everything in a folder is
backed up. The agent walks the folders by the rules of a backup (links are not followed, its own
files and what only lies in the cloud are not looked into) and reads folders and metadata, never a
file. It looks for at most 60 seconds and then says that the answer is a part. It needs no rights
beyond those of a backup. A first backup is counted the same way beside the backup itself, so that
the web interface can say how far it is.

## Opening an export

A backup taken along as a file (`.hbexport`) opens on any computer that has the agent, installed or
only downloaded, without a server and without the rights of an administrator:

```sh
hangar-backup-agent open-export backup-12.hbexport .
```

It asks for the password of the file without showing it, or takes the first line of its input in a
script. The ZIP gets its name in the folder only once the whole file has proven genuine, so nothing is
left of a damaged one, after a wrong password or after Ctrl+C, and it never replaces a file that is there.
Only a run that was ended by force, by a power cut or the task manager, can leave a file called
`<name>.zip.<number>.part`: it holds decrypted content, so delete it. How the
file is made: [export-format.md](export-format.md).

## Waking the computer

The admin can let a computer wake from sleep for its schedule. The agent sets one alarm a minute
before the next time, keeps the computer awake around it and while a backup runs, and never touches
an alarm of another program. It offers this only where it can do it:

| System | How | Offered when | Back to sleep |
| --- | --- | --- | --- |
| Windows | a waitable timer that resumes | sleep (S3) or hibernation, wake timers allowed on mains in the power plan; not on Modern Standby | Windows does it by itself |
| Linux | `timerfd` with `CLOCK_REALTIME_ALARM` | the right `CAP_WAKE_ALARM` and a clock that may wake | the agent suspends a computer again that it woke, when nobody is signed in and it has been idle for 2 minutes; `systemd` 248 or newer |
| macOS | `pmset schedule wake`, owner `hangar-backup` | the agent runs as root | macOS does it by itself |

No wake during a pause, and not on battery where the schedule waits for mains. A Linux service
installed by an earlier version has to be installed again once: its unit took the right to wake.

## Updating itself

The admin can order a newer agent in the web interface. The installed service takes it only when the
release key signed it for this system and it is newer. It first runs the new program as a test
(it has to start and reach the server), then changes places with it and keeps the old one beside it.
A new agent that does not reach the server within 10 minutes, or fails to start 3 times, gives way
to the old one. It waits for backups, restores and programs that are still owed. The icon is updated
along with it. An agent built without the release key, and one run by hand, does not do this.

## Install with a package

Each release from 0.2.0 on carries packages besides the programs: `.deb` and `.rpm` (amd64 and
arm64), `.msi` (x86_64 and aarch64) and `.pkg` (macOS, both processors). A package installs the
agent in the same places, with the same service and rights as **Add computer** does, and needs no
invite: the service waits, and you connect the computer afterwards. A file with `-unsigned` in its
name is not signed; the release text says what a release is signed with.

| System | Install | Then connect (invite from **Add computer**) | Remove, connection stays | Remove with the connection |
| --- | --- | --- | --- | --- |
| Debian, Ubuntu | `sudo apt install ./hangar-backup-agent_<version>_amd64.deb` | `sudo /usr/local/bin/hangar-backup-agent install "<invite>"` | `sudo apt remove hangar-backup-agent` | `sudo apt purge hangar-backup-agent` |
| Fedora and other RPM | `sudo dnf install ./hangar-backup-agent-<version>.x86_64.rpm` | the same | `sudo dnf remove hangar-backup-agent` | first `sudo hangar-backup-agent uninstall --delete-data`, then remove |
| Windows | double click the `.msi`, or `msiexec /i <msi> /qn` | double click the installer from **Add computer**, or as administrator `"C:\Program Files\Hangar Backup\service\hangar-backup-agent.exe" install "<invite>"` | **Installed apps**, or `msiexec /x <msi>` | `msiexec /x <msi> DELETEDATA=1` |
| macOS | `sudo installer -pkg <pkg> -target /` | `sudo "/Library/Application Support/Hangar Backup/hangar-backup-agent" install "<invite>"` | `sudo ".../hangar-backup-agent" uninstall`, then `sudo pkgutil --forget com.feoren.hangar-backup.agent` and delete the `package` folder | `uninstall --delete-data` |

- A package over an installed agent, however it was installed, keeps its connection and settings.
- The package only owns a copy of the programs in a folder of its own
  (`/usr/lib/hangar-backup-agent`, `...\Hangar Backup\package`). The installed program is not a file of
  the package, so [updating itself](#updating-itself) keeps working, and the version your package
  manager shows may then be older than the one that runs.
- The package does not start the icon beside the clock itself; it appears at the next sign-in.
- A first installation that fails is taken away again. `apt purge` keeps the data when another
  installation of the agent is still there.
- A package never puts an older program over a newer one, so reinstalling an old package keeps what
  updated itself.
- On Linux without a running systemd (a container, an image being built) the package only places its
  copy and says which command finishes the installation.

### Check what you downloaded

With a signed release: `gpg --import hangar-backup-release.asc`, then
`gpg --verify SHA256SUMS.asc SHA256SUMS` and `sha256sum -c --ignore-missing SHA256SUMS`; for RPM also
`rpm --import hangar-backup-release.asc && rpm -K <rpm>`. Compare the key's fingerprint with the one
published by the project. Every release also has a provenance:
`gh attestation verify <file> -R feoren/hangar-backup`.

## Build it yourself

Get an invite from **Add computer** in the web interface, opened with the server's network address: an
invite made on `localhost` works on no other computer. Then install the agent as a service, in a
terminal as administrator or with `sudo`:

```sh
cargo build --release
target/release/hangar-backup-agent install "https://your-server:8480/invite#..."
```

Run it from a folder that only you can write to. `install` without an invite updates the agent to this
version, `uninstall` removes it. The icon, `hangar-backup-tray`, is installed too: the one
beside the agent, otherwise the server's. On Windows everything lies in
`C:\Program Files\Hangar Backup`, on Linux it needs systemd. The installation is untested on Linux
so far, and on macOS the whole agent is.

## Run it by hand

For your own files only, without administrator rights:

```sh
hangar-backup-agent connect "https://your-server:8480/invite#..."
hangar-backup-agent run
```

It then keeps its access in your user folder; `HANGAR_BACKUP_AGENT_DIR` names another one. Choose a
folder that nobody else can change, nor rename or delete in a folder above it; the agent says at its
start when somebody can. Use an empty folder: the agent deletes `trial` and `hive-` folders in it,
writes no restore into it and says at its start when it holds other files.
