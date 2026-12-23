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

**Back up now** starts every job that is switched on, the button beside a job only that one.
Everybody signed in at the computer may do that, at most once a minute for each job; everything else
is managed in the web interface.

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
beside the agent, otherwise the server's. On Windows everything lies in `C:\Program Files\Hangar Backup`, on Linux it needs systemd. The
installation is untested on Linux so far, and on macOS the whole agent is.

## Run it by hand

For your own files only, without administrator rights:

```sh
hangar-backup-agent connect "https://your-server:8480/invite#..."
hangar-backup-agent run
```

It then keeps its access in your user folder; `HANGAR_BACKUP_AGENT_DIR` names another one.
