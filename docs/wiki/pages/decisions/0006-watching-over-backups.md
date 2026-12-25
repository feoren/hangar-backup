---
title: "ADR 0006: Watching over the backups, second copy and calm agents"
type: decision
status: accepted
superseded_by:
tags: [notices, check, copy, alarm, retention, sign-in, agent, web]
sources: []
created: 2026-12-23
updated: 2026-12-25
---

# ADR 0006: Watching over the backups, second copy and calm agents

## Context
The owner asked on 2026-12-23 for everything that was still missing for a user (0.2.0): notices, a
check of the store, a second copy, an alarm for mass changes, kept backups, a second factor;
on the device a reminder, limits, earlier versions of a file and programs around a backup. The web
interface gets a rework: professional, simple pages, deleting backups where they are listed,
better statistics, and a menu that folds smoothly with its button on the edge of the container.

## Options
1. **Programs around a backup:** the web interface sends a command line, or it names a program that
   lies on the device.
2. **Earlier versions from the file manager:** the icon asks the agent for them, or it opens the web
   interface at that file.
3. **Second copy:** decrypted files, a copy of the encrypted store, or a second server.
4. **Mass change:** by what the device reports, or by comparing the file lists on the server.

## Decision
- **Hooks are named, never sent.** They lie in `hooks` in the agent's own protected folder, where only
  administrators write, checked with everything beside them before each start, and no restore writes into the agent's own
  folders. So the web interface offers no way to run a command of one's choice. This is no wall against a
  server that was taken over: a restore writes elsewhere with the rights of the agent, which can be enough
  to run a program. Closing that would need a consent at the device for each restore; not decided. Plain names, `.exe` and `.ps1` on Windows, executables
  elsewhere, an argv array, no shell, an hour at most, environment `HANGAR_BACKUP_JOB` and for the
  second one `HANGAR_BACKUP_RESULT`. A failed `before` fails the run; a failed `after` is a warning.
- **Earlier versions open the web interface.** The entry in the Explorer opens
  `/devices/<id>/versions?path=<file>` in the browser, behind the admin's sign-in. The agent runs as
  the system: were it to hand out old files on request, any user could get files that they may not read.
  macOS and Linux have no entry in the file manager; the page itself works for every device.
- **The copy is the encrypted store itself.** Same names, same bytes, same layout: chunks, then
  pages, then manifests, so a manifest in the copy means a complete backup. With the recovery key and
  `rebuild-database` it is a server again. Whoever holds the copy reads nothing. The database is not
  copied. A target is a folder the server's environment names (`HANGAR_BACKUP_COPY`), never one typed
  into the web interface, or S3. A marker with the id of the key and of the server says whose copy it is; a folder without
  it (a USB disk that is not plugged in) is not filled until the admin says so. What was
  deleted stays there for 30 days by default. The recovery key is never copied along.
- **The check reads everything the lists name**, slowly, and gives way to backups and restores. Damage
  is named by backup, healed from the copy when that has a sound one, and shown until it is gone.
- **The server compares the lists** after a run with the backup before it and with one at least a week old, because a device that was taken over
  can say anything. An alarm is raised when at least 100 files and at least 40 % of the baseline
  changed or went. It holds back the retention of that job until the admin has looked. Images raise none. Who changes
  very little over many weeks, or adds many new files a week before, stays below it: the alarm is a help, no proof. For
  the comparison retention keeps up to two more backups per job.
- **Kept backups** are noted in the database and the manifest, so they stay kept after a rebuild. They
  take no room from others in `keep_last`. Deleting one needs taking the mark off first.
- **Notices** go by mail (never without TLS), ntfy or webhook. They name computers and jobs, never a
  path. The same trouble is told once, and once more when it is over; a job
  that goes back and forth is told at most every six hours. No redirect is followed.
  Credentials are sealed with the master key and never sent back to the browser.
- **Links in the copy are not followed.** Whoever may write to its place must not reach the store or the
  key through it. Of two
  servers with the same key only the one that prepared it last writes there, the other stops. A number
  in the marker that changes with every round tells a clone of a server apart as well.
- **Second factor:** TOTP (RFC 6238, SHA-1, 6 digits, 30 s, one step of tolerance, no code twice)
  with ten recovery codes, each good once. The recovery key and a new password ask for
  the code as well. `reset-password` takes it away.
- **Limits** only put off what the schedule starts; the backup is made as soon as the reason is gone.
  What somebody orders by hand begins at once; at the device a job with
  hooks starts at the earliest 15 minutes after its last run. A running backup is not stopped.
- **Reminder on the desktop:** the icon tells when no good backup of a job was made for 5 days (with a
  longer schedule: its longest gap and a day more; without a schedule never for its age) or the last one failed, once per trouble and at most once a day.
- **A standstill is told within hours (2026-12-25).** Server and agent of the owner's own computer had stood
  still for days and nobody was told. The icon now tells when the server did not answer for 4 hours in
  which the computer was awake, counted only in the network in which it last answered, so a notebook on
  the road stays calm; and when the installed agent did not run for 15 minutes. Together at most once a
  day.
- **An end nobody asked for is a failure (2026-12-25).** A device removed on the server ended its service
  as a success, so no system started it again; so would a part of the agent that died have left it alive
  and backing up nothing. Both now end the service with an error, the first after an hour's wait.
- **The server gives signs of life (2026-12-25)** to a monitoring service, only while the store could take a
  backup. Only the environment names the address: with a session nobody sends the server anywhere.

## Consequences
The image needs root certificates for mail, ntfy, webhooks and S3. Older agents keep working: jobs with
hooks are not given to them, limits they pass over. The routes are in `docs/http-api.md`.

## Evidence
[[0001-foundation]], [[0002-roadmap]].

**Built 2026-12-23**, all of it; what only a real computer can show (battery, metered connection, Explorer entry, macOS) is still open.
