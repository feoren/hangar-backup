# Log

Chronicle of all operations, append only.

## [2026-12-13] schema | Wiki created
Schema and pattern taken over from Hangar Drive. Pages: [[overview]], [[0001-foundation]],
[[0002-roadmap]], [[llm-wiki-pattern]].

## [2026-12-13] update | Store built
Step 1 of [[0002-roadmap]]. [[0001-foundation]]: keyed file names instead of plain SHA-256, pages
with keys of their own, key file, behavior with a lost key or database. [[overview]] updated.

## [2026-12-13] update | Sign-in and devices built
Step 2 of [[0002-roadmap]]. [[0001-foundation]]: aws-lc-rs instead of ring, tokens and codes, lost
password, certificate file. [[overview]] updated.

## [2026-12-13] update | First backup built
Step 3 of [[0002-roadmap]]. [[0001-foundation]]: seed for the cutting rules, chunks per device, what
a full run checks, encrypted reports, page limit. [[overview]] updated.

## [2026-12-13] update | First restore built
Step 4 of [[0002-roadmap]]. [[0001-foundation]]: section on restoring, the gap that stays on Windows.
[[overview]] updated.

## [2026-12-13] update | Reviews of the first restore
[[0001-foundation]]: links, owners, short names, existing folders and crashes as the security review
and the quality review left them. [[0002-roadmap]]: what is left for steps 5, 6 and 10.

## [2026-12-14] update | Incremental and differential backups built
Step 5 of [[0002-roadmap]]. [[0001-foundation]]: section on comparing with earlier backups, the second
time of a file, what a run that broke off leaves behind. [[overview]] updated.

## [2026-12-14] ingest | Times of files mapped into memory
Own measurement after the security review: [[source-mapped-file-times]]. [[0001-foundation]],
[[0002-roadmap]] and [[overview]] updated.

## [2026-12-14] update | Web interface built
Step 6 of [[0002-roadmap]]: devices, jobs, history, browsing, restoring, storage and settings. The
fields for schedule and retention move to step 7. [[0001-foundation]] and [[overview]] updated.

## [2026-12-14] update | Reviews of the web interface
[[0001-foundation]]: an order to list a folder lives only in memory and ends with its request.

## [2026-12-15] update | Schedule, retention and manifests built
Step 7 of [[0002-roadmap]]. [[0001-foundation]]: sections on manifests and the database, schedule and
retention; what poor snapshots are. [[overview]] updated.

## [2026-12-15] update | Icon beside the clock built
[[0001-foundation]]: section on the icon and what its colors mean. [[overview]] updated.

## [2026-12-15] update | Images of whole disks become a goal
The owner wants them: step 11 of [[0002-roadmap]], no longer a non-goal in [[0001-foundation]].

## [2026-12-15] update | Folders of a restore on Windows cannot be exchanged
First part of step 8 of [[0002-roadmap]]. [[0001-foundation]]: a guard file keeps an empty folder from
being turned into a junction while the agent restores into it.

## [2026-12-15] update | Server image for a stack
`docker-compose.yml` uses the published image `ghcr.io/feoren/hangar-backup-server`, so it works on its
own as a Compose project or Portainer stack; `docker-compose.build.yml` builds from source. The image
carries the license texts (`tools/licenses.py`). Development versions are named `0.1.0-dev.N`, there is
no `latest`.

## [2026-12-15] update | Agent as a service built
Step 8 of [[0002-roadmap]]. [[0001-foundation]]: section on the service, where its things lie and how it
reads. Installed, updated, crashed, used and removed on Windows 11; on Linux and macOS not installed.

## [2026-12-16] update | Service after its reviews
[[0001-foundation]] and [[0002-roadmap]]: which links are followed, how an update goes back, the folder of
the agent's program, the status as one word, libraries, what the systemd unit must not do, open points.

## [2026-12-16] update | Backups are sealed with AES-256-GCM
The owner wants AES. [[0001-foundation]], Formats: version 2 of every sealed file, version 1 still opens
and full backups renew its chunks.

