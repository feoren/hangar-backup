<p align="center">
  <img src="web/public/logo.svg" alt="Hangar Backup logo" width="96" height="96">
</p>

<h1 align="center">Hangar Backup</h1>

<p align="center"><strong>Backups of all your computers on your own server, controlled from one web page.</strong></p>

<p align="center">
  <a href="https://hangar.feoren.com">Website</a> ·
  <a href="#planned-features">Planned features</a> ·
  <a href="#try-the-skeleton">Try the skeleton</a> ·
  <a href="#security-and-privacy">Security and privacy</a> ·
  <a href="#faq">FAQ</a> ·
  <a href="CONTRIBUTING.md">Contributing</a>
</p>

<p align="center">
  <a href="#status"><img alt="Status: early development" src="https://img.shields.io/badge/status-early%20development-red"></a>
  <a href="LICENSE"><img alt="License: MIT" src="https://img.shields.io/badge/license-MIT-blue"></a>
  <img alt="Built with Rust" src="https://img.shields.io/badge/built%20with-Rust-b7410e?logo=rust&logoColor=white">
  <a href="https://buymeacoffee.com/feoren"><img alt="Buy me a coffee" src="https://img.shields.io/badge/buy%20me%20a%20coffee-support-ffdd00?logo=buymeacoffee&logoColor=black"></a>
</p>

Most people have more than one computer and a backup of none of them, or one that nobody has ever
tried to restore. **Hangar Backup is meant to be the one place that takes care of all of them.**

A server in Docker stores the backups encrypted, a web interface manages and controls everything,
and a small agent on each Windows, Linux or macOS computer does the work. It runs on your own
hardware and is open source under the MIT license.

<a id="status"></a>

> [!WARNING]
> **Hangar Backup has just been started.** You can connect computers, back them up and restore
> files in the web interface, by hand or on a schedule, but you still build the agent yourself. Do not
> rely on it for your data.

## Planned features

There is no ready-made agent to download yet. This is the goal for version
0.1.0; the
[order of work](docs/wiki/pages/decisions/0002-roadmap.md) is in the wiki.

### Backing up

- **Full, incremental and differential.** Only a full backup reads every file. The others go by size
  and times, which a few programs on Windows do not change when they write, so make a full one from
  time to time. Each job makes either incremental or differential ones between the full ones, as
  chosen when it is made. Start them by hand or on a schedule that the agent keeps in the
  computer's own time zone. A missed time is caught up once.
- **No chain of archives.** Every backup lists all its files and restores on its own. Deleting an
  old one never breaks a newer one.
- **Goes on after a break.** When the connection or the server fails, the agent starts again by itself
  and takes over what it had already done.
- **Old backups go by themselves.** Keep the last few, those of some days, or both. An empty backup or
  one with large gaps never pushes a good one out.
- **Equal data is stored once.** Files are cut into chunks, and the same chunk takes space only
  once, so another full backup costs reading time but hardly any disk space.
- **Honest results.** A file that could not be read is a warning with its path, never a silent gap.

### Restoring

- **Browse and download.** Look through any backup in the web interface and download a single file.
- **Back to a computer.** Restore folders to their original place or to another folder. Existing
  files are overwritten only if you choose that.

### Server and agents

- **One web page for everything.** Computers, jobs, history, storage and settings, in 12 languages.
- **At a glance.** What needs a look comes first, then every computer with its last 30 days, and
  charts of the new data, the results and the space saved. Dark or light, from a phone to a wide
  screen; on a phone it can be added to the home screen.
- **Connected with one invite.** The agent calls the server, never the other way round, so no port
  has to be opened on your computers.
- **No domain needed.** The server makes its own certificate, and the invite tells the agent which
  one to trust.
- **Runs in the background.** The agent is a service on Windows, Linux (systemd) and macOS
  (launchd), without a window. An icon beside the clock shows how the backups stand and starts one
  on a click.

### Not part of the first version

Images of whole disks, databases and mail servers, several admins, and copies to cloud storage.
Access lists, extended attributes and alternate data streams are not kept either.

## How it works

| Part | What it does | Runs on |
| --- | --- | --- |
| **Server** | stores the encrypted backups and serves the web interface | Docker |
| **Web interface** | manages computers, jobs, backups and restores | any current browser |
| **Agent** | reads, sends and restores files on one computer | Windows, Linux, macOS |

The reasons behind the design are in the
[foundation decision](docs/wiki/pages/decisions/0001-foundation.md), the planned interface between
the parts in the [HTTP API](docs/http-api.md).

## Try the skeleton

You need Docker with Compose, on a 64 bit Intel, AMD or ARM machine. Put
[`docker-compose.yml`](docker-compose.yml) into a folder and run:

```sh
docker compose up -d
```

In Portainer paste the file as a stack instead. Nothing else is needed: the image comes from
`ghcr.io/feoren/hangar-backup-server`. It is a development version and changes without notice.

The log shows the fingerprint of the server's certificate and a setup code for the first visit:

```sh
docker compose logs server
```

Then open <https://localhost:8480>, or the server's address from another computer. The browser warns,
because the server made its certificate itself. **From another computer, compare the certificate's
SHA-256 fingerprint with the one in the log before you enter the code.** The warning looks the same
when somebody in your network pretends to be the server.

Settings, reverse proxies, backing up the server itself and updates are in the
[self-hosting guide](docs/self-hosting.md).

`docker compose down` stops it again. The port is open for your whole network; the settings for
that and for a reverse proxy are in [.env.example](.env.example).

After 10 wrong passwords the server takes no more from that address for up to 10 minutes. With
Docker Desktop all computers look like one address, but a browser that has signed in before keeps a
count of its own, so somebody else's attempts do not keep you out of it.

