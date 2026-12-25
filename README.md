<p align="center">
  <img src="web/public/logo.svg" alt="Hangar Backup logo" width="96" height="96">
</p>

<h1 align="center">Hangar Backup</h1>

<p align="center"><strong>Backups of all your computers on your own server, controlled from one web page.</strong></p>

<p align="center">
  <a href="https://github.com/feoren/hangar-backup/releases/latest">Latest release</a> ·
  <a href="#get-started">Get started</a> ·
  <a href="docs/self-hosting.md">Self-hosting guide</a> ·
  <a href="#security-and-privacy">Security</a> ·
  <a href="#faq">FAQ</a> ·
  <a href="https://hangar.feoren.com">Website</a>
</p>

<p align="center">
  <a href="https://github.com/feoren/hangar-backup/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/feoren/hangar-backup/actions/workflows/ci.yml/badge.svg"></a>
  <a href="https://github.com/feoren/hangar-backup/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/feoren/hangar-backup"></a>
  <a href="#status"><img alt="Status: beta" src="https://img.shields.io/badge/status-beta-orange"></a>
  <a href="LICENSE"><img alt="License: MIT" src="https://img.shields.io/badge/license-MIT-blue"></a>
  <img alt="Built with Rust" src="https://img.shields.io/badge/built%20with-Rust-b7410e?logo=rust&logoColor=white">
  <a href="https://buymeacoffee.com/feoren"><img alt="Buy me a coffee" src="https://img.shields.io/badge/buy%20me%20a%20coffee-support-ffdd00?logo=buymeacoffee&logoColor=black"></a>
</p>

Most people have more than one computer and a backup of none of them, or one that nobody has ever
tried to restore. **Hangar Backup is the one place that takes care of all of them.**

A server in Docker stores the backups encrypted, a web interface manages and controls everything,
and a small agent on each Windows, Linux or macOS computer does the work. It runs on your own
hardware and is open source under the MIT license.

<picture>
  <source media="(prefers-color-scheme: light)" srcset="docs/images/hangar-backup-light.png">
  <img alt="The overview of Hangar Backup in the browser. At the top it says One job needs a look: Family files on Family laptop, The last backup is missing files. Then the Protection check, 5 of 6 done, where only Signing in with two steps is open. Below it the computers: Office PC, online, with the jobs Documents and Photos, and Family laptop, offline and last seen 2 hours ago. Each job shows its folder, how the last backup ended and when, a bar for each of the last 30 days, tall for a full backup, and the buttons Get files back and Back up now" src="docs/images/hangar-backup-dark.png">
</picture>

<a id="status"></a>

> [!NOTE]
> **Hangar Backup is in beta.** Backing up and restoring work and are tested, but features and settings
> may still change between versions. Do not rely on it for your only copy yet. On Linux the packages
> are tested in containers with Debian, Ubuntu and Fedora; on macOS the agent is built but untested. The rescue stick is tested
> in virtual machines with Secure Boot: start it once on your own computer before you need it. A
> release says in its text what is signed; a package with `-unsigned` in its name is not, and Windows
> then warns before it starts the agent.

## Get started

Hangar Backup has two parts: one **server** that stores the backups, and an **agent** on each
computer. You install only the server yourself; its web interface hands out the agents.

### 1. Start the server

You need Docker with Compose, on a 64 bit Intel, AMD or ARM machine. A NAS with Docker works too.

```sh
mkdir hangar-backup && cd hangar-backup
curl -fsSLO https://raw.githubusercontent.com/feoren/hangar-backup/main/docker-compose.yml
docker compose up -d
docker compose logs server
```

In Portainer, paste [`docker-compose.yml`](docker-compose.yml) as a stack instead. No other file is
needed: the image comes from `ghcr.io/feoren/hangar-backup-server`.

### 2. Open the web interface

1. Open `https://<address of the server>:8480`. The browser warns, because the server made its
   certificate itself.
2. **Compare the certificate's SHA-256 fingerprint with the one in the log** before you enter
   anything. The warning looks the same when somebody in your network pretends to be the server.
3. Enter the setup code from the log and choose the admin password.
4. Save the recovery key somewhere apart from the backups. Without it, a lost key means lost
   backups.

### 3. Back up a computer

