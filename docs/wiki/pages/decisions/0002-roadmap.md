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
3. **First backup:** agent connects, full backup of one folder, finish check on the server.
   **Done 2026-12-13.** Jobs are made through the HTTP API until step 6. Measured is nothing yet:
   a full run makes the server read everything it names, and every chunk is flushed on its own.
4. **First restore:** to a folder and to the original place; single file as a download in the
   browser. From here on every change is tested with a restore. The reviews of step 3 ask for:
   - A file list is untrusted: check order, duplicates and that entries lie below the job's paths
     when a page arrives. Create links last and open targets without following links, or a link
     `/a` and a file `/a/x` write somewhere else.
   - Check paths again for the target platform: `validate_path` allows `\` and `:` in `/…` and
     `//server/…`, which climb or name streams on Windows. Also reserved names, a dot or space at the
     end, and names that differ only in case.
   - Rules for setuid bits, link targets, and junctions against symlinks.
   - Commands and their results name files: encrypt them like reports, or keep them in memory.
5. **Incremental and differential**, warnings for unreadable files, resume after a broken line. A
   baseline must not take over a file that had only vanished.
6. **Web interface:** overview, devices, jobs with folder picker and schedule, history, browsing and
   restoring snapshots, storage, settings; 12 languages.
   The sign-in's reviews left for this step: an invite for `localhost` works on no other computer,
   so the interface has to warn; the focus goes to the heading after signing in.
7. **Schedule and retention** with the sweep. First the manifests of [[0001-foundation]]: without
   them the sweep deletes snapshots an older database does not know. An empty or incomplete snapshot
   must not push good ones out, and a run that ignores its cancel must not block the sweep for good.
8. **Services:** Windows service, systemd, launchd; installation in one step on each platform. With
   system rights: walk folders by handle (`openat`), protect the access file with an access list on
   Windows and check its owner, start helper programs by their full path.
9. **Windows shadow copies.**
10. **Release:** one slow client must not hold the only place for large pages; an attempt limit
    that cannot keep the admin out (behind Docker Desktop all clients share one address; a cookie
    for known browsers with a count of its own); a backup of a USB stick (vfat) and of sshfs under
    Linux, whose files may have no lasting numbers, so a run could take them for lost; a file
    replaced between looking and opening should be looked at once more; security review,
    self-hosting guide, measurements, signed packages.

## Consequences
Server, agent and web can be worked on in parallel once the wire types are fixed for a slice. A
change of the wire types is agreed first, in `crates/hangar-backup-protocol` and `docs/http-api.md`.

## Evidence
[[0001-foundation]].