Lost the password? Then only access to the server itself helps:

```sh
docker compose stop server
docker compose run --rm server reset-password
docker compose up -d
```

Lost the database `hangar-backup.db` in the data volume, but not the rest? The server then refuses to
start instead of starting anew. This makes the list of backups again:

```sh
docker compose stop server
docker compose run --rm server rebuild-database
docker compose up -d
```

If you put an older copy of the database back instead, check right after the start what each job
keeps: the copy may hold older rules.

`rebuild-database` names the computers that may connect again; remove those you had taken
out. It also names backups whose entry is damaged. The server deletes nothing more until you give such
a backup up, with the server stopped again: `docker compose run --rm server discard-manifest <number>`.

## Security and privacy

- **Encrypted on the way (TLS) and on the disk (AES-256-GCM).** A stolen backup disk is useless
  without the key, which lives in a volume of its own.
- **The server can read the backups.** It holds the key, so that the admin can browse and restore
  files in the web interface. Whoever takes over the running server can read them too. If only your
  devices may read your files, look at [Hangar Drive](https://github.com/feoren/hangar-drive).
- **Losing the key means losing the backups.** The web interface reminds you until you have saved it.
- **A computer reaches only its own backups** and cannot delete any.

Please report security issues privately as described in [SECURITY.md](SECURITY.md).

## FAQ

**Can I use it already?**
Not for data you care about. Backing up and restoring work, but there is no ready-made agent to
download yet. Please use another backup program until the first release.

**What is the difference to Hangar Drive?**
Hangar Drive keeps folders the same on all your computers, end-to-end encrypted. Hangar Backup will
keep earlier states of a computer, so that you can go back to them, and its server can read them.

**What will it cost?**
Nothing. Server, agent and web interface are open source under the MIT license.

## Build from source

The server as a container, from this checkout:

```sh
docker compose -f docker-compose.yml -f docker-compose.build.yml up -d --build
```

Without Docker you need Rust, Node.js 24 and pnpm. Build the web interface first, because the server embeds it:

```sh
cd web && pnpm install && pnpm build && cd ..
cargo run -p hangar-backup-server     # https://localhost:8080
cargo run -p hangar-backup-agent -- --version
```

The agent connects with an invite, which **Add computer** in the web interface shows. Open the web
interface with the server's network address for that: an invite made on `localhost` works on no other
computer. Then install the agent as a service, in a terminal as administrator or with `sudo`:

```sh
cargo build --release
target/release/hangar-backup-agent install "https://your-server:8480/invite#..."
```

Run it from a folder that only you can write to. The service starts with the computer, also when
nobody signs in, and backs up the files of every user. `install` without an invite updates it to
this version, `uninstall` removes it. The icon beside the clock, `hangar-backup-tray`, is installed
too when it lies beside the agent. On Windows everything lies in `C:\Program Files\Hangar Backup`,
on Linux it needs systemd. On macOS it is untested so far.

For your own files only, without administrator rights, run it by hand instead:

```sh
hangar-backup-agent connect "https://your-server:8480/invite#..."
hangar-backup-agent run
```

On Windows and macOS `hangar-backup-tray` shows an icon beside the clock, the logo with a dot: green
when everything is backed up, yellow when a backup is missing or has gaps, red when the last one
failed, blue while one is running, and gray when the agent is not running or has no job. The
installation shows it at once on Windows, which may first hide it behind the arrow beside the clock.
A click on it opens a window with the state, the jobs, a chart of the last backups with the share
that succeeded, and the history; the right button opens its menu. **Back up now** starts every job
that is switched on, the button beside a job only that one. Everybody signed in at the computer may
do that, at most once a minute for each job; everything else is managed in the web interface.

Run by hand it keeps its access in your user folder; `HANGAR_BACKUP_AGENT_DIR` names another one. It
backs up what your user may read. Pipes, sockets and devices are left out, on Linux also `/proc`,
`/sys`, `/dev` and `/run`.

Without other settings the server keeps its data in `data/` and its key in `config/` of the current
folder; `HANGAR_BACKUP_DATA` and `HANGAR_BACKUP_CONFIG` name others.
`HANGAR_BACKUP_AGENTS` names the folder with the agent programs the web interface offers for
download when you add a computer; without it there are none. The image sets `/agents`, which holds
the Linux agent of its own architecture.

Layout, development mode and the check suite are in [CONTRIBUTING.md](CONTRIBUTING.md).

## The Hangar family

| Product | What it does |
| --- | --- |
| **[Hangar](https://github.com/feoren/hangar)** | Run AI coding agents in parallel and as a team, all in one window. |
| **[Hangar Note](https://github.com/feoren/hangar-note)** | Your Hangar notes in an app of their own and as sticky notes on the desktop. |
| **[Hangar Drive](https://github.com/feoren/hangar-drive)** | Keeps your folders the same on all your computers, end-to-end encrypted, through your own server. |
| **[hangar-server](https://github.com/feoren/hangar-server)** | Your team's own server for Hangar, end-to-end encrypted. |
| **Hangar Backup** (this repository) | Backups of all your computers on your own server. In early development. |

## Contributing

Bug reports, ideas and pull requests are welcome. [CONTRIBUTING.md](CONTRIBUTING.md) explains the
check suite and the guidelines, [`docs/wiki`](docs/wiki/index.md) records how things work and why.

## Support

Hangar Backup is free and made in spare time. If you like the idea, you can
[buy me a coffee](https://buymeacoffee.com/feoren). Thank you!

## License

[MIT](LICENSE). The name Hangar and the logo are not part of that license: forks need their own
name, see [TRADEMARKS.md](TRADEMARKS.md).
