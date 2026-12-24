---
title: "ADR 0004: Adding a computer in one step"
type: decision
status: accepted
superseded_by:
tags: [agent, server, web, invite, install]
sources: ["raw/2026-12-17-curl-pinnedpubkey.md"]
created: 2026-12-17
updated: 2026-12-25
---

# ADR 0004: Adding a computer in one step

## Context
Until now the admin copies a command with the invite and runs it with an agent they fetched
themselves. The owner wants a download button per system: on Windows a double click installs and
connects, on Linux one line to copy **(owner, 2026-12-16)**.

## Options
1. **A script** (`.cmd`, `.ps1`, shell) that fetches the agent and runs it. On Windows a script cannot
   check the server's own certificate without work-arounds, and scripts from the internet are
   blocked or warned about more than programs.
2. **The invite in the file name.** Browsers rename files (`(1)`), and the name is too long.
3. **The invite appended to the program (tag).** The server hands out the agent with the invite
   behind its last byte; the program finds it there. Google's installers do the same. A signature of
   the program covers only what it signed: a later step moves the tag into the space signatures
   leave for it.

## Decision
Option 3 for Windows, one line for Linux and macOS.

- **Agent files on the server.** The server offers the programs it finds in the folder
  `HANGAR_BACKUP_AGENTS` (image: `/agents`), named `hangar-backup-agent-<os>-<arch>` and
  `hangar-backup-tray-<os>-<arch>`, `.exe` on Windows; `<os>` is `windows`, `linux` or `macos`,
  `<arch>` `x86_64` or `aarch64`. The image builds the Linux agent of its own architecture; the release
  adds the others. Only a platform whose agent is there is offered: the interface shows only what works.
- **The release** (`.github/workflows/release.yml`, tag `vX.Y.Z`) builds agent and icon for Windows on
  x86_64 and aarch64 runners and for macOS on one arm64 Mac for both architectures, and passes them
  to `server/Dockerfile` as the build context `release-agents`, which is an empty stage otherwise. So
  an image of one's own build offers only Linux, a published image every system. The release
  attaches the programs with `SHA256SUMS` and signed provenance.
- **Public:** `GET /downloads/{file}` gives a program. Programs hold no secret, like the source; the
  line for Linux needs them without a session. Only names of the list above are served, never a
  path. With a session, `GET /api/v1/downloads` lists the systems and the pin for `curl`.
- **Windows setup:** with a session, `POST /api/v1/installers/{target}` with the invite returns the agent
  with the tag: the invite, its length as 4 bytes little endian and `HANGAR-BACKUP-INVITE-1`. The
  server only checks that the invite is one. The invite stays out of every URL and log.
- **Double click:** the agent started without arguments looks for the tag. Without one it shows its
  usage as before. With one it asks Windows for administrator rights (UAC) and installs with the
  invite, as `hangar-backup-agent install <invite>` does, waits for a key and ends. Installing copies
  the program **without** the tag, so the invite does not stay on the disk in the program folder.
- **The icon** comes along: when it does not lie beside the agent, `install` fetches it from the
  server of the invite over the same checked connection as the backups. Without it the backups run
  anyway.
- **Linux and macOS:** one line, copied from the web interface:
  `curl` fetches `hangar-backup-agent-linux-$(uname -m)` (`arm64` becomes `aarch64`), and
  `sudo ./hangar-backup-agent install -` reads the invite from stdin, so it is not visible in the list
  of processes. With a certificate of its own, `curl` pins its public key (`--pinnedpubkey`), as the
  agent pins the certificate; behind a proxy with a valid certificate the normal check applies.
- **Warnings that stay:** Windows SmartScreen warns about an unsigned program from the internet until
  the release signs it (ADR 0002, step 10). The web interface says so and what to click.

- **Packages (0.2.0):** `.deb` and `.rpm`, an MSI and a pkg install the same program through its own
  `install`, so there is one way to make the service. A package is connected afterwards with an
  invite. An older package never replaces an agent that updated itself, and removing a package keeps
  the connection, purging takes it. Without a key the file name says `-unsigned`.

## Consequences
- The server image grows by the Linux agent (a few MB).
- An invite works once and for an hour; an installer downloaded twice holds the same invite.
- The tag must move into the certificate table when the release signs the agent.
- The tag lies outside what a signature covers: anybody can append the invite of their own server
  to a signed agent. So the installer shows the address of the server (and the fingerprint) and
  connects only after a yes; this stays a condition for signing.
- The installer never takes an icon that lies beside it (in the downloads folder anything can lie
  there); it always fetches the icon from the server.
- The line for Linux works in a new folder of `mktemp -d`, so nobody else can swap the program between
  download and `sudo`. The invite lands in the shell history; it works once and for an hour.
- `hangar-security` reviews the routes, the tag and the elevation.

## Evidence
- `curl --insecure --pinnedpubkey sha256//...` refuses a server whose public key differs (error 90);
  `--insecure` skips only the check against the CAs. Measured with curl 8.18.0 and OpenSSL 3.5.5
  (`raw/2026-12-17-curl-pinnedpubkey.md`). The curl of macOS is untested.

- An image built with `--build-context release-agents=<folder>` serves the Windows agent and icon of
  that folder and its own Linux agent; without the context it builds as before (measured 2026-12-18
  with Docker Desktop and debug builds). The release runners themselves are untested until the
  first tag.

- Windows 11 (build 26300) starts an unsigned agent with a tag behind its end: `--version` answered
  as without it (measured 2026-12-17 with a debug build).

> [!question] Unverified
> That SmartScreen treats a downloaded program with a tag like any other unsigned one.
