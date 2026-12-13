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
   missing and swapped chunks.
2. **Sign-in and devices:** setup code, password, session, invites, device tokens, own certificate.
3. **First backup:** agent connects, full backup of one folder, finish check on the server.
4. **First restore:** to a folder and to the original place; single file as a download in the
   browser. From here on every change is tested with a restore.
5. **Incremental and differential**, warnings for unreadable files, resume after a broken line.
6. **Web interface:** overview, devices, jobs with folder picker and schedule, history, browsing and
   restoring snapshots, storage, settings; 12 languages.
7. **Schedule and retention** with the sweep.
8. **Services:** Windows service, systemd, launchd; installation in one step on each platform.
9. **Windows shadow copies.**
10. **Release:** security review, self-hosting guide, measurements, signed packages.

## Consequences
Server, agent and web can be worked on in parallel once the wire types are fixed for a slice. A
change of the wire types is agreed first, in `crates/hangar-backup-protocol` and `docs/http-api.md`.

## Evidence
[[0001-foundation]].