1. Choose **Add computer** (or install a [package](docs/agent.md#install-with-a-package) and connect afterwards). Windows gets an installer to download, Linux and macOS one line for the
   terminal. Open the web interface with the server's network address for this: an invite made on
   `localhost` works on no other computer. The server brings the Linux agent only for its own kind of
   processor.
2. Make a job: pick the folders and when they are backed up.
3. Restore a file now and then. Only then do you know that your backup works.

The port is open for your whole network. Settings, reverse proxies, updates and backing up the
server itself are in the [self-hosting guide](docs/self-hosting.md); what the agent does on a
computer is in the [agent guide](docs/agent.md).

## Features

### Backups that take care of themselves

- **Full, incremental and differential.** Start them by hand or on a schedule that the agent keeps
  in the computer's own time zone. A missed time is caught up once.
- **No chain of archives.** Every backup lists all its files and restores on its own. Deleting an
  old one never breaks a newer one.
- **Equal data is stored once.** Files are cut into chunks, and the same chunk takes space only
  once, so another full backup costs reading time but hardly any disk space.
- **Goes on after a break.** When the connection or the server fails, the agent starts again by
  itself and takes over what it had already done.
- **Old backups go by themselves.** Keep the last few, those of some days, or both. An empty backup
  or one with large gaps never pushes a good one out.
- **Whole disks as an image.** On Windows also the disk with the running system, on Linux a disk that
  is not in use. A job can also keep the image of one large file, such as a virtual disk. Later
  backups store only the blocks that changed.
- **Quick with many small files.** The agent sends and restores several of them at once.
- **Honest results.** A file that could not be read is a warning with its path, never a silent gap.
- **Tried out by itself.** Once a week every computer restores a few files it still has, compares them
  and deletes them again. The job says whether it worked.
- **You know what you get.** Before the first backup a job says how much it takes and about how long,
  and leaves out temporary files, caches and the like with one tick.
- **Safe to delete?** Before you delete a folder from a computer, one page tells you whether everything
  in it is in your backups.
- **At the right moment.** A job can start when its drive is plugged in, wake the computer, and wait
  while it runs on battery or a metered connection. Pause a job or a whole computer whenever you
  like.
- **Databases and Docker.** Ready-made scripts for PostgreSQL, MariaDB, SQLite and containers run
  before and after a backup.

### Files back in a few clicks

- **Browse, search and download.** Pick a backup in a calendar, look at photos as tiles, preview
  pictures, PDF files and text, and download a file or a whole folder as a ZIP.
- **Find what was deleted long ago.** One search goes through all backups of all computers, every file
  has a page with its earlier versions, and two backups can be compared.
- **See what changed.** Move through all backups of a folder with a slider, and compare two versions
  of a text or a picture side by side.
- **Earlier versions with a right-click.** On Windows a file or folder in the Explorer leads straight
  to them.
- **Share by link.** Whoever has the link downloads that one file or folder without an account, with
  a password if you like. It expires after the days you choose, and you can end it at any time.
- **Take a backup along.** A backup or a folder becomes one [encrypted file](docs/export-format.md)
  that the agent opens without the server.
- **A computer that no longer starts.** Start it from a [rescue stick](docs/rescue-stick.md) with a
  code from the web interface and write its disk back from the server. Single files come out of the
  image without it.
- **Move to a new computer.** It takes over the jobs and files of the old one in a few steps.
- **Back to a computer.** Restore folders to their original place or to another folder, and watch
  the progress.
- **Nothing is overwritten unasked.** Existing files are replaced only if you choose that; you can
  also keep both versions.

### One page for all computers

- **Tells you when something is wrong.** By e-mail, on your phone or through a webhook, when a backup
  fails or does not come, and with a short report every week if you like.
- **A standstill is noticed.** The icon beside the clock says so when the server does not answer for
  hours or the agent is not running, and a
  [monitoring service](docs/self-hosting.md#when-the-server-itself-is-down) can warn you when the
  server itself is down.
- **Several users.** Invite others and give them single computers. They see only those backups and
  get their files back themselves; a list shows you who did what.
- **Lock period.** For as many days as you choose nobody can delete a backup in the web interface,
  not even with your password.
- **A second copy.** The server checks its backups and copies them to another disk, a NAS or online
  storage.
- **Silent gaps are found.** The server says so when a folder is suddenly empty or a job has brought
  nothing new for weeks.
- **At a glance.** What needs a look comes first, then every computer with its last 30 days, in groups
  if you like. A running backup shows its speed and the time left, and a map shows what takes the
  most space.
- **Ready for the bad day.** An emergency sheet to print says what to do when a computer or the server
  fails, and a drill in five steps shows twice a year whether it would work.
- **Sign in with a passkey.** Finger, face or PIN instead of the password, when the server has a name
  and a valid certificate.
- **The same job on several computers.** Transfer a job, and you see beforehand which of its folders
  exist there.
- **Connected with one invite.** The agent calls the server, never the other way round, so no port
  has to be opened on your computers.
- **No domain needed.** The server makes its own certificate, and the invite tells the agent which
  one to trust.
- **Up to date with one click.** The web interface updates the agents, one or several at once; they
  take only signed versions. For the server itself it shows the command, and looks for new versions
  only if you turn that on.
- **Runs in the background.** The agent is a service on Windows, Linux (systemd) and macOS (launchd).
  On Windows and macOS an icon beside the clock shows how the backups stand and starts one on a
  click.

Twelve languages, dark and light, from a phone to a wide screen; on a phone the page can be added to
the home screen.

### Not part of it yet

Images of whole disks on macOS or of a Linux system while it runs, mail servers, and more than one
admin.
Access lists, extended attributes and alternate data streams are not kept either. What comes next
is in the [order of work](docs/wiki/pages/decisions/0002-roadmap.md).

## Screenshots

<table>
  <tr>
    <td width="50%" valign="top">
      <picture>
        <source media="(prefers-color-scheme: light)" srcset="docs/images/hangar-backup-add-computer-light.png">
        <img alt="The dialog Add computer with the tabs Windows, Linux and macOS. Linux is chosen and shows one line for the terminal that downloads the agent from backup.example.org and installs it with the invite, a Copy button, the note that the invite works once until December 17, 3:05 PM, and Waiting for the computer" src="docs/images/hangar-backup-add-computer-dark.png">
      </picture>
      <br><sub>Add a computer: an installer for Windows, one line for the terminal on Linux and macOS.</sub>
    </td>
    <td width="50%" valign="top">
      <picture>
        <source media="(prefers-color-scheme: light)" srcset="docs/images/hangar-backup-job-light.png">
        <img alt="The page New backup job for Office PC. Step 1, What do you want to back up: Files and folders is chosen instead of Whole disk or Image. Found on the computer and ticked are Documents, Pictures and Desktop; Browser and Saved games are not. Below them are the folders D:\Music and D:\Videos, chosen by hand, and the button Choose other folders" src="docs/images/hangar-backup-job-dark.png">
      </picture>
      <br><sub>A new job proposes what is on the computer. Often two clicks are enough.</sub>
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <picture>
        <source media="(prefers-color-scheme: light)" srcset="docs/images/hangar-backup-history-light.png">
        <img alt="The history, with a choice of computer, job and result on top: a completed restore of Projects on MacBook Air at the top, then the backups of today and yesterday with their time, job, computer, kind and size. All are complete except Family files on Family laptop, which is marked With gaps. Each has the button Get files back" src="docs/images/hangar-backup-history-dark.png">
      </picture>
      <br><sub>Every backup and restore with its result. Gaps are named, not hidden.</sub>
    </td>
    <td width="50%" valign="top">
      <picture>
        <source media="(prefers-color-scheme: light)" srcset="docs/images/hangar-backup-photos-light.png">
        <img alt="A folder of a backup, Lake weekend, with its photos as tiles instead of a list. Each tile shows the picture, its name, size and date, and has buttons for earlier versions, for sharing and for downloading. Harbor.jpg is ticked, and the bar at the bottom says 1 selected and has the buttons Clear selection and Restore" src="docs/images/hangar-backup-photos-dark.png">
      </picture>
      <br><sub>Look through any backup, photos as tiles, and restore what you tick.</sub>
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <picture>
        <source media="(prefers-color-scheme: light)" srcset="docs/images/hangar-backup-statistics-light.png">
        <img alt="The statistics of the last 30 days: 97% of the backups successful, 347 backups kept, and 98% of the space saved because equal data is stored only once. Below them the storage used over time, now 352 GB, with 508 GB free and the note that the storage is full in 13 months if this goes on, then the new data and the backups per day" src="docs/images/hangar-backup-statistics-dark.png">
      </picture>
      <br><sub>How much is stored, how much space is saved and how the backups went.</sub>
    </td>
    <td width="50%" valign="top">
      <picture>
        <source media="(prefers-color-scheme: light)" srcset="docs/images/hangar-backup-tray-light.png">
        <img alt="The window of the icon beside the clock: Everything is backed up, last backup 2 hours ago, and the button Back up now. Below it the jobs Documents and Photos, each complete and with a start button of its own, then the history with 30 of 30 succeeded, 12.1 GB new, a chart of the new data and the last four backups" src="docs/images/hangar-backup-tray-dark.png">
      </picture>
      <br><sub>The icon beside the clock opens this window on Windows and macOS.</sub>
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <picture>
        <source media="(prefers-color-scheme: light)" srcset="docs/images/hangar-backup-find-light.png">
        <img alt="The page Find a file. A search for re went through 4 of 4 computers and found 5: one on Office PC, three on Family laptop and one on MacBook Air. Each find names its folder and the backup it is from, and whether it is still in the newest one; Rental contract.pdf no longer is. Beside each is the button Restore" src="docs/images/hangar-backup-find-dark.png">
      </picture>
      <br><sub>One search through the backups of all computers, also for what was deleted.</sub>
    </td>
    <td width="50%" valign="top">
      <picture>
        <source media="(prefers-color-scheme: light)" srcset="docs/images/hangar-backup-share-light.png">
        <img alt="The dialog Link to Boat.jpg over a folder of photos: valid until December 24, no longer working after the first download. Below it are a QR code, the link, the note that it is shown only now, and the buttons Close and Copy" src="docs/images/hangar-backup-share-dark.png">
      </picture>
      <br><sub>Share one file by link, for some days or for a single download.</sub>
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <picture>
        <source media="(prefers-color-scheme: light)" srcset="docs/images/hangar-backup-emergency-light.png">
        <img alt="The page Emergency sheet with the button Print. It names the address of the server, its version, the second copy and the fingerprint of the certificate, leaves a line for where the recovery key is kept, lists four computers with their jobs, and says step by step what to do when a file is missing, a computer does not start or the server is broken" src="docs/images/hangar-backup-emergency-dark.png">
      </picture>
      <br><sub>An emergency sheet to print, for the day the server cannot be reached.</sub>
    </td>
    <td width="50%" valign="top">
      <picture>
        <source media="(prefers-color-scheme: light)" srcset="docs/images/hangar-backup-rescue-light.png">
        <img alt="The page Rescue stick for Office PC with four steps: download the file, write it to a USB stick, start the computer from the stick, type the address and the code. The last step shows the address backup.example.org and an invented code of eight groups that works once until December 17, 3:05 PM, with the buttons Create a new code and End access" src="docs/images/hangar-backup-rescue-dark.png">
      </picture>
      <br><sub>When a computer no longer starts: four steps from a USB stick to its disk.</sub>
    </td>
  </tr>
</table>

## Security and privacy

Your backups stay on your own hardware, encrypted on the way and on the disk.

```text
  Your computers                      Your server
  +------------------+              +----------------------------+
  | agent            |     TLS      | server and web interface   |
  | reads, sends and |------------->| volume 1: encrypted backups|
  | restores files   |              | volume 2: the key          |
  +------------------+              +----------------------------+
```

- **A stolen backup disk is useless** without the key, which lives in a volume of its own. Backups
  are encrypted with AES-256-GCM.
- **A computer reaches only its own backups** and cannot delete any.
- **With the server's own certificate, the agent trusts that one only**; the invite names it. Behind
  a reverse proxy, the certificates the system trusts count.
- **Password guessing is slowed down.** After 10 wrong passwords the server takes no more from that
  address for up to 10 minutes. Signing in can also ask for a code from your phone.
- **A stolen cookie is not enough.** Each tab holds a second secret, and before protection is taken
  away the server asks for the password again.
- **Users see only what you give them** and restore a backup only to the computer it is from: to
  its original place, or into a folder a job backs up that is not one of the system.

### What it does not protect

- **The server can read the backups.** It holds the key, so that the admin can browse and restore
  files in the web interface. Whoever takes over the running server can read them too. If only your
  devices may read your files, look at [Hangar Drive](https://github.com/feoren/hangar-drive).
- **The admin can write files to every connected computer** through a restore. Choose a good
  password and give the web interface
  [a host name of its own](docs/self-hosting.md#a-host-name-of-its-own).
- **The lock period does not stop somebody who gets at the server itself.** Whoever can reach its disk
  can delete everything. A second copy that this server cannot delete helps.
- **Losing the key means losing the backups.** The web interface reminds you until you have saved it.
- **The server itself can break.** Keep [a copy of it](docs/self-hosting.md#backing-up-the-server)
  somewhere else.

Please report vulnerabilities privately as described in [SECURITY.md](SECURITY.md).

## FAQ

**Can I use it already?**
Yes, to try it and as an additional copy. It is young, so keep another backup of whatever you cannot
lose, and restore something now and then to see that it works.

**What is the difference to Hangar Drive?**
Hangar Drive keeps folders the same on all your computers, end-to-end encrypted. Hangar Backup
keeps earlier states of a computer, so that you can go back to them, and its server can read them.

**Why does Windows warn about the installer?**
The installer from the web interface carries your invite behind the program, which no code signature
covers, so Windows does not know it. The programs and packages of each release are on the
[release page](https://github.com/feoren/hangar-backup/releases/latest) with their checksums in
`SHA256SUMS`; the release text says what is signed ([code signing and privacy](docs/code-signing.md)).

**I lost the admin password. What now?**
Access to the server itself helps:
[reset the password](docs/self-hosting.md#lost-the-password).

**What if the server's database is lost?**
The list of backups can be made again from the backups themselves:
[rebuild the database](docs/self-hosting.md#lost-the-database).

**What will it cost?**
Nothing. Server, agent and web interface are open source under the MIT license.

## Build from source

The server as a container, from this checkout:

```sh
git clone https://github.com/feoren/hangar-backup.git
cd hangar-backup
docker compose -f docker-compose.yml -f docker-compose.build.yml up -d --build
```

Without Docker you need [Rust](https://rustup.rs) (the toolchain pinned in `rust-toolchain.toml`
installs itself), [Node.js](https://nodejs.org) 24 and [pnpm](https://pnpm.io). Build the web
interface first, because the server embeds it:

```sh
cd web && pnpm install && pnpm build && cd ..
cargo run -p hangar-backup-server     # https://localhost:8080
cargo run -p hangar-backup-agent -- --version
```

[CONTRIBUTING.md](CONTRIBUTING.md) explains the development mode and the check suite, the
[agent guide](docs/agent.md#build-it-yourself) how to install an agent you built.

## Architecture

```text
Computer
|  agent/                      service that backs up, restores and keeps the schedule
|  tray/                       icon beside the clock with its window (Windows, macOS)
|  hangar-backup-tls           TLS client that accepts exactly the server's own certificate
|  hangar-backup-protocol      wire types shared by server and agent
|  hangar-backup-disk          partition table of a disk, shared by server and agent
|  hangar-backup-export        encrypted export file, shared by server and agent
|
|  HTTPS, always started by the agent
v
Server (Docker image)
   server/                     axum HTTP API, SQLite, encrypted chunks and one manifest per backup
   web/                        React 19 interface, embedded in the server
```

All Rust packages form one Cargo workspace. The interface between the parts is in the
[HTTP API](docs/http-api.md), every decision with its reasons in [`docs/wiki`](docs/wiki/index.md).

## The Hangar family

Hangar Backup is part of the [Hangar](https://github.com/feoren/hangar) family. Hangar, Hangar Note,
Hangar Drive and Hangar Backup are open source (MIT); Hangar Server is source-available (Elastic
License 2.0). All of them are in beta.

| Product | What it does | Platforms |
| --- | --- | --- |
| **[Hangar](https://github.com/feoren/hangar)** | Run AI coding agents in parallel and as a team, all in one window. | Windows, Linux |
| **[Hangar Note](https://github.com/feoren/hangar-note)** | Your Hangar notes in an app of their own and as sticky notes on the desktop. | Windows 10 and 11 |
| **[Hangar Drive](https://github.com/feoren/hangar-drive)** | Keeps your folders the same on all your computers, end-to-end encrypted, through your own server. | Windows 10 and 11 |
| **Hangar Backup** (this repository) | Backups of all your computers on your own server, controlled from one web page. | Windows, Linux, macOS (agent); Docker (server) |
| **[Hangar Server](https://github.com/feoren/hangar-server)** | Your team's own server for Hangar, end-to-end encrypted. Free for one person, teams need a license. | Linux (Docker or native) |

## Contributing

Bug reports, ideas and pull requests are welcome. For larger changes, please open an issue first.
[CONTRIBUTING.md](CONTRIBUTING.md) explains the setup and the guidelines, and everyone taking part
follows the [Code of Conduct](CODE_OF_CONDUCT.md). Report security issues privately as described in
[SECURITY.md](SECURITY.md), never in a public issue.

Hangar Backup is made in spare time, without investors, ads or tracking. If it helps you, you can
[buy me a coffee](https://buymeacoffee.com/feoren). Thank you!

## License

Hangar Backup is licensed under the [MIT License](LICENSE). The name Hangar and the logo are not part
of that license: forks need their own name, see [TRADEMARKS.md](TRADEMARKS.md). Third-party
components and their licenses are listed in [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md).
