---
title: "ADR 0002: Order of work up to 0.1.0"
type: decision
status: accepted
superseded_by:
tags: [roadmap, release]
sources: []
created: 2026-12-13
updated: 2026-12-13
---

# ADR 0002: Order of work up to 0.1.0

## Context
The repository starts with the wire types, a server that only answers its health check, an agent
that only names its version and an empty web page. Each step below ends with something that runs.

## Options
Server, agent and web one after the other, or thin slices through all three.

## Decision
Thin slices, in this order:

1. **Store:** master key, encrypted chunk store, SQLite with migrations, sweep; tested with damaged,
   missing and swapped chunks. **Done 2026-12-13** (`server/src/store/`). No route uses it yet; the
   sweep is called from step 7 on.
2. **Sign-in and devices:** setup code, password, session, invites, device tokens, own certificate.
   **Done 2026-12-13** on the server; the web interface sets up, signs in and out. Invites, devices
   and the recovery key follow there with step 6, the agent's side with step 3.
3. **First backup:** agent connects, full backup of one folder, finish check on the server. The
   store's reviews left for this step:
   - A damaged chunk counts as there, so the agent never sends it again: a full run has to read
     chunks instead of only looking for them, and the finish check compares their length too.
   - A limit for uploads at the same time and for pages in memory (a page near its limit takes up to
     730 MiB, the container has 1 GiB), and a reserve of free disk space, because SQLite may not
     open on a full disk.
   - A device learns only about chunks of its own backups, and may name only those.
   - The poll checks the token only when it begins: ask again before commands go out. And limit the
     open polls per device, or one device takes every connection.
   - A run without progress for 10 minutes fails, also one whose start nobody waited for.
4. **First restore:** to a folder and to the original place; single file as a download in the
   browser. From here on every change is tested with a restore.
5. **Incremental and differential**, warnings for unreadable files, resume after a broken line.
6. **Web interface:** overview, devices, jobs with folder picker and schedule, history, browsing and
   restoring snapshots, storage, settings; 12 languages.
   The sign-in's reviews left for this step: an invite for `localhost` works on no other computer,
   so the interface has to warn; the focus goes to the heading after signing in.
7. **Schedule and retention** with the sweep. First the manifests of [[0001-foundation]]: without
   them the sweep deletes snapshots an older database does not know.
8. **Services:** Windows service, systemd, launchd; installation in one step on each platform.
9. **Windows shadow copies.**
10. **Release:** an attempt limit that cannot keep the admin out (behind Docker Desktop all clients
    share one address; a cookie for known browsers with a count of its own), security review, self-hosting guide, measurements, signed packages.

## Consequences
Server, agent and web can be worked on in parallel once the wire types are fixed for a slice. A
change of the wire types is agreed first, in `crates/hangar-backup-protocol` and `docs/http-api.md`.

## Evidence
[[0001-foundation]].