## [2026-12-17] update | One method per job, versions with a build number
The owner wants either incremental or differential backups between the full ones, never both in a job:
the method is chosen with the job and stays. New [[0003-version-scheme]]. [[0001-foundation]], Formats:
after the security review of AES, when old chunks are sealed anew and that there is no way back.

## [2026-12-17] update | Status window of the icon
The owner wants the history with a chart behind a click on the icon. [[0001-foundation]], Icon beside
the clock: the journal beside the status, what it holds, and the web view and its limits.

## [2026-12-17] update | Adding a computer in one step
The owner wants a download per system. New [[0004-setup-download]]: the server hands out the agents,
the Windows installer carries the invite as a tag, Linux and macOS get one line with `curl`. Source
`raw/2026-12-17-curl-pinnedpubkey.md`; [[0002-roadmap]], step 8.

## [2026-12-18] update | Release with every agent
[[0004-setup-download]]: a tag builds the agents for Windows and macOS and puts them into the server
image through the build context `release-agents`; an own build offers Linux only. Untested on the
runners until the first tag.

## [2026-12-18] update | Windows shadow copies
[[0001-foundation]] and [[0002-roadmap]] step 9: a locked file is read from a shadow copy
(`agent/src/shadow/`, context `FILE_SHARE_BACKUP`), made once per run at the first locked file; the
memory files of Windows are passed over. The real shadow copy is untested until the Windows CI run
with `HANGAR_REQUIRE_VSS=1`.

## [2026-12-18] update | Shadow copies verified on the CI runner
[[0002-roadmap]] step 9 is done: on `windows-latest` (administrator) every test with a real shadow
copy passed, including backup and restore of a locked file. A test that expected a locked file to
stay unreadable now accepts it from a shadow copy where one can be made.

## [2026-12-18] update | Keep both, search, restore progress, cancelled
[[0001-foundation]] Restoring: the third choice "keep both" with its copy names and the older
agents, the search through a snapshot with its measurements (`docs/http-api.md`), restore progress
and the result `cancelled`. Glossary: keep both, copy, search.

## [2026-12-22] update | ADR 0005 disk image proposed
Research for step 11 filed as [[0005-disk-image]] (proposed): Windows NTFS system disk, fixed 1 MiB
blocks read again on every run, Debian live boot stick, files through the `ntfs` crate. Changed:
`decisions/0005-disk-image.md`, `decisions/0002-roadmap.md`, `index.md`.

## [2026-12-22] update | Step 10 hardening and security review
Recorded what step 10 built and the new retention rules (server counts files, `keep_last` keeps 14
days). Changed: `decisions/0001-foundation.md`, `decisions/0002-roadmap.md`.

## [2026-12-22] ingest | Measurements for 0.1.0
Own measurements of the agent against the real server (100,000 small files, 2 GiB in large files,
incremental runs, list size, restore, memory, dedup) filed as [[source-measurements-0.1.0]]. Test:
`agent/tests/measure.rs` (ignored). Changed: `raw/2026-12-22-measurements-0.1.0.md`,
`sources/source-measurements-0.1.0.md`, `index.md`.

## [2026-12-22] update | ADR 0005 slice 1 built
Recorded the first slice of the image: image as job content, block list pages, storage next to file
lists, upload checks, restore rules. Changed: `decisions/0005-disk-image.md`,
`decisions/0002-roadmap.md`.

## [2026-12-22] update | ADR 0005 slice 2a
Recorded the disk plan (partition table from the bytes, volumes from a second source, free clusters
unread) and the plan of 2b with what could not run on a machine without administrator rights.
Changed: `decisions/0005-disk-image.md`, `decisions/0002-roadmap.md`.

## [2026-12-22] update | Step 8 rest on Windows
Recorded the built rest of step 8: warning for restore targets others may change (access list),
refusal to start with an access file others may change or own (decision and reason), the oplock
gap (a holder that never answers stalled a run for good, now cut off after 10 s) and the hard link
review with its one fix. Changed: `decisions/0002-roadmap.md`.

## [2026-12-22] update | Step 8 rest on Windows, rework after review
Recorded the rework: access file made as the administrators', checked and read through one handle
with its folder, repaired when others may read it; a budget per path of a job for cut-off oplock waits and the
cut-off for `open_file`; handed-on rules count for target folders; the marker is believed only in
folders others cannot write in. Changed: `decisions/0002-roadmap.md`.

