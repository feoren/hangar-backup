---
title: "ADR 0007: Proof by restoring, easy setup and several users"
type: decision
status: accepted
superseded_by:
tags: [restore, web, agent, retention, users, update]
sources: []
created: 2026-12-23
updated: 2026-12-24
---

# ADR 0007: Proof by restoring, easy setup and several users

## Context
Second part of the owner's request of 2026-12-23: seventeen more features. They build upon
[[0006-watching-over-backups]] and begin once that is reviewed, because they change the same files.

## Decision
Four slices, each tested and reviewed on its own.

**A. Getting files back**
- **Trial restore:** once a week, per job, the device restores a few random files (at most 5 and
  200 MiB) into its own protected folder, compares them with the list, deletes them and reports. The
  result stands beside the job; a failure is a notice. The holder of a stolen device key gets these
  few files without an order of the admin; accepted and named in `SECURITY.md`.
- **Compare two backups** of a job on the server, page by page, with the code of the alarm.
- **Preview** of pictures, PDF and text. Files are untrusted: a fixed list of types told by their first
  bytes, `nosniff`, a policy that runs nothing, a size limit. HTML and SVG are shown as text.
- **Folder as ZIP**, streamed without a temporary file, ZIP64, names checked, damage breaks it off.
- **Search over all backups** of a device, each list page read once, in bounded steps.
- **Move to a new computer:** copies the jobs of the old device to the new one and orders the
  restores, with a mapping for a user folder of another name. The old device stays as it is.

**B. Setting up**
- **Templates** for jobs from the folders the agent finds (documents, pictures, desktop, browser
  profiles, saved games); nothing is chosen that is not there.
- **Large folders** from the file list of the last backup, with one click to exclude them.
- **Unprotected folders:** the agent names drives and usual user folders, the server says which no
  job covers. Each hint can be hidden for good.
- **Backup when a drive is connected**, known by the id of its volume and not by its letter; at most
  once in a set number of hours. While it is away its paths are left out with a warning, and such a run never
  pushes out the last backups with every path: retention measures those apart.
- **Databases and Docker volumes** through hooks: templates for PostgreSQL, MariaDB, SQLite and for
  stopping a container, which somebody with administrator rights installs at the device with one command.

**C. Running it**
- **Limit per computer:** a notice at 80 %, no new backups above it. Nothing is ever deleted for it.
- **Waking the computer** for the schedule, and sleep again only when the agent woke it and nobody used it.
- **Pausing** (owner's wish of 2026-12-23), in the web interface and at the icon, for one computer: for
  an hour, until tomorrow or until somebody goes on. A running backup stops reading and sending, stays
  alive on the server and goes on where it was; the schedule starts nothing and makes up for one missed
  time afterwards. A restore is never held up. Both places show the pause and until when; a pause
  without an end is a notice once backups are overdue, so that nobody forgets it. A pause survives a
  restart of the agent.
- **Weekly report** through the channels of the notices.
- **Update of the agents from the web interface.** Only programs signed with a release key that never
  lies on a server: a server that was taken over must not run its own code on every device (the reason
  for named hooks in ADR 0006). The agent takes no older version. The key itself is made only after
  the owner's yes; without it the feature is not offered.

**C built 2026-12-24**, see also [[0008-waking-and-self-update]]. Decided on the way:
- Only one thing runs at a time on a device, so a held backup ends for a restore and is made after
  the pause. What waits for that lies in `later.json`, so a restart forgets nothing.
- Whoever sits at the computer must not run the administrator's programs as often as they like. The
  15 minutes between two such runs hold for a wish, a pause made there, a restart, a drive put back
  and a run whose end the server never heard. Exception: going on after a pause of the admin.
- The end of a pause is kept by a clock nobody can set, as long as the agent runs.
- A run a pause ended is `failed` in the database and `postponed` in every list; statistics, notices
  and the weekly report do not count it.
- A poll reads with one connection and writes only after giving it back. Holding one and waiting for
  another stopped the server for 30 seconds once 15 devices had an order to update.

**D. Who may do what**
- **Lock period:** for so many days nobody deletes a backup, not by hand, not with its job or device,
  not by a rule. Raising it works at once; lowering it only after the present period has passed. It
  does not guard against somebody with access to the disk.
- **Several users:** the admin and members. A member sees, restores and downloads only from the devices
  given to them, and only onto those. Settings, deleting, invites, keys and hooks stay with the
  admin. Every route is closed to members unless it is opened by name.

**D built 2026-12-24.** Decided on the way:
- A member restores only onto the device the backup is from. Below a folder the path of the source is
  kept, so whoever may do everything on one device could place `/cron.d/x` below `/etc` of another.
  Folders of the system and its programs are closed too (`is_of_the_system`): on Windows a file takes over
  the rights of its folder, and the version folder of a PowerShell module is easy to imitate.
- What a member orders says `no_links`: the agent follows no link on the way, and on Unix gives owner and
  mode only to folders that already belong to the same user. It costs an agent of 0.2.0 or newer.
- The lock period has a clock of its own that is never set forward and counts at most a day for a time the
  server was off. Raising it asks for the password again: 365 days set by a thief of the session could
  fill the disk for a year.
- A channel that is taken out or changed gets a last notice, else notices could be muted before the
  period is lowered.
- What a member repeats is bounded: 30 orders an hour, one entry in the list of deeds for each hour, wrong
  passwords counted for each person, one password check waiting for each name.
- The period and the devices without access are also kept in the file `safeguards`, so that a restored
  older database does not undo them.
- "Back up now" stays closed to members: it starts programs and pushes older backups out.

## Consequences
D changes every route, so it comes last and gets its own security review.

## Evidence
[[0001-foundation]], [[0006-watching-over-backups]].
