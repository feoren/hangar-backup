---
title: "ADR 0009: Drill, silent gaps and news of the server's version"
type: decision
status: accepted
superseded_by:
tags: [server, notices, update, docker, security]
sources: []
created: 2026-12-25
updated: 2026-12-25
---

# ADR 0009: Drill, silent gaps and news of the server's version

Part of 0.4.0, see [[0002-roadmap]]. Builds upon [[0006-watching-over-backups]].

## The server tells of a newer version and never updates itself

- An update from inside the container needs the Docker socket. Whoever may talk to it can start a
  container with the whole disk of the host mounted, so it is access as root to the whole machine. A
  hole in the web interface would then cost the host and not only the backups. A second container that
  updates the first has the same power. So the web interface shows the commands, and the admin runs them.
- The agent is different: it replaces only its own program and checks a signature
  ([[0008-waking-and-self-update]]).
- Off until the admin turns it on: until then the server calls nobody by itself. The request goes to
  GitHub at most once a day, noted before it goes out, so neither failures nor restarts make it more. A
  question broken off before its answer is asked again after 15 minutes at the earliest: otherwise one
  restart at the wrong moment would cost a day, and until then nothing is said about the version. It
  names neither this server nor its version. GitHub still sees the address it comes from.
- The answer is foreign: at most 1 MiB, no redirect, and only a tag of the form `v1.2.3` or
  `v1.2.3-456` counts, written anew from its numbers. The build number comes from the title when that is
  exactly `Hangar Backup 1.2.3-456` or `1.2.3-456` of the same version. No text of it is shown or logged.

## Silent gaps

- Found during the comparison that already looks for mass changes, so no list is read a second time, except
  the new one up to the first file of the folder when at least 10 files are gone from it.
- The thresholds lean to silence: a warning that is wrong twice is not read a third time. Missing paths
  are left to the warning they already have; pauses, other settings and quiet jobs raise none.
- They hold no retention back, unlike the alarm: an empty folder is often meant.
- `runs.brought` begins with 0.4.0. Reading all older lists again after the update was rejected: hours of
  work on a large store for a warning that needs three weeks anyway.

## The drill

- The server believes only itself for the second copy and the restore, and compares the recovery key. For
  the boot stick and the sheet it has to take the word of the admin.
- The first reminder comes 180 days after the setup or the update, not on the day of the update.