## [2026-12-22] update | Step 8 rest: take-over of an old access file, budget for restores
An installation hands an access file of the single installing user to the administrators; a restore
shares one budget for cut-off oplock waits across its folders. Changed: `decisions/0002-roadmap.md`.

## [2026-12-22] update | Step 10: N3, session cookie and other ports
Over HTTPS the cookies carry the `__Host-` and `__Secure-` prefixes, every earlier session ends, and
the guide asks for a host name of its own; a secret held in memory stays open. Changed:
`decisions/0002-roadmap.md`.

## [2026-12-22] update | Images in the web interface
Jobs for the image of a file, their history and writing back; `can_image` in `Device`. Drives stay
out until tested on real ones. Changed: `decisions/0002-roadmap.md`, `decisions/0005-disk-image.md`.

## [2026-12-22] update | The icon's window starts backups
New design in the colors of the logo, and a channel from the icon to the agent that takes the number
of a job. Such runs carry the trigger `local` and push nothing out of `keep_last`. Changed:
`decisions/0001-foundation.md`.

## [2026-12-23] update | Release 0.1.0
Published with programs for Windows and macOS and the image for two architectures. The first try failed:
a line only macOS compiles did not name its module in full, and CI builds macOS only weekly. Such code can
be checked elsewhere with `cargo clippy --target aarch64-apple-darwin` and zig as the C compiler.
Changed: `decisions/0002-roadmap.md`.

## [2026-12-23] decision | ADR 0006
What 0.2.0 brings: notices, check, second copy, alarm, kept backups, second factor, hooks, limits, earlier
versions, rework of the web interface. The wire types came first, so server, agent and web go on in parallel.
Created: `decisions/0006-watching-over-backups.md`.

## [2026-12-23] decision | ADR 0007
Seventeen more features in four slices, after those of ADR 0006. An update of the agents needs a release key
that lies on no server. Created: `decisions/0007-restoring-with-ease.md`.

## [2026-12-23] decision | Pausing
Pausing backups per computer added to slice C on the wish of the owner. Changed: `decisions/0007-restoring-with-ease.md`.

## [2026-12-23] update | First wave of 0.2.0 merged
Server, agent, icon and web interface of ADR 0006 are in `main`, each reviewed. Green on the merged state: web, tray window, fmt, clippy and all tests on Windows; server, agent and protocol on Linux (WSL); Docker build. A run of all parts together follows.

## [2026-12-24] update | Getting files back built
Slice A of ADR 0007 (trial restore, comparing, preview, ZIP, search over all backups, moving) is in `main`, reviewed for quality and security. Green on the merged state: web, tray window, fmt, clippy and all 749 tests on Windows; server, agent and protocol on Linux (WSL); Docker build. Not checked: macOS at run time, a real NAS, PDF preview in Firefox. Changed: `decisions/0007-restoring-with-ease.md`.

## [2026-12-24] update | Setting up built
Slice B of ADR 0007 (suggested folders, what is unprotected, large folders, backup on connect, programs for databases and Docker, a reason with a sentence for every failure) is in `main`, reviewed for quality and security. Two findings of general use: SQLite writes the journal back only with the last connection, so two that close at once can leave everything in `-wal` (`rebuild-database` of 0.1.0 lost it that way), and a run in which a whole path of the job is missing must not push out the last one with it. Not checked: pulling out a real USB drive, the database programs under Windows, macOS at run time. Changed: `decisions/0007-restoring-with-ease.md`.

## [2026-12-24] update | Waking and self-update in the agent
Waking from sleep and the signed update of the agent are built, with the signing tool and the release workflow. Not checked: any wake on real hardware, an update of an installed service. Added: `decisions/0008-waking-and-self-update.md`.

