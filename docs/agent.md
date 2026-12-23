# Agent guide

What the agent does on a computer, how to install it by hand and what the icon beside the clock
shows. To add a computer the easy way, choose **Add computer** in the web interface, see the
[README](../README.md#3-back-up-a-computer).

## What it backs up

- A full backup reads every file. Incremental and differential ones go by size and times, which a
  few programs on Windows do not change when they write, so make a full one from time to time. Each
  job makes either incremental or differential ones between the full ones, as chosen when it is made.
- Installed as a service, the agent backs up the files of every user, also when nobody is signed in.
  Run by hand, it backs up what your user may read.
- Pipes, sockets and devices are left out, on Linux also `/proc`, `/sys`, `/dev` and `/run`.

## The icon beside the clock

On Windows and macOS `hangar-backup-tray` shows the logo with a dot:

| Dot | Meaning |
| --- | --- |
| green | everything is backed up |
| yellow | a backup is missing or has gaps |
| red | the last backup failed |
| blue | a backup is running |
| gray | the agent is not running or has no job |

The installation shows it at once on Windows, which may first hide it behind the arrow beside the
clock. A click opens a window with the state, the jobs, a chart of the last backups with the share
that succeeded, and the history; the right button opens its menu.

The icon also reminds you on the desktop when the last backup of a job failed, or when a job with a
schedule had no good backup for too long: 5 days, or, when its times lie further apart, the longest
time between two of them and one day more (a weekly job: 8 days). A job without a schedule is never
called too old, and one that is switched off is not reminded of at all. A backup with warnings counts
as good. Each trouble is told once and at most once a day. The first 10 minutes after it starts it stays
quiet, so the agent can catch up. While a due backup waits for the limits below, the icon says why.

**Back up now** starts every job that is switched on, the button beside a job only that one.
Everybody signed in at the computer may do that, at most once a minute for each job, and for a job
with [programs before or after it](#programs-before-and-after-a-backup) no sooner than 15 minutes after
its last backup ended; everything else is managed in the web interface.

## Limits

The admin can limit each device in the web interface: how fast backups send, and that scheduled
backups wait while the computer runs on its battery or on a metered connection. A backup that waited
is made once, as soon as the reason is gone. So a notebook that is rarely plugged in gets no
scheduled backup for as long as that lasts, and the server reports the job as overdue. A backup started
by hand that reads as much as the missed one stands for it. What somebody starts by hand begins at once, and a
running backup is not stopped. Windows tells a metered connection from version 2004 on, Linux only
with NetworkManager, macOS not at all. What a system does not tell counts as neither.

On a network drive Windows cannot end the wait for a file that another program holds back: the run
stays at that file until it is free. A backup still reports where it stands and can be cancelled; a
restore does neither until the file is free.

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

## What a restore leaves alone

No restore, of files or of an image, writes into the agent's own folders (its data with the hook
folder and the access to the server, its status and its programs; on Linux and macOS also the files
that start it). Such entries are named in the result and left out, also when a whole drive is
restored. Everything else is written with the rights of the agent, so whoever controls the server
controls what a restore writes.

On Windows, restoring into a folder that was there and that everyone who can sign in may open (such
as most folders on a second drive) ends with a warning: what is restored there is open to them too.
A folder of one account is not warned about.

## Earlier versions of a file

On Windows the installation adds **Earlier versions (Hangar Backup)** to the menu of files in the
Explorer (on Windows 11 under **Show more options**). It opens the web interface at that file, where
you sign in as the admin. The agent itself hands out no old files.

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

It then keeps its access in your user folder; `HANGAR_BACKUP_AGENT_DIR` names another one.