## [2026-12-24] update | Running it built
Slice C of ADR 0007 (limit per computer, waking, pausing, weekly report, signed update of the agents) is in `main`, reviewed for quality and security. Found by the reviews: a restore waited behind a held backup, three ways around the 15 minutes between two runs of the administrator's programs, and polls that waited for each other's database connections. Not checked: waking on real hardware, an update of an installed service with its way back, `release.yml`, which never ran. Changed: `decisions/0007-restoring-with-ease.md`, `decisions/0008-waking-and-self-update.md`.

## [2026-12-24] update | Lock period and several users built
Slice D of ADR 0007 is built, with two security reviews and a second look at the fixes. Found by the reviews: a folder target on another device of the same member could become code with the rights of the system there, notices could be muted before the period is lowered, on Unix a folder of somebody else got the owner of the backup, and a member could keep others from signing in. The exclude patterns are now read by one matcher in the protocol package; the web interface has a copy checked against the examples of the Rust tests. Changed: `decisions/0007-restoring-with-ease.md`, `decisions/0002-roadmap.md`.

## [2026-12-25] update | Slice E and the security audit
Whole disks with the rescue stick, installation packages and hardening tests are built. The whole tool went through a security audit with fixes and reviews of the fixes. Not checked: the stick on real computers, a Windows system disk on its way back, packages for Windows and macOS outside CI. Added: `syntheses/security-audit-0.2.0.md`. Changed: `decisions/0002`, `0004`, `0005`.

## [2026-12-25] update | Step 10: N3, second secret of the session
The session cookie alone opens nothing any more: every request also needs the secret of the tab, and what a browser loads by itself a ticket. Not checked: how mobile browsers and their download managers take an address that works once. Changed: `decisions/0002-roadmap.md`.

## [2026-12-25] update | Types of the web interface made from Rust
`web/src/wire.ts` is made from the protocol crate by its test `web_types`, which reads the sources with `syn` and stops at every serde attribute it does not know. The checks of the answers are typed by it, so a field that is new, gone or may be missing does not compile. Still by hand: which route answers with which type, and what is not in the protocol crate (the codes of errors, which a test of the web interface compares). Changed: `CONTRIBUTING.md`, `docs/http-api.md`.

## [2026-12-25] update | A standstill is told
The icon tells of a lost server and of a stopped agent, the service ends with an error when nobody asked for its end, and the server sends heartbeats to a monitoring service. Not checked: an installed service, notices on a real desktop, sleep and networks of a real notebook. Changed: `decisions/0006-watching-over-backups.md`.

## [2026-12-25] ingest | Measurements for many small files
Full backup and restore of many small files are two to three times as fast, the restore without
dropping any sync. Added: `raw/2026-12-25-measurements-small-files.md`,
`sources/source-measurements-small-files.md`. Changed: `sources/source-measurements-0.1.0.md`
(reference only), `index.md`.

## [2026-12-25] update | The build number in everything published
The owner wants X.Y.Z-Build for all Hangar products: release title, package names, `.deb` and `.rpm`
release, rescue stick. Changed: `decisions/0003-version-scheme.md`.

## [2026-12-25] update | The build number in the version files
The commit of a release holds `X.Y.Z+Build` in Cargo.toml, Cargo.lock and web/package.json, and the
release build checks it. Changed: `decisions/0003-version-scheme.md`.

## [2026-12-25] update | The image has a `latest` again
The owner wants `latest` to follow each release without a suffix; the compose file keeps an exact version.

## [2026-12-25] update | 0.3.0: finding, overview and setting up
Thirteen ideas for the web interface and the server, among them links to single files. Changed: `decisions/0002-roadmap.md`, `glossary.md`.

## [2026-12-25] update | 0.4.0: drill, silent gaps and news of the server's version
Why the server never updates itself, and what the warnings of silent gaps leave out. New: `decisions/0009-upkeep.md`. Changed: `glossary.md`.

## [2026-12-26] update | 0.4.0-295 published
Release verified, also the update of an empty 0.2.0 server. Changed: `decisions/0002-roadmap.md`.

## [2026-12-26] update | Pages of the web interface sorted anew
Rules for every page. New: `decisions/0010-calm-pages.md`.

## [2026-12-26] update | Small leftovers go into 0.5.0
Notice on a new link, misleading signs marked in names. Changed: `decisions/0002-roadmap.md`.
