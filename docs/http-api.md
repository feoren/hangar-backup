# HTTP API

Version 1. Built so far: everything marked with ✓. Types:
[`crates/hangar-backup-protocol`](../crates/hangar-backup-protocol/src), and those of the web interface
as TypeScript, made from them, in [`web/src/wire.ts`](../web/src/wire.ts). Bodies are JSON unless noted;
an error carries `ErrorBody` with a stable `code`, which is in the header `x-error-code` too. Requests without a body of their own may send
none. No answer may be cached.

The server speaks TLS 1.3 with a certificate it makes itself. `HANGAR_BACKUP_TLS=off` turns that
off behind a reverse proxy; the last address in `X-Forwarded-For` then counts as the client, but only
when the connection comes from an address in `HANGAR_BACKUP_TRUSTED_PROXIES` (default: loopback,
10.0.0.0/8, 172.16.0.0/12, 192.168.0.0/16 and fc00::/7; `none` trusts nobody). Every answer carries
`Strict-Transport-Security: max-age=31536000` when the server has TLS of its own or its public
address begins with `https://`.

Setting up, signing in, every other question for the password, and enrolling share a limit: after
10 wrong attempts from one address (IPv6: one /64), or 200 from everywhere, within 10 minutes the
answer is 429 with `Retry-After`. Only the right password or setup code clears an address. After
every right password the browser also gets the cookie `hangar_backup_browser`, named
`__Secure-hangar_backup_browser` over HTTPS (`Path=/api/v1`, `HttpOnly`, `SameSite=Strict`,
`Secure` over HTTPS, 400 days): a random id signed by the server
together with the password. With it, its attempts count on their own, 10 in 10 minutes, and 200 for all such
browsers of one person together; they count neither for the address nor for everywhere, and neither blocks
them, so whoever guesses from the same address (behind Docker Desktop every client has one) cannot keep the
admin out, nor can a member with many browsers. Of several such
cookies the first 4 are looked at, and the first valid one counts; over HTTPS then also the first 4
without the prefix, which a browser still has from an earlier version. A new password makes every earlier one worthless;
the browser that set it gets a new one.

One address may hold 256 connections. A client has to take its answers at 16 KiB/s: it may keep the
server waiting for 30 seconds in all, and every byte it takes earns back its share of that, so one
that takes nothing, or takes a byte now and then, is cut off.

## Agent, `/agent/v1`

`Authorization: Bearer <device token>` and `hangar-backup-protocol: 1` on every request; `enroll`
needs no token. Another version gets 426, an unknown token 401. A device reaches only its own jobs, runs and snapshots.

| Route | Body, answer |
| --- | --- |
| ✓ `POST /enroll` | `EnrollRequest`, `EnrollResponse`; 403 when the invite is wrong, used or older than an hour |
| ✓ `GET /poll?revision=&agent_version=&working=&features=&target=` | `PollResponse`, held open for up to 25 s; a new poll ends the device's earlier one. `working` lists the commands the agent is busy with, separated by commas: they are not handed out again and stay open. `features` names what this agent can do that older ones cannot, separated by commas (`AGENT_FEATURES`; the server knows `keep_both`, `image`, `hooks`, `limits`, `trial_proof`, `moved`, `folders`, `drives`, `pause`, `wake`, `update`, `disks` and `measure`); the server keeps the ones it knows and offers nothing the agent did not name: an order for "keep both" to an agent that does not name `keep_both` (one that went back to an older version), and an order to write an image back to one that does not name `image`, is not handed out but ended as failed; jobs with an image are left out of the `config` of an agent without `image`, those with hooks of one without `hooks`, those of a whole disk of one without `disks`; a job with `on_connect` goes to one without `drives` as if it had none, so its schedule goes on; and a change of its features gives it the jobs it was not given and the `limits` of the device |
| ✓ `POST /commands/{id}/result` | `CommandResult`; the first one counts, 422 `answer` when it is not one to this command. `done` to a backup says that it begins now: 409 `over` when the order was withdrawn, and the backup must not begin |
| ✓ `POST /commands/{id}/progress` | `RestoreCount`: what the open restore has written, left alone and failed until now, every few seconds. 204; 409 `over` once the command is answered or withdrawn, which ends the restore at once. Not kept on disk, and an agent whose server has no such route goes on without |
| ✓ `GET /commands/{id}/entries?page=` | `EntryPageResponse`: what an open restore needs of the file list, from this page on; 410 when the page is damaged. For a trial only the files whose tickets are in the header `hangar-backup-read-tickets`, all on page 0, 409 `over` without one; the chunks of a trial and its `progress` take the header as well |
| ✓ `GET /commands/{id}/proof`, `POST /commands/{id}/proof` | `ProofRequest`: the files of an open trial in the order to try them in, with their size, and a random number, the same for one order however often it is asked; `FileProof`, `ProofAnswer`, see **Trials** below. 403 `not_included` for a file the order does not name, 409 `over` when the order is, or when the server has started since `GET` |
| ✓ `GET /commands/{id}/chunks/{chunk}?page=` | plain chunk bytes, only of a file the restore needs on this page; 410 when they are damaged or gone |
| ✓ `POST /runs` | `StartRun`, `StartedRun` with what the run builds upon: the last snapshot of the job, for a differential one the last full one; without any it is a full run. A run of a job with an image is always a full one with nothing to build upon or go on with: it reads the whole source again. A kind the job's method does not allow becomes the one it does. A run of the job that is still running has died with an earlier agent and fails. 409 `cancelled` when `after` names a run the admin wanted to end, 409 `paused` while the backups of the device are paused, which leaves no run, 409 `restoring_files` while the files the job was moved with come back, 429 `too_many_runs` with `Retry-After` after 120 runs of the device within an hour and 10 more for each of its jobs |
| ✓ `POST /commands/{id}/listing` | `CoverPage`: what the command `cover` found, page by page, in the order of the file lists and each page only once the one before is taken: files with size and time of change, links with their target, and places that could not be looked at. 204; 404 once nobody waits any more, which ends the check |
| ✓ `PUT /pause` | `DevicePause`: somebody at the computer pauses the backups or goes on. 204. Only to a server whose `AgentConfig` has `takes_pause`. The time runs from the change, `seconds_ago` before the request; one that is over by now is none. When somebody changed it later, the answer is 204 too and the next `config` says what counts; 422 `pause` for minutes out of range |
| ✓ `POST /chunks/missing` | `ChunkQuery`, `MissingChunks`: what this device never sent or what is gone; a full run also has the known ones read again and asks for damaged ones |
| ✓ `PUT /chunks/{id}?run_id=` | plain chunk bytes; the server checks the id; 507 when the disk has less than 1 GiB left or is full. This also holds for a chunk that is stored already but that this device sends for the first time: it is written anew, so that no device learns what others have stored. Once nothing of a device names a chunk any more the server forgets that the device sent it, also when others have it still. 409 `quota` when the run went beyond the limit of the computer, see below; the run has ended |
| ✓ `GET /commands/{id}/image?page=` | `ImagePage`: one page of the block list of the image an open `restore_image` order names, from page 0 on; the chunks of its blocks are fetched with the route above, `page` being the page of the list. 404 once past the last page, 410 when it is damaged |
| ✓ `POST /runs/{id}/blocks` | `ImagePage`, for a run of a job with an image instead of `entries`: the blocks of all parts one after the other, `first` being the number of the page's first block in the whole image, `page` counting up from 0. A block is the id of its chunk or `null` for zeros; its length is not sent but follows from the parts (1 MiB, the last block of a part what is left). A part of an image of a whole disk also names `sector`, the logical sector size of that disk (512 or 4096), the same on every page; such an image is written to a disk only when both have the same, and one without it is not written to a whole disk at all. 422 `image` when a page is empty, has more than 16384 blocks or reaches past the image, 422 `order` when it does not begin where the one before ended or names other parts, 422 `chunks_missing` when it names a chunk this device has not sent with the length of the block, 409 `wrong_list` for a run of files. The same page again is fine |
| ✓ `POST /runs/{id}/entries` | `EntryPage`; 422 when it names a chunk this device has not sent, or with another length, 422 `chunk` for a file of more than 16 different ones below 256 KiB (an agent makes only the last one that small), 422 `page_limits` when the paths and link targets of several entries are more than 4 MiB, or when the list is out of order: sorted as in `compare_paths`, nothing twice, nothing below a file or link, nothing outside the job's paths, every folder before what is in it except above those paths, pages one after the other |
| ✓ `POST /runs/{id}/progress` | `Progress`, `ProgressResponse`. Only to a server whose `AgentConfig` has `takes_expected`: `expected`, the files and bytes a run without `baseline` counted ahead |
| ✓ `POST /runs/{id}/finish` | `FinishRun`; 422 when a page is missing, for an image also when its pages do not cover every block; the same end again is fine |
| ✓ `GET /runs/{id}/earlier/{run}?page=` | `EntryPageResponse`: the files of this page that the run may take over unread, from its `baseline` or the run it `resumes`; nothing from a damaged page, and no file that lacks a chunk |

Requests for another device's run get 409 like those for a run that has ended. Bodies of chunks,
pages, ends and results need a `Content-Length`. Of these and of the answers to a restore or from `earlier` the
server holds 48 MiB at a time, 24 MiB per device, and works on 4, 2 per device; more wait. Chunks of up to 256 KiB have turns of
their own, 32 at a time and 16 per device, as writing one is mostly waiting for the disk. A body above 8 MiB takes none of that
room: there is one place for those, and one device has at most one of them waiting for it, so the devices take turns. Every other request has one minute. A body has to come at 4 KiB/s, one above 8 MiB at
64 KiB/s and within five minutes; with the same 30 seconds of patience as above, or 408. Such
a request has as long as its body needs at that rate plus 30 seconds, at least 10 minutes; an answer
to a restore or from `earlier` as long as it needs at 16 KiB/s plus 30 seconds, at least 10 minutes,
and breaks off after that. When
the disk or the database of the server is full, the answer to any of them is 507 `disk_full`, and the
agent ends the run with the reason `server_disk_full` (`disk_full` is a full drive of the computer); nothing
half written stays, and the run cannot end as a snapshot that misses what was refused. Of warnings
and messages the server keeps 1000 characters, and only the message when the disk is full.

A run without progress for 10 minutes counts as failed, and so does one the server's end cut off. One
that goes on for 10 minutes after the admin cancelled it is ended as cancelled. What
it had listed is kept for 7 days or until the job's next snapshot: the next run of the same kind
`resumes` it, an ordered full one only when `after` says that it is another try of that order. An agent
whose line broke starts that run by itself.

The agent keeps the schedules of its jobs itself, by the clock of the device, and starts those runs
with the trigger `schedule`; `manual` is an order of the admin, `local` a start by somebody at the
device. The server looks every half minute for what `Retention` no longer keeps and deletes
it, so a lower number takes effect right after it was saved. The space comes back with a sweep. One goes on
beside running backups: a run keeps what it has sent, asked for or builds upon, and nothing else, also a backup that
was deleted meanwhile, whose space then comes back after the run. A run that sends no data and asks for none for 6 hours is ended with the
reason `stalled`, whatever signs of life its device gives; reading a large file asks all the time, and a run that waits for the end of a pause is
not meant. With `keep_last` and `keep_days` a snapshot stays when one of them keeps it; the days count back
from the newest snapshot. After a break more than a day longer than `keep_days` what was there before it stays for 14 days more, so that
two quick backups do not push out everything. Snapshots of `local` runs take no room from the others in `keep_last`. It never lets a snapshot go that started less than 14 days ago: a device decides
how often it runs. Retention goes by the files the server counted on a snapshot's pages, never by `stats.files`; a
snapshot without files pushes no snapshot with files out. Pages from before the server counted, or taken in from a
manifest, are counted first, and the job keeps everything until then. After the server found its database older than the backups, or made anew,
`retention_held` is set and nothing is deleted this way until the admin has looked at the rules.

A restore with `existing: keep_both` carries `copy_suffix` (`restored 2026-12-17`), fixed by the server when it
gives the order. For a file or link that is there already, the agent first looks whether it is the one of the backup
(a file of the same size and modification time; a link of the same time that leads to the same target): then
nothing is written and it counts as `kept`. The content of a file is not read, so one that was changed and given
its old size and time again counts as the same. Otherwise the file from the backup is written under `<name> (<suffix>)<extension>`, then `<name> (<suffix>) (2)<extension>`
up to 1000, taking the first name that is free (`copy_name` of the protocol crate). A name is cut in front of
its extension where it would pass 255 bytes, so it fits on every system, and holds only letters, digits, spaces and hyphens
besides its own: it never leaves the folder. A name that is taken stays taken, also by a copy of an earlier
restore: it proves nothing about what the backup has now, so the next number is used (a restore that goes on after a cut may
therefore make a second copy of a file). What was there is never changed. The agent checks
`copy_suffix` again and refuses with a warning, without writing, what it cannot make sense of.

A restore gives its device access to what was chosen from the one snapshot, and the folders on the
way there, for as long as the command is open; afterwards the answer is 409 `over`. It is open until
the device answers, the admin withdraws it or the device is silent for a day. An agent that was
stopped gets it again and goes on.

## Programs, `/downloads`

No sign-in: the programs hold no secret, and the line that installs the Linux agent fetches it
without a session (ADR 0004). `HANGAR_BACKUP_AGENTS` names the folder they lie in; the image has
`/agents` with the Linux agent of its own architecture.

| Route | Body, answer |
| --- | --- |
| ✓ `GET /downloads/{file}` | the program, `application/octet-stream` as an attachment, asked for again each time (`no-cache`); only the names `hangar-backup-agent-<os>-<arch>` and `hangar-backup-tray-<os>-<arch>` (`.exe` on Windows, no tray on Linux), each also with `.sig` behind it, of a file that lies in the folder itself, never a link, a folder or a path; 404 otherwise; 503 `busy` with `Retry-After` while 16 programs, installers included, are being sent |

## Web interface, `/api/v1`

Session cookie `__Host-hangar_backup_session` over HTTPS (`Path=/`, `Secure`, no `Domain`), and
`hangar_backup_session` only over plain HTTP on loopback; `HttpOnly`, `SameSite=Strict`. Over HTTPS
the session cookie without the prefix is not read, and signing in takes away the ones of earlier
versions. Of several session cookies the first 4 are looked at, and the first valid one counts.

Cookies do not tell ports apart, so the cookie alone opens nothing. A session is one tab: signing in
answers with its secret as well (`SignedIn`), and every request sends it in the header
`x-hangar-backup-session`. The web interface keeps it in `sessionStorage`, which belongs to one port
and one tab, so a new tab signs in anew; "duplicate tab" and restoring the last session of the browser
take `sessionStorage` along, and with it the secret. All tabs of a browser share the cookie: signing in
again as the same person keeps it, as somebody else replaces it. The other tabs are then locked out,
but their sessions are not over: whoever has their cookie and secret could go on. `POST /logout`
therefore goes by the secret alone, whatever the cookie is by now, and ends every session with the same
cookie. It takes the cookie away only when it is the one of these sessions, and answers 401
`signed_out` to a secret nobody has. One person has 64 sessions at most; with a new one the one used
longest ago ends. The server keeps hashes of both only.

Every request that changes something also needs the header `x-hangar-backup: 1`, which another
website cannot send. Without a session, thus also without one of its two halves, the answer is 401
`signed_out`, but for `/logout` as said above. A session ends 24 hours after its last use and 30 days after signing in.

**Tickets.** A browser that loads a download, a picture or a PDF by itself cannot send a header. For
that, `POST /tickets` takes a `TicketRequest`: the path and the query below `/api/v1`, exactly as they
are asked for later. The `Ticket` goes behind them as the last parameter, `ticket=`. It counts for one
`GET` of that address within 60 seconds, for this session and only together with its cookie. Rights
are checked when it is used, as with the header. There are tickets only for `/file`, `/preview`, `/zip`,
`/image/file` and `/image/zip` of `/snapshots/{id}`, 422 `query` for anything else. A session has 32
unused ones at most, the oldest gives way, and a restart of the server forgets them all. A `HEAD`
takes the header and no ticket. `Range` is not supported, so nothing goes on with a used ticket.

| Route | Body, answer |
| --- | --- |
| ✓ `GET /health` | the protocol, no sign-in |
| ✓ `GET /session` | `SessionInfo`, no sign-in; the server's version, `role` and `name` only with one; `recovery_key_saved` is always false for a member |
| ✓ `POST /setup`, `POST /login`, `POST /logout` | `SetupRequest` and `SignInRequest`, both `SignedIn`, 200; none; signing in is 401 `code_needed` or `code`, and 429 `code_paused`, with the second factor on, see below. 422 `password_length`, and `password_common` for one that everybody tries first, that is little more than the name of the program or, for a member, their own |
| ✓ `POST /tickets` | `TicketRequest`, `Ticket`, see above |
| ✓ `POST /password` | `PasswordChange`; ends the other sessions of the same person, and with the admin's the open invites for devices and members, and every rescue code and boot stick. 401 `code_needed` or `code` with the second factor on; 422 as for `/setup`, before the old one is looked at |
| ✓ `POST /recovery-key`, `POST /recovery-key/saved` | `LoginRequest`, `RecoveryKey`, 401 `code_needed` or `code` with the second factor on; none |
| ✓ `GET /overview` | `Overview`; what the store takes on the disk is measured in the background; `sweep_blocked` is set while the server cannot delete anything, with the damaged snapshot when deleting that one helps; `retention_held` while old backups stay until `POST /retention/resume` |
| ✓ `GET /statistics?days=&offset_minutes=` | `DayFigures` per day and device, at most 366 days; the days are those of a clock so many minutes ahead of UTC |
| ✓ `POST /retention/resume` | none; the admin has checked what each job keeps |
| ✓ `GET /devices`, `PATCH /devices/{id}`, `DELETE /devices/{id}` | `Device` (`can_keep_both`: the agent can restore with "keep both"; `can_image`: it can back up and write back images; `can_disks`: whole disks as well; all known after its first poll); `DeviceName`; with its backups, 409 `restoring` while another device restores one |
| ✓ `POST /enrollments` | `Enrollment`, valid for one hour; 409 without an https:// address |
| ✓ `GET /downloads` | `Downloads`: the systems whose agent the server has, and the pin of its own certificate's public key for `curl --pinnedpubkey`, and as `fingerprint` the SHA-256 of that certificate, 64 lower case hex digits without separators, as the log says it at the start; both `null` with `HANGAR_BACKUP_TLS=off` |
| ✓ `POST /installers/{target}` | `InstallerRequest`, the Windows agent with the invite appended (ADR 0004) as `hangar-backup-setup.exe`; only checks that it is an invite, 422 `invite` otherwise; 404 for another system or one whose agent is missing; 503 `busy` as for `/downloads`. The invite stays out of the URL and every log |
| ✓ `POST /devices/{id}/browse` | `BrowseRequest`, `BrowseResponse`: at most 5000 entries, folders first, without `path` the drives or `/`; no `GET`, because the device does something; 409 `not_listed` when the device cannot list it, 504 `silent` when it does not answer within 20 seconds, 422 `paths` for what is no absolute path there |
| ✓ `POST /devices/{id}/measure` | `MeasureRequest`, `MeasureAnswer`: what a job with these `paths` and `excludes` would take (`files` with links, `bytes`), and for each of at most 20 `groups` of patterns what it would save on top. The device walks its folders by the rules of a backup and reads no file; after 60 seconds it answers with what it has and `partial`. `unreadable` counts what it could not look into, a path that is not there included. `bytes_per_second` is what the last backups that sent at least 100 MiB over 10 seconds or more did, `null` without one. Asked as `browse`: the answer may take up to 80 seconds; 409 `unsupported` for an agent without `measure`, 409 `not_listed` when the device cannot, 504 `silent`; 422 `paths` for more than 200 paths, none, or one that is no path of the device, 422 `job` for patterns or group ids out of bounds |
| ✓ `POST /devices/{id}/cover` | `CoverRequest`, `CoverAnswer`: whether every file and link in `path`, or the file, is in the newest undamaged backup of a job of files of the device, with the same size and time of change (links: the same target). Nothing is left out: what a job excludes is `missing`. A file that changed while it was read counts as `changed`. Folders are not counted. `uncovered` names the first 200; `unreadable` counts what the device could not look at, and `partial` is set when the device or a list was not looked through to the end: then nobody may say that all is backed up. `snapshots` are the backups that have covered files, newest first, kept ones preferred. Status codes as `measure`, and 409 `not_listed` also when `path` is not there |
| ✓ `POST /devices/{id}/disks` | none, `DiskList`: the disks of the device and their partitions, at most 64, with `no_backup` and `no_restore` for what cannot be done and why. Asked and answered as `browse`: 409 `unsupported` for an agent without `disks`, 409 `not_listed` when the device cannot, 504 `silent`. The agent answers the command `list_disks` with `disks`; a list outside the limits, with a disk that nobody could recognize or that shares serial number and size with another one and is not refused both ways, or with a control, format or direction character in a text, is 422 `answer` to it, and the admin's request goes on waiting |
| ✓ `POST /devices/{id}/rescue` | `RescueCodeRequest`, `RescueCode`: a code for a boot stick, once and for an hour, see below. 403 `wrong_password`, 401 `code_needed` or `code` with the second factor on, 429 as at the sign-in, 409 `no_backup` when the device has no image, 404. A new code ends the earlier one and the session it opened |
| ✓ `DELETE /devices/{id}/rescue` | none; the code and the session of the stick end at once. 204, also when there is none |
| ✓ `GET /jobs`, `POST /devices/{id}/jobs` | `ListedJob` (a `Job` with `held` when a move keeps it off), `JobSettings`; a job with `image: { source }` backs up the image of a file or device of the device, named by an absolute path (no `paths`, no `excludes`, full schedules only, 422 `job` otherwise), 409 `unsupported` when its agent cannot read images; with `disk` in `image` it is a whole disk, found by serial number and size wherever it is, 409 `unsupported` for an agent without `disks` |
| ✓ `PUT /jobs/{id}`, `DELETE /jobs/{id}` | `JobSettings`, 409 `method` when that is another one, 409 `content` when it would turn files into an image or back, or name another `disk`, one more or none (`source` may change), 409 `restoring_files` when it would turn the job on while the files it was moved with come back; with its backups, 409 `restoring` while one is being restored; an open trial is withdrawn instead. `PUT` with the password when it keeps fewer backups, see [below](#asking-for-the-password-again) |
| ✓ `POST /jobs/{id}/run` | `RunJobRequest`, `CommandStatus`; 409 while the job runs, 409 `method` for the kind it does not make (an image only makes full ones), 409 `paused`, 409 `quota` while the backups of the device take as much as they may, 409 `restoring_files` while the files it was moved with come back; open until the backup begins, withdrawn after a day without the device |
| ✓ `GET /runs?device_id=&job_id=&result=&before=&limit=` | `Run`, newest first, all of them combined and every page full; `result=trouble`: those whose backup has gaps or is damaged and those that failed, but for one that a pause only put off; `result=complete`: those whose backup is there, whole and undamaged; a cancelled run and one whose backup was deleted are in neither; 400 for any other value; `image` is set for a run of a job with an image, whose snapshot has blocks and no files. While a run goes on, `expected` says how much it will be about (`files`, `bytes`): what the device counted ahead, else the backup before, for an image its size; `heard_ms` is when the server last heard of the run, so the speed is the difference between two answers with another one. Missing when nobody knows |
| ✓ `GET /runs/{id}`, `POST /runs/{id}/cancel` | `RunDetails`; the device hears of it with its next progress |
| ✓ `GET /snapshots/{id}/entries?path=&after=` | `SnapshotFolder`, what lies directly in one folder; without `path` what the snapshot starts with; `next` is the `after` of the next question |
| ✓ `GET /snapshots/{id}/search?q=&path=&after=&limit=` | `SnapshotSearch`: the entries (files, folders, links) of the whole snapshot, or below the folder `path`, whose name holds `q` in any case (Unicode lower case), as a part of the name, never of the path, in the order of the file list, with the fields of `/entries` so the interface can jump to the folder. `q` has 1 to 255 characters after trimming, else 422 `query`; `limit` is 100 by default and at most 500. An answer reads at most 50 pages of the list (up to 100,000 entries): when it stops there or at `limit`, `next` is the last entry looked at and the next question names it as `after`, also when `entries` is empty. 404 for an unknown snapshot or a `path` that is no folder of it. Measured: see below |
| ✓ `GET /snapshots/{id}/file?path=` | the file as a download; 410 when its backup is damaged. Damage found further on cuts the download off, so it is shorter than its `Content-Length`. 503 `busy` with `Retry-After` when there is no room, see below |
| ✓ `POST /snapshots/{id}/restore` | `RestoreRequest`, `CommandStatus`; `existing` is `keep`, `overwrite` or `keep_both` (the file from the backup comes beside the one that is there, see above), then `copy_label` (the word in the name, in the language of the interface, 1 to 24 Unicode letters or digits, spaces or hyphens, no invisible filler letters, `restored` when missing) and `offset_minutes` (how far the browser's clock is ahead of UTC) fix the day in the name. 422 `paths` for more than 1000 or invalid ones, 422 `target` for a folder that is no path of the device and for `moved`, which only `POST /devices/{id}/move` orders, 422 `copy` for a label or offset that is not valid; 409 `unsupported` for `keep_both` when the agent of the device that writes the files did not name `keep_both` (an older agent would not read the order), 409 `platform` for the original place on another platform, 409 `too_many_restores` with 50 open ones for the device |
| ✓ `POST /snapshots/{id}/restore-image` | `ImageRestoreRequest`, `CommandStatus`: the agent writes the image of the snapshot to `target`, an absolute file name of that device in its own form, and then reads it back and compares every block with the list. With `disk` it is written to the whole disk of that identity, wherever that is now: that needs `overwrite`, 422 `target` without it or for an identity that is none, 409 `unsupported` for an agent without `disks`, 409 `in_use` while a job of the device reads that disk. A device without `disk` is refused (the result is `failed`). The target is what the admin named and nothing else is written: one that is there already is written only with `overwrite`; it has to be a file, not a link, as large as the image or larger, and cannot be what an image is being read from. The image is always written beside its name, readable only by the agent's user, and gets the name only once it is checked; what lies behind the image in a larger file is kept. The result is `restored` with `files` the parts and `bytes` the size, or `failed` with the reason, also when what was written does not match the list. 409 `not_image` for a snapshot of files, 409 `image` for the other restore route on an image, 409 `unsupported` for an agent that cannot, 409 `in_use` when the device is reading an image from the target, 422 `target` for a target that cannot be a name or is not absolute. `GET /snapshots/{id}/entries`, `search` and `file` answer an image with 409 `image` |
| ✓ `GET /snapshots/{id}/image/partitions` | `ImagePartitions`: what is in the image of a disk. An image without a partition table is one partition with the number 0. `readable` is `true` only for NTFS; exFAT, FAT, ReFS, BitLocker, ext4, XFS, Btrfs and LUKS are named in `file_system` and cannot be looked into. This and the three below: closed to members; 404 `not_found`, 409 `not_image` for a snapshot of files, 410 `damaged` when a stored block or page is |
| ✓ `GET /snapshots/{id}/image/entries?partition=&path=&cursor=` | `ImageEntries`: a folder, or the root without `path` (`/a/b`, upper and lower case matter), folders first, 1000 at a time; `next` goes into `cursor`, 422 `query` for one that is none. `unreadable` says why the content of an entry cannot be had: `compressed`, `encrypted`, `link` (never followed), `damaged`, `unsupported`. Further contents of a file (alternate data streams) are not shown. 404 for a partition or folder that is not there and for a file; 409 `image_unsupported`, `image_damaged` or `image_link` when the partition or the folder cannot be read, 409 `image_limit` for a folder whose names take more than 48 MiB of memory (about 500,000 of usual length, 60,000 of the longest), or when an answer takes longer than 30 seconds. One of these answers is made at a time, others wait; reading ends when the browser goes |
| ✓ `GET /snapshots/{id}/image/file?partition=&path=` | the content, always as a download, with its `Content-Length`: exactly the size of the file or the download breaks off, as with `/snapshots/{id}/file`. 409 `image_compressed` (NTFS compression and `compact.exe`), `image_encrypted` (EFS), `image_link`, `image_damaged`, `image_unsupported` (other reparse points, such as files a cloud service or deduplication keeps elsewhere), never an empty or shorter file. 404 for a folder. At most 4 at a time, 503 `busy` with `Retry-After` |
| ✓ `GET /snapshots/{id}/image/zip?partition=&path=&offset_minutes=` | the folder, or the whole partition without `path`, as a ZIP, with the rules, the names and the places of `/snapshots/{id}/zip`, and only one of an image at a time. What cannot be read is left out and named with its reason in `hangar-backup-notes.txt`, which also counts the files with further contents; damage in the store breaks the ZIP off. Also left out and named: what takes longer than 30 seconds to find, a folder whose names, with those of the folders around it, take more than 48 MiB, the second of two equal names in a folder, and, only counted, entries that no system shows (a short name without a long one, or a file of the file system outside of the root). A ZIP of more than 4,000,000 names or 1,000,000 folders breaks off. The session is looked at every 3 seconds, also while nothing is sent. 505 `http_version` for HTTP/1.0 |
| ✓ `DELETE /snapshots/{id}` | 409 `restoring` while it is being restored, but an open trial of it is withdrawn (its result is `cancelled`); the run stays in the history, the space comes back with the next sweep |
| ✓ `GET /restores`, `GET /restores/{id}` | `Restore`, the newest 20 that are open or were answered in the last 7 days, newest first; one by the id of its command, 404 when it is gone. While a restore runs, `progress` says how far: `files`, `bytes`, `kept` and `failed` from its agent, and `total_files` and `total_bytes` (files and links the order takes, size of the files) once the server has counted them in the file list, which it does once after the first word. Done are `files + kept + failed` of `total_files`. `progress` is `null` while it waits, once it is over (`GET /commands/{id}` has the figures) and for an agent that says nothing. Only in memory: a restart of the server drops it until the agent's next word. `state` is `cancelled` when the admin withdrew it. `rescue` marks what a boot stick wrote: it has no `progress`, runs until the stick tells its result or loses its access, and withdrawing it ends that access. `rescue_disk` is the disk the stick says it wrote, once it told its result |
| ✓ `GET /commands/{id}`, `POST /commands/{id}/cancel` | `CommandStatus`, kept for 7 days after the answer; withdraws the command, the device hears of it with its next request, and its result is `cancelled`. An `update_agent` order can only be withdrawn until a poll handed it out, 409 `handed_out` from then on: the agent would not hear of it |
| ✓ `GET /second-factor`, `POST /second-factor/begin` | `SecondFactor`; `PasswordRequest`, `SecondFactorSecret`: nothing is on yet, 409 `already_on` |
| ✓ `POST /second-factor/confirm`, `POST /second-factor/disable` | `SecondFactorCode`, `RecoveryCodes` (10, shown once), the passkeys of the person are deleted, 401 `code`, 409 `not_begun` more than 15 minutes after `begin` or after a restart; other sessions end. `LoginRequest`: password and a code, 401 as for `/login` |
| ✓ `GET /passkeys`, `POST /passkeys/begin`, `POST /passkeys`, `DELETE /passkeys/{id}` | those of whoever asks, see [below](#passkeys). `Passkeys`; `LoginRequest` with password and code, answers as for `/password`, `PasskeyCreation`; `NewPasskey`, `Passkey`, 422 `name`, 403 `passkey` when anything of it is not right, 409 `not_begun` without a `begin` of this session in the last 5 minutes; 204, 404 also for one of somebody else. 409 `address` when the server has no address a passkey can be for, 409 `too_many_passkeys` beyond 10 |
| ✓ `POST /passkeys/challenge`, `POST /passkeys/login` | without a session: none, `PasskeyChallenge`; `PasskeyLogin`, `SignedIn` as at `/login`, 403 `passkey` for every reason against it, 429 `too_many_attempts` |
| ✓ `GET /notices`, `PUT /notices`, `POST /notices/test` | `NoticeSettings`, secrets as `SECRET_KEPT`; `NoticeSettings`: `SECRET_KEPT` keeps the secret only for the same place and user, a webhook goes by its hidden address; `NoticeSettings`, `NoticeTest`: one trial notice per channel, nothing is saved; with the password when a channel is not among the saved ones. 422 `notices`. Saving with the password when a channel comes, goes or changes, or somebody hears of less than before. Saving may send a last word to the channels of before, 429 `notices_waiting` when too many of them wait, see below |
| ✓ `GET /check`, `PUT /check`, `POST /check/start` | `CheckStatus`, `CheckSettings`, none; 422 `check` for days other than 1 to 365, 409 `running`. `last.damaged` and `last.snapshots` go down as soon as something came back or no backup needs it any more; while `running`, `total` is an estimate until the lists are read |
| ✓ `GET /copy`, `PUT /copy` | `CopyStatus`, the secret as `SECRET_KEPT`; `CopySettings`: `SECRET_KEPT` only for the same endpoint, bucket and access key. 422 `copy_target`, also for `folder` without `HANGAR_BACKUP_COPY`. With the password for a first or other place, any change of it and another number of `keep_deleted_days`; the server talks to no place before. Fewer hold only once the days of before have passed, and `lowering` says how many still hold and up to when (`from`, seconds). A new place ends a copying that is going on; nothing is deleted at the old one. In `running`, `checked` and `total` are lists of files |
| ✓ `POST /copy/prepare` | none; makes the folder or bucket the place of the copy, and does nothing when it is already. The copy of another server with the same key, of a clone of this one, or of this one before `rebuild-database`, is taken over; the other server stops. 409 `foreign` when a copy with another key, or a store or files without a marker, lie there, 409 `running`, 422 `copy_target` without a target, 502 `copy_place` when the place does not answer or refuses. A bucket needs it too. Copying begins by itself afterwards |
| ✓ `POST /copy/start` | none; 409 `running`, 422 `copy_target` without a target |
| ✓ `POST /alarms/{id}/dismiss` | none; retention of the job goes on. `Overview.alarms` lists the open ones |
| ✓ `POST /concerns/{id}/dismiss` | none, 204, also again; 404 for an unknown one. `Overview.concerns` lists the open ones, see [silent gaps](#silent-gaps) |
| ✓ `GET /drill`, `PUT /drill` | `DrillStatus`; `DrillSettings`, `DrillStatus`: 422 for days other than 30 to 730, see [the emergency drill](#the-emergency-drill) |
| ✓ `POST /drill/steps` | `DrillDone`, `DrillStatus`: 409 `drill` for `copy` or `restore` when the server does not find it done, 422 for `key` |
| ✓ `POST /drill/key` | `DrillKey`, `DrillStatus`: 403 `wrong_key`, also for what is no key at all. Only wrong ones are counted, apart from the limit for passwords and with the same numbers, then 429 `too_many_attempts` with `Retry-After`. The key is only compared, and is in no log and no error |
| ✓ `GET /server-update`, `PUT /server-update` | `ServerUpdate`; `ServerUpdateSettings`, `ServerUpdate`: the answer does not wait for the look, so ask again a moment later, see [a newer version](#a-newer-version) |
| ✓ `PUT /devices/{id}/look` | `DeviceLook`, 204: how every browser shows the computer, as `Device.look`, which members see as well. A field that is left out is as at the beginning. 422 `look` for a group that is not 1 to 40 visible characters |
| ✓ `PUT /snapshots/{id}/keep`, `DELETE /snapshots/{id}/keep` | `KeepRequest`, 422 `label`; `Run.kept` is the label. Deleting a kept one is 409 `kept`; with its job or device it is deleted |
| ✓ `POST /snapshots/delete` | `DeleteSnapshots`, `DeletedSnapshots`; 422 `too_many` for more than 1000. Open trials of them are withdrawn |
| ✓ `GET /statistics/storage?days=&offset_minutes=` | `StorageFigures`; measured once a day at least, so days before the first measurement are missing |
| ✓ `GET /devices/{id}/versions?path=` | `FileVersions`; looks at the newest 500 backups and reads at most 100 pages of their lists, `more` when older ones are left |
| ✓ `GET /devices/{id}/suggestions`, `POST /devices/{id}/suggestions` | `Suggestions`: what the device said last, 404 `never` when it never did; asks it now, 409 `unsupported` for an agent without `folders`, 504 `silent`. Kept encrypted. The server asks once a week by itself, and again after a day when the device did not answer. `covered` when a job of files that is on has the folder in or below its paths and does not leave it out as a whole: neither the folder, nor one above it, nor all that is in it. `exclude` is only ever `{path}/**/{name}` with a name of `BROWSER_CACHES` in `ease.rs`, and only for `browser`: the server drops everything else a device names, and a folder or drive whose path is longer than 4096 bytes, deeper than 64 names or has a name of more than 255 characters |
| ✓ `PUT /devices/{id}/suggestions/hidden` | `HiddenSuggestions`: paths of that device to hide and to show again, the others stay as they are; at most 1000 stay hidden, 422 `path`; compared in any case on Windows |
| ✓ `GET /jobs/{id}/large?path=` | `LargeFolders`: the 50 largest files and folders directly in `path`, a folder in the newest backup, or without it directly in the paths of the job; one of those that is a file is told itself. Plain sizes, links count nothing. Everything in the folder is added up: when that takes longer than 20 seconds the answer is 503 `busy` with `Retry-After`, and the same request again goes on where the last one ended. 409 `no_backup`, 409 `content` for an image, 404 for a path that is no folder in it, 410 when the list is damaged |
| ✓ `GET /trials`, `PUT /trials` | `TrialStatus`, `finished_at` in seconds; `TrialSettings`, 422 `trials` for days other than 1 to 365. By default every 7 days, for each job with files whose device can |
| ✓ `POST /jobs/{id}/trial` | none, `CommandStatus`, the open one when there is one; 409 `no_backup`, also when no file with content that can be tried is found in the part of the list that is looked at, 409 `unsupported` for an agent without `trial_proof` (one that names `trial` is too old), 409 `content` for an image. The agent gets the command `try_restore`, shows with `/agent/v1/commands/{id}/proof` that it has the files, and reads those with the routes of a restore; it answers `restored`, where `files` are those that came back the same |
| ✓ `GET /snapshots/{id}/changes?since=&cursor=` | `ChangesPage`; 422 `snapshots` when the two are not of one job or are not older and newer, 409 `content` for images, 422 `query` for a `cursor` that is none, 410 when a list is damaged. An answer reads at most 100 pages of the lists, so `changes` can be empty while `next` is set. Rights, owner and times alone are no change |
| ✓ `GET /snapshots/{id}/preview?path=` | a picture (PNG, JPEG, GIF, WebP, AVIF), a PDF or text, told by the first bytes and never by the name: HTML, SVG and everything else that is text comes as `text/plain; charset=utf-8`, cut at 1 MiB, or after 1000 chunks of a file in very small ones, with `hangar-backup-cut: 1`. `nosniff`, `Content-Security-Policy` without scripts, `Content-Disposition: inline` with the name, `frame-ancestors 'self'`: a picture belongs in an `img`, a PDF in an `iframe` of the web interface without the attribute `sandbox`, text is fetched and set as text. 415 `no_preview`, 413 `too_large` over 50 MiB, for a picture of more than 100 megapixels, and for one that does not say in its first 8 MiB how many it has, 410 when damaged, 503 `busy` as for `/file` |
| ✓ `GET /snapshots/{id}/zip?path=&offset_minutes=` | the folder `path`, or everything without it, as a ZIP made while it is sent, without a `Content-Length`; damage breaks it off, so that the browser calls the download failed. A browser that takes nothing loses its place like every client (see above). Links and paths too long for a ZIP are left out, and names are changed that Windows takes for something else, that are the one of the text file in any case, or that hold characters which turn or hide a part of them; `hangar-backup-notes.txt` in it names them, and says so when names differ only in case (compared up to 1,000,000 names), because Windows may overwrite one with the other. Not compressed. `offset_minutes` (the browser's clock ahead of UTC, 0 without it) is for programs that only know local time; the exact UTC time is there too. 404 for a folder that is not there, 409 `content` for an image, 410 when the beginning of the list is damaged. At most 2 at a time, one for each person, and a member never gets the last one, which is kept for the admin; else 503 `busy`. 505 `http_version` for HTTP/1.0, which cannot tell a broken archive from a whole one |
| ✓ `GET /devices/{id}/search?q=&cursor=` | `DeviceSearch`; `q` as in the search of one backup, 422 `query` also for a `cursor` that is none. Newest backup first, each path once with the newest backup that has it. An answer reads at most 50 pages of lists, so `found` can be empty while `next` is set. `incomplete` says that a damaged list was passed over. After a restart of the server, or in a search with more than 100,000 results, a path can come twice |
| ✓ `POST /devices/{id}/move` | `MoveRequest`, `MoveAnswer`; the same `request_id` with the same content gets the same answer for 7 days, also after a restart, and with another content 409 `request_used`; a move that was refused is not remembered. 422 `move` for a `request_id` that is none, another platform, the same device, a job of another one, a folder that is none, `from` and `to` that are the same or lie in each other, or, with `restore`, something of `from` to rename while one of the backups has something in `to` (on Windows and macOS in any case), where two files would go to one place; the backups decide that, not only what the jobs name today, 409 `unsupported` when the other agent cannot do what a job needs, and for `folder` with `restore` when it did not name `moved` and a job with a backup names something in or above `from` or its backup has something there; 409 `too_many_restores`, 404 for an unknown device. Nothing is made when one part cannot be. While the files come back the new job is off and `held` in `GET /jobs` is `restoring`; the server turns it on when all of them are there. `restore_failed` stays until `PUT /jobs/{id}` turns it on. A job that was off, or has no backup, begins as it was. No backup of a new job begins while its files come back, also not by hand, by the device or of a job that is off: 409 `restoring_files`. The same move sent again while its files still come back answers with the jobs and restores that are there (same old job, name and paths); a job without a restore, or one whose restore is over, is copied anew with another `request_id`. `on_connect` is left out of a new job when the other agent did not name `drives`. The copy of a job of a whole disk begins turned off: the disk it names is one of the old computer. The lists of all backups are read before the answer, within the minute every request has: a very large move from slow disks is made in parts, some jobs at a time |
| ✓ `PUT /devices/{id}/limits` | `DeviceLimits`; `Device.limits`, `Device.can_limit`, `Device.can_hooks`; 409 `unsupported`, 422 `limits` |
| ✓ `PUT /devices/{id}/pause`, `DELETE /devices/{id}/pause` | `PauseRequest`, none; `Device.pause`, `Device.can_pause`; 204, 409 `unsupported`, 422 `pause`. A pause can also be ended when the agent went back to a version without `pause` |
| ✓ `PUT /devices/{id}/wake` | `WakeRequest`; `Device.wake`, `Device.can_wake`; 204, 409 `unsupported` |
| ✓ `PUT /devices/{id}/quota` | `QuotaRequest`; `Device.quota`; 204, 422 `quota` below 1 GiB |
| ✓ `POST /devices/{id}/update` | none, `CommandStatus`, the open one when there is one; `Device.update`; 409 `unsupported`, `no_update` |
| ✓ `POST /notices/weekly/test` | none; sends the report of the last 7 days now to every saved channel; answers like `POST /notices/test`. The one of the week still comes |
| ✓ `GET /lock`, `PUT /lock`, `DELETE /lock/lowering` | `LockStatus`; `LockRequest`, `LockStatus`; none: the lowering is withdrawn. 422 `lock` for days other than 1 to 365. A longer period than the one in force, also turning it on, needs `password`, and `code` with the second factor: 403 `wrong_password`, also without one, 401 `code_needed` or `code`, 429 as at the sign-in. See below |
| ✓ `DELETE /devices/{id}/access` | none: the token of the device ends at once with what it asks for right now, its running backup is cancelled, its jobs are turned off, its backups stay; `Device.detached`. 204, also the second time. From then on 409 `detached` for a run, a job, a restore or a move to it, and 409 `unsupported` for what needs a feature of its agent; its backups can be restored on other devices |
| ✓ `POST /snapshots/{id}/shares` | `ShareRequest` (`path` of an ordinary file or a folder, `valid_hours` 1 to 720, `max_downloads` 1 to 100 or `null`, `password` of 6 to 200 characters or `null`), `NewShare`: the token of a link, see [below](#links-to-a-file), told only here; 400 for other numbers and for what is neither a file nor a folder of a backup of files, 422 `password_length`, 422 `share_large` for a folder with more than 100,000 entries or 100 GiB, 503 `busy`, 404 for a backup or path that is not there, 409 `too_many_shares` beyond 100 open ones |
| ✓ `GET /shares`, `DELETE /shares/{id}` | `Share`, newest first, only those that still open something; 204, ends the link and what is being downloaded through it, 404 for an unknown one |
| ✓ `POST /snapshots/{id}/exports` | `ExportRequest`, `ExportTicket`: a folder, or everything, as one encrypted file, see [below](#exports). 422 `password_length` for fewer than 10 characters or more than 1000 bytes, 422 `password_common`, 409 `content` for an image, 404 for what is no folder of the backup, 503 `busy` with `Retry-After` while others are prepared |
| ✓ `GET /exports/{ticket}` | the file, loaded by the browser itself with the cookie alone; 401 `signed_out` for everything that is no ticket of this session, 505 `http_version` for HTTP/1.0, 503 `busy` |
| ✓ `GET /members`, `POST /members` | `Member`; `MemberSettings` with the password, see [below](#asking-for-the-password-again), `MemberInvite`; 422 `member` for a name or device that is none, 409 `name` when somebody has it, 409 `too_many` |
| ✓ `PUT /members/{id}`, `DELETE /members/{id}` | `MemberSettings`, with the password when a device is added, none; in force at once; removing ends the sessions and withdraws the restores that have not begun |
| ✓ `POST /members/{id}/invite` | `LoginRequest` (`password`, `code`), 401 and 403 as below, `MemberInvite`: a new password; the old one, the second factor and all sessions end at once; one that is locked stays so, and joins only once unlocked |
| ✓ `PUT /members/{id}/locked` | `MemberLock`; locking ends the sessions and withdraws the restores no device has begun, unlocking takes the password |
| ✓ `POST /members/{id}/second-factor/disable` | `LoginRequest` with the password of the admin and the code; 204, also when the member has none; 404 for an unknown member. The password of the member stays |
| ✓ `POST /join` | `JoinRequest`, `SignedIn`, 200, no session needed; signs in. 403 `invite` for a code that is unknown, used or too old, 422 `password_length` and `password_common`; counts like a sign-in |
| ✓ `GET /activity?before=&limit=` | `Activity`, newest first, 50 by default and 200 at most; `role` is `admin`, `member`, `stick` or `guest` (whoever has a link to a file); `member` without a `member` is a sign-in with a name nobody has; failed sign-ins, and downloads from the backups of one device, once an hour for each person; what else a member does again within an hour is counted in `count` of the one entry; of the admin, the boot sticks and the guests at most the newest 5000 entries of each deed |
| ✓ `POST /devices/{id}/hooks` | `{}`, `HookList`; 409 `unsupported`, 504 `silent`. The agent answers the command `list_hooks` with `browsed`: first the folder, then the programs that may start now; names that are none are left out |

**Boot stick, `/api/v1/rescue`.** The stick writes an image back without the installed system. It has no cookie: `POST /rescue/session` takes the code, every
other route `Authorization: Bearer <token>` of that session, and none of them asks for `x-hangar-backup`.

| Route | Body, answer |
| --- | --- |
| ✓ `POST /rescue/session` | `RescueSessionRequest`, `RescueSession`; 403 `rescue_code` for a code that is wrong, used, replaced or older than an hour, always the same answer. A right code always gets through. Only wrong ones are counted, apart from the limit for passwords and with the same numbers: beyond them a wrong one is 429 with `Retry-After` |
| ✓ `DELETE /rescue/session` | 204: the stick is through and gives the session up; what it was still reading is `cancelled` |
| ✓ `GET /rescue/images` | `RescueImages`: the images of this one computer, newest first; `sector` is the sector size a disk needs, left out when the image does not say it |
| ✓ `GET /rescue/images/{snapshot}/blocks?page=` | `ImagePage`, from page 0 on. The first one begins to read the image: from then on it is in `GET /restores` and nothing deletes it. 404 `not_found` for what is no image of this computer, 404 once past the last page, 410 `damaged`, 409 `too_many_restores` when the session began 100 already |
| ✓ `GET /rescue/images/{snapshot}/chunks/{chunk}?page=` | plain chunk bytes, only of a block that `page` of this image names, else 403 `not_included`; 409 `over` before a page was asked for and after the result; 410 `damaged` |
| ✓ `POST /rescue/images/{snapshot}/result` | `RescueResult`, 204: closes the entry in the history. The first word counts, the same again is fine; 409 `over` for an image the stick never read, 422 `target` for a disk without a valid identity |

A session lasts 24 hours from the last read of image data (a page or chunk), 7 days at most after the code was taken, and goes on after a break of the line, a restart of the stick that kept its token, or a restart of the server. It only reads,
and only images of the computer the code was made for. It ends at once, with 401 `token`, by the stick itself, a new code, `DELETE /devices/{id}/rescue`, withdrawing its entry in
the history, taking the access of the computer away or deleting it, and with a new password of the admin or when their second factor is turned on or off. What was still
being read is then `cancelled`, or `failed` when the time ran out, and an answer on its way is cut off. Only `reset-password` is another process: while the server
runs, new requests are refused at once, and an answer on its way ends within about 30 seconds. The server keeps only hashes of code and token.
The code holds the start of the fingerprint of the server's certificate when that is one it made itself, as an invite does; with
`HANGAR_BACKUP_TLS=off` it holds none, and only the certificates of the stick's system count. `GET /activity` lists `rescue_code`,
`rescue_session`, `rescue_read`, `rescue_restored`, `rescue_failed` and `rescue_ended`, those of the stick with the
`role` `stick`, and `rescue_session` with the `address` it came from. The events `rescue_code` and `rescue_used` tell the admin of every code and of its use.

<a id="links-to-a-file"></a>**Links to a file or folder, `/api/v1/share`.** For somebody without an account. The web interface makes the link `/share#<token>`: what follows the `#` is
never sent to a server. There is no cookie, and neither route asks for `x-hangar-backup`. The token goes in the body, never in an address.

| Route | Body, answer |
| --- | --- |
| ✓ `POST /share` | `ShareTokenRequest` as JSON (`token`, `password` when it has one), `SharedFile`: name, size, whether it is a folder, end and downloads left, nothing of where it was, the computer or the job. Uses nothing up. 403 `share_password`, see below |
| ✓ `POST /share/download` | the same as a form (`application/x-www-form-urlencoded`, fields `token` and `password`), so that a browser saves the file without holding it; the file as an attachment, a folder as a ZIP. 403 `share_password`, 505 `http_version` for a folder over HTTP/1.0, 503 `busy` with `Retry-After` when no place is free |

A wrong token, a link that expired, was used up or taken back, and a backup or file that is gone or damaged are all 404 `share_gone` with the same words. A right token always gets
through, with a password as far as the next paragraph says. Only wrong ones are counted, apart from all other limits and with the same numbers: beyond them a wrong one is 429 `too_many_attempts` with `Retry-After`.
A download counts once its first piece is read, in one step with the look at how many are left; one that breaks off later has counted, a refused one has not. The last one
runs to its end. A download that was broken off stays counted, also that of a link for one: the server does not know how much arrived, and whoever broke off just before the end would have the file and the download back. It breaks off before the next piece once the link is taken back or expires or the backup is deleted. A link keeps no backup from being deleted.
A new password of the admin, turning their second factor on, and `reset-password` end all links. The server keeps a hash of the token, and path, size and the hash of the password
encrypted. `GET /activity` lists `share_created`, `share_ended` and, once an hour for each link, `share_used` with the `role` `guest`, each with the name of the computer and never of the file.
A rebuilt database has no links.

**A link with a password.** Without it, or with a wrong one, both routes answer 403 `share_password` with the same words and nothing of the file. That a link has one is told only to who has its token.
A wrong one counts for the link, whatever address it comes from and also when many come at once; the 20th ends the link, for good. A right one does not count, also when nobody waits for the answer any more, and forgives none.
One that is missing, or that no link can have by its length, is no attempt. Passwords are hashed with Argon2id, two at a time for all links and one for each link, apart from the sign-in; a request
waits up to 3 seconds, then it is 503 `busy` with `Retry-After`. Links from before there were passwords and folders go on as they were.

**A link to a folder** gives what `GET /snapshots/{id}/zip` gives of it, with the same rules for links, names and damage. The ZIP begins with the folder itself, and neither its names nor the notes
in it say what lies above. A whole backup is called `backup`. Its size is that of the files in it.

Downloads through links have places and memory of their own: 4 folders at a time, 2 for one link; of files 16 at a time, 8 for one link, 50 MiB in all and 25 MiB for one link, and 2 file lists read at a time, one for each link.
So they keep nobody out who is signed in. A request waits up to 3 seconds for each.

<a id="exports"></a>**A backup to take along.** `POST /snapshots/{id}/exports` takes the folder and a password for the file, checks both and answers with a ticket; `GET /exports/{ticket}` is the file,
the ZIP of `/zip` encrypted as [export-format.md](export-format.md) says, ending in `.hbexport`. `hangar-backup-agent open-export` opens it on any computer, without the server. The
server keeps neither the password nor the file: the key made from it lies in memory until the ticket is used, for 60 seconds, 8 at most, of which the oldest gives way. A ticket is for one `GET`, for the session that
asked and only together with its cookie; one shown with another cookie is used up. The rights are looked at again then, and the file ends when the session does. Damage ends it without its end, so
that the browser calls the download failed, and `open-export` refuses it. `GET /activity` lists `exported` once it begins, with the computer and never with the folder. It takes the same places as a ZIP of the admin.

**Room for downloads.** What `/snapshots/{id}/file` and `/preview` have in memory is limited to 75 MiB in all, 50 MiB for all members
together and 25 MiB for one person: room for 6 downloads of large files by one person at the same time, and for many more of small ones. A
request waits up to 3 seconds for room, then it is 503 `busy` with `Retry-After`. The room comes back once the client has taken
the last byte or is gone. Of the answers that read file lists (`/entries`, `/search`, `/changes`, `/devices/{id}/search`,
`/devices/{id}/versions`, `/jobs/{id}/large`) 4 are made at a time, 3 for members and 2 for one person; others wait up to 20 seconds, then 503 `busy`.

**Asking before a download.** `HEAD` on `/snapshots/{id}/file`, `/zip`, `/image/file` and `/image/zip` answers what `GET` would,
with the same checks, status and headers, and no body: the code of an error is in `x-error-code`. It reads the beginning, so damage
there is told, but it takes none of the places for longer than that, 503 `busy` with `Retry-After` when all are taken, and is no download in the activity.
Out of an image it shares the one place of `/image/entries` and may wait for it. A place can be gone again when the `GET` comes.

**Members.** `POST /login` takes `SignInRequest`. The session says who is signed in (`SessionInfo.role`, `name`). Every route
is closed to members with 403 `admin_only`, before anything of the request is looked at, unless it is opened here:
`/logout`, `/tickets`, `/password`, `/second-factor` and `/passkeys` with all below them, `GET /overview`, `GET /devices`, `GET /jobs`, `GET /runs`,
`GET /runs/{id}`, `GET /snapshots/{id}/entries`, `/search`, `/file`, `/changes`, `/preview` and `/zip`,
`POST /snapshots/{id}/restore`, `GET /devices/{id}/search`, `GET /devices/{id}/versions`, `GET /restores`,
`GET /restores/{id}`, `GET /commands/{id}` and `POST /commands/{id}/cancel`. A device that is not given to the member, and all that belongs to it,
is 404 like one that does not exist, and no count, size, name or hint of it is in any answer. In `Overview` only `snapshots`, `source_bytes`,
`waiting`, `running`, `latest` and `history` of their devices are filled in. Of jobs they do not see the names of programs. Restores and commands are only those they
ordered themselves. A member restores to the original place of the device the backup is from, or with `keep` or `keep_both` into a folder of the same device in or below a
path of one of its jobs with files, but not into one of the system or its programs (`C:/Windows`, `C:/Program Files`, `/etc`, `/usr`, `/var` and the like), else 422 `target`, also for another device given to them; the order says `no_links`, and a device whose
agent does not know that is 409 `unsupported`. Their rights are looked at again when the device takes the order: one that has lost them is `cancelled`.
`GET /runs` with a `device_id` or `job_id` of others is an empty list, as with one that does not exist. The same order counts once for each person, and
a member has at most 10 open for a device, then 409 `too_many_restores`, and gives at most 30 new ones in an hour for all devices, also those withdrawn since, then 429
`too_many_restores` with `Retry-After`. A download, a preview and a ZIP end before the next piece once the session
or the device is gone, so at most the few pieces read ahead still come.

**Lock period.** While it is on, no backup is deleted before it is so many days old: by hand it is 409
`locked`, a job or device with one cannot be deleted, 409 `locked`, both with `until`, `POST /snapshots/delete` names it as refused with the reason `locked`, and no rule, limit or move takes one. `Run.locked_until`
says until when. A longer period is in force at once, for backups that are there too. A shorter one, or none, comes into force once the present
one has passed since it was asked for; asking for the present one or a longer one ends that. Since a longer one cannot be taken back
before its time, a session alone is not enough for it: `LockRequest` then needs `password` and, with the second factor on, `code`. A
password that comes with a shorter or the same period is not looked at. The days are counted by a clock
of their own that never goes faster than time passes while the server runs, and counts at most one day for the time it was off, so neither a wrong clock nor
a jump of it lets a backup go early. It does not guard against somebody with access to the disk or the database.
The event `lock_lowering` tells that a shorter period was asked for, and that it is in force or withdrawn; `lock_raised` that
the period was made longer or turned on; `clock_jumped` that the clock of the server jumped by more than a day while it ran.

**Asking for the password again.** <a id="asking-for-the-password-again"></a>`PUT /copy`, `PUT /notices`, `POST /notices/test`, `PUT /jobs/{id}`, `POST /members`,
`PUT /members/{id}` and `PUT /members/{id}/locked` take the fields `password` and `code` beside their own. The first request goes without them. When it would
take protection away, let somebody in or have the server talk to an address it was not told of with the password, the answer is 403 `wrong_password` and nothing is changed: then ask for the password, and
for the code when 401 `code_needed` comes, and send the same again with both. What is wrong with the settings themselves is told
first. A request that needs neither ignores them. `POST /members/{id}/invite` and `POST /members/{id}/second-factor/disable`
always need them. They are needed for:

| Route | When |
| --- | --- |
| `PUT /jobs/{id}` | its rule for old backups keeps fewer than before |
| `PUT /members/{id}/locked` | `locked` is `false` and the member is locked |
| `POST /members` | always |
| `PUT /members/{id}` | there is a device more than before |
| `PUT /copy` | another number of days than before (30 before the first time), also a larger one: it cannot be taken back until they have passed. A first place, and any change of it, also only its keys |
| `PUT /notices` | a channel comes, goes or changes; one of the events that [every channel is told of when they are turned off](#the-last-word) goes, also without a channel; or, while there is a channel, another event or the weekly report goes or `overdue_days` grows |
| `POST /notices/test` | a channel is not among the saved ones; trying those is free |

Answers: 403 `wrong_password`, 401 `code_needed` and `code`, 429 `too_many_attempts` and `code_paused`.

**What the admin is told of access.** `password_known`: somebody showed the right password and then five wrong codes, told once a day
at most; `member_name` is the member or `admin`. `member_added`: a member was added or invited again. `backups_deleted`: backups,
a job or a computer were deleted in the web interface, with `device_name` or `job_name`. `copy_weakened`: the second copy got
another place or none, or keeps what was deleted for fewer days. `backups_weakened`: with `job_name`, a job keeps fewer backups, backs up
less or much more rarely than before, lost or changed a program that runs with it, or was turned off; with `device_name`, the access of a computer was ended. `passkey_added`: somebody made a passkey; `member_name` is the member or `admin`. `member_access`: a member was unlocked, or the admin removed
their second factor; `member_name` is the member. `device_added`: a computer was connected, with `device_name`. `share_created`: a link to a file or folder was made, with `device_name` and never what it is for. `trials_off`: `PUT /trials` turned
the regular restore tests off. They have no end, are told within a minute, and the same
several times in one minute is told once. Settings saved before there were these events have all of them turned on.
`GET /activity` also lists `code_missing` (`role` and `member` are the person whose password it was, `count` the wrong codes, none when no code came at all
within ten minutes), `copy_changed`, `copy_weakened`, `retention_shortened`, `job_narrowed` (a folder gone from the job, an exclude more, another image file, a program gone or another one, or, while the job stays on, no schedule any more, a longest wait between two planned backups at least twice as long, or no backup any more when its drive is there, another drive, or at least twice as many hours; the program is not named), `job_off`, `device_paused`, `quota_set`, `check_changed`,
`alarm_dismissed` (also of a silent gap), `drill_done`, `backup_released`, `device_invited`, `device_added` (the computer, as `about`), `trials_off`, `trials_changed` (other days, or on again) and
`retention_resumed`.

**The last word to a channel.** <a id="the-last-word"></a>Nobody makes the server silent without a word. A channel that `PUT /notices` takes out or changes, also only its
password, still gets the event `notices_changed` with its old settings, and before it what waits for it about the lock period, rescue codes and access. When
`lock_lowering`, `lock_raised`, `rescue_code`, `rescue_used`, `password_known`, `member_added`, `backups_deleted`, `copy_weakened`, `backups_weakened`, `member_access`, `device_added`, `passkey_added`, `share_created` or `trials_off` is turned off, every channel gets `notices_changed`. It cannot be chosen: in `events` it is 422 `notices`.
Such a channel is kept sealed until that is sent, or for 3 days when it takes nothing; other notices that wait for it go. At most 20 are
kept: a `PUT /notices` that would add one more is 429 `notices_waiting` and changes nothing, until one of them has its notice or is given up.
At most 8 channels are sent to at the same time, those of the settings first. `GET /activity` lists
every change of the settings as `notices_changed`.

**Second factor.** The admin and every member have one of their own. While it is on, `POST /login`, `/password`, `/recovery-key` and `/second-factor/disable` take the optional
field `code`: from the app, or a recovery code. What asks for the password again is done only while password, second factor and session are still the ones it was shown for, else 403 `wrong_password`. `POST /second-factor/disable` of the admin ends every rescue code and every boot stick. `POST /second-factor/confirm` ends every other session of that person, and with the admin's every open invite for a device or a member, every rescue code and every boot stick.
`POST /login` answers 401 `code_needed` when the password is right and the code is missing: that
neither clears the count of wrong attempts nor gives the browser its cookie. Wrong codes, 401 `code`, count like wrong
passwords, and only a right one clears the count, never the password alone. Behind a right password they are also counted for each person, whatever address
they come from, and across restarts: from the fifth wrong code of the app on, the next one is looked at only after a minute, then two, up to an
hour, else 429 `code_paused` with `Retry-After`; a day without a wrong one ends the count. Browsers the person signed in with before have a count of their own, and a recovery code is never held up. A code works once, a recovery code too.

<a id="passkeys"></a>**Passkeys** (WebAuthn, level 3). The admin and every member have up to 10 of their own. One stands for password and code at the sign-in, because the authenticator has to check the person itself; everything
that asks for the password again still asks for the password. They work only under the host name of `HANGAR_BACKUP_PUBLIC_URL`, with `https` (or `http` for `localhost`), never with an IP address: `Passkeys.host` is
`null` otherwise. The address is never taken from a request. The browser is to ask for a discoverable credential (`residentKey: required`), for `userVerification: required`, for no attestation, and for the algorithms -7 (ES256), -8 (Ed25519) and -257 (RS256 with 2048 to 4096 bits).
The server checks the type, the challenge, the origin to the letter, that nothing was embedded in a page of another origin, the hash of the host, that the person was there and was verified, the backup bits (whether it may be kept in more than one place is settled when it is made), the counter and the signature.
A challenge has 256 random bits, holds for 5 minutes, counts once whatever comes of it, and is either for making one, and then for the session that began, or for signing in. A restart of the server forgets them all.
A sign-in that fails is 403 `passkey` with the same words for every reason, also for one nobody has, for a member that is locked, and without a hint at the address. It counts like a wrong password.
A counter that did not go up, although one of both is not zero, is refused, because the passkey may have been copied, and the activity lists it as `sign_in_failed` like the others.
A new password, turning the second factor on, a new invite, `reset-password` and removing a member delete the passkeys of the person. Removing one needs the session alone and leaves the sessions open that it began. `GET /activity` lists `passkey_added` and `passkey_removed`;
the notice `passkey_added` tells the admin of a new one, with `member_name` as above.

**Check of the store.** Reads every list and chunk the backups name, at most half of the time, and less than a twentieth
while a backup or restore runs. It goes on after a restart. What is damaged or gone comes back from the second copy if that
has it whole, and is asked for again when a device backs it up. The first one is due when the oldest backup is
`every_days` old.

**Second copy.** The files of the store under the same paths: `chunks/`, `pages/`, `manifests/`, and the marker
`hangar-backup-copy.json` with `format`, `key_id`, `copy_id`, `server_id` and `round_id`, no secret in it. `server_id` is
drawn at random for each database, `round_id` anew at the beginning of each round, so a cloned server or an older
database does not know the one that is there. Of a backup the chunks go first, then its
lists, then its manifest. In a place without the marker, or with that of another key, another
`server_id` or an unknown `round_id`, nothing is written or deleted: `error` is `not_prepared` or `foreign`. The marker is read again before each
manifest and every 64 other files, so a server whose copy was taken over stops with `foreign`. What was
deleted here goes there after `keep_deleted_days`, manifests first, and only once everything still needed is known.
If the manifest of a deleted backup is missing there, the round deletes nothing and stops with `failed`; once no round found
it for a day of the running server, it counts as lost and the cleaning goes on. A
failure is tried again after 1 minute, then twice as long each time, 15 minutes at most; once a day the place is
looked at, once a week it is listed whole and what is missing is copied again. S3: Signature Version 4, the bucket in the path,
no redirects, and a list of more than 15 million names (32 bytes of memory each) or 50,000 pages counts as a failure. A folder is never followed
through a link: when `chunks`, `pages`, `manifests` or a folder in them is one, or the place lies in the server's own
folders, `error` is `failed` and nothing is written, deleted or read there.

**Alarm.** Each new backup of files is compared with the one before it and with an older one: the newest that is at least 7
days older, or else the oldest there is, but none from before the last alarm of the job. At least 100 files and 40 percent of
those in the earlier backup, changed or deleted, raise it; new files do not count. In a small job 10 files that are gone and 80 percent of it are enough, less those that are new. Retention keeps the older one, and one more
that takes its place later. An earlier backup whose list is damaged is replaced by the next readable one; when the disk does
not read, the comparison is tried again after 1 minute, then twice as long each time, an hour at most, and retention of the job
rests until then. Only a backup whose own list is damaged, or one without a readable earlier one, is done without an alarm.

**Trials.** Once in `every_days` each job with a backup of files gives a few of them back on its device, which compares and
deletes them: at most 5 files and 200 MiB drawn from the whole list, or the smallest one when all are
larger, up to 1 GiB. Files with more than 100 names in their path or one over 800 bytes are passed over, and of a longer list
at most 200 pages are looked at; when no other file with content is among them, the trial could not be made
(`failed` 0 with a `message`).

The key of a device alone gets nothing in plain with it. The order names up to 15 files. For each the agent reads its
original, which must have the size in the backup, and sends HMAC-SHA-256 with the random number as the key over
`hangar-backup file proof 1\n`, the length of the path (8 bytes, big endian), the path, the size (8 bytes, big endian)
and the content. The server computes the same from what it stored: `proven` opens this file for the trial, with the `ticket` beside it, `refused` is
final for the order, whatever is sent later, `checking` asks for the same request again while a large file is being read.
`enough` ends it. The `ticket` is random, 64 hex digits, one for each file, and comes only as the answer to the right
proof, also when it is sent again: to a wrong one for a file that is proven already the answer is `refused`. The files are read
with the header `hangar-backup-read-tickets`, their tickets with a comma between them. So whoever has only the key of the device
cannot read along what the device has shown. It is one value for the whole file, so nobody learns which part was wrong, and the ids of the chunks do not
help. A file that is gone, locked, only in the cloud or changed since is passed over. A damaged chunk the server meets
here makes the trial fail (`failed`, reason `backup_damaged`). When no file is proven nothing was tried: `failed` 0 with
the reason `trial_unproven`, whatever the device says. If that lasts, look at the computer: it is also what a program
leaves that encrypts files for ransom. A job with `on_connect` is tried within 3 hours after its backup, while the
drive is there.

One begins after the
other, at most two at once and spread over the days, while the device is there and has no backup and no other order. It holds the
backup like a restore, but is none in `GET /restores`. A device that says nothing for a day did not fail; that is
noted with the reason `trial_unanswered`, and it is asked again. A trial ends 24 hours after its order, also when the device goes on saying that it is at it. `trial_failed` is told at once when a file did not come back, or when the list of the backup is damaged.
When the device answers that it could not try (no room, busy), or the server cannot read the list just now, the result has
`failed` 0 and a `message`. It is tried again the next day, and only the third such day is told, with the same event and a
text that says the backup could not be checked; trials by hand count at most once a day. This holds for all that could not be tried: not
able, no answer, nothing proven. A good trial in between does not begin the count anew; 30 days without another one do, or
twice `every_days` when that is longer, and so does a good trial once it was told.

**Silent gaps.** <a id="silent-gaps"></a>Backups that succeed and yet lack something. The server finds them while it compares a new backup with the
one before it, only for jobs with files, and they hold nothing back. `folder_empty`: a path of the job had at least 10 files in the backup before
and has none now. A path that is missing altogether is a gap of the backup and told as one. `nothing_new`: at least 10 backups in a row over 21 days had no new or
changed file, although at least half of those of the 60 days before had one, and at least 5 are known. A time of more than 3 days between two backups counts as 3 days, so a pause is none. Its `at` is the start of the first backup without anything new.
Backups from before the settings of the job were last changed do not count, nor do those made before the server knew these warnings.
A warning ends by itself with the first file that is there again, or that is new or changed; a dismissed one stays silent until then. The events have the same names.

**The emergency drill.** <a id="the-emergency-drill"></a>Five steps: `key`, `copy`, `restore`, `stick`, `sheet`. `copy` is done when the second copy
held everything within the last 30 days and has no error, `restore` when a trial restore went well or a restore succeeded within that time. Every step but `key` may be `skipped`; it is in `done` then and in `skipped` too.
With the fifth one the drill is finished, `last_at` is set and `done` is empty again. A step counts for 30 days. The next one is due
`every_days` after that, or after the server was set up, updated to this or the reminder was turned on, whichever is latest. `drill_due` tells it.

**A newer version.** <a id="a-newer-version"></a>Off until the admin turns it on. Then the server asks
`https://api.github.com/repos/feoren/hangar-backup/releases/latest` at most once in 24 hours, also when that fails or it is turned off and on. A question that was
broken off before its answer, because the server stopped, is asked again after 15 minutes at the earliest. `checked_at` is of the last look that ended, with an answer
or an error (`failed`): `looks` without it means that the first answer is still to come. The request says nothing of this
server, not even its version, but GitHub sees its address. Only numbers are read, no text from there is shown:
`newer` is the N.N.N of the tag, for the address and the command, and `build` the build number, only when the title of the release is `N.N.N-BUILD` of the same N.N.N, with or
without the name of the product before it. A version is shown as `N.N.N-BUILD`, or as `N.N.N` without `build`. `server_update` is told once for each
newer version and has no end. The server never updates itself (ADR 0009).

**Overdue.** `backup_overdue` is told once the last good backup is older than `overdue_days`, or than the longest time between
two planned backups of the job and one day more, whichever is longer: with 5 days a nightly job after 5 days, a weekly one
after 8. The notice names the days that count for the job. A changed schedule starts the count anew. A job without a schedule, or one that is switched off, is never overdue.

**Repeated notices.** The beginning of the same trouble of the same job is told at most every 6 hours, its end at once. One
that is held back is told after that time if it is still so. `mass_change`, `store_damaged`, `lock_lowering`, `lock_raised`, `rescue_code`, `rescue_used` and `clock_jumped` are always told, also
a new alarm while an earlier one of the same job is still open or was just dismissed. A mail that at least one recipient gets
counts as sent; the test still names those the mail server refused.

**Webhook.** `WebhookNotice` as JSON with `POST`; any status 200 to 299 counts as taken, others are tried again for 3
days. `over` says that the trouble ended, `trial` that it is one from `POST /notices/test`. In
`text`, `&`, `<` and `>` are written as `&amp;`, `&lt;` and `&gt;`, as Slack and Mattermost want it, and `@`, `[` and `]`
are followed by a space without width (U+200B), so neither makes a call or a link of them; `title`,
`device_name` and `job_name` are raw. A webhook of Discord (`https://discord.com/api/webhooks/...`) refuses this form, so it gets
one `embeds` entry with title and text instead, without mentions; with `/slack` at its end it gets the form above.

Search measured on the server's code in a release build (`server/tests/search.rs`, `cargo test -p hangar-backup-server --release --test search -- --ignored --nocapture`,
entries of about 100 characters of path and 3 chunks each, 2000 to a page, Windows, one answer reads pages one after the other):
200,000 entries on 105 pages: 100 hits at the start of the list 20 ms, a whole list without a hit 370 ms in 3 answers;
1,000,000 entries on 522 pages: 19 ms and 1.7 s in 11 answers of about 160 ms each. A debug build is several times slower. The cost grows with the
number of pages read, which is why an answer stops after 50, and at most 3 searches read the list at the same time, the others wait: the time of one answer stays below a fifth of a second, and the
interface can show hits while it reads on. Nothing is held in memory between two answers.

**Reasons.** A run, a warning and a failed order carry `reason` beside the English `message`: a `code` of
`reason.rs` in the protocol crate and a `detail`. The web interface has a sentence for each code and shows the message
for one it does not know. The agent sends them only to a server whose `config` says `takes_reasons`. The server drops
a `reason` that does not look like one. A run in which every file was backed up and only the program after it failed is
`warnings` with `files_skipped` 0, like one in which a file changed while it was read: it is no backup with gaps, and
its notice says so in other words. It counts as `succeeded` in the statistics. The server raises `files_skipped` to the
number of warnings that mean a gap: every one with a `reason` other than `file_changed`, `hooks_unusable` and those that
begin with `hook_after_`. A run the device did not end itself has one of `silent`, `server_stopped` and `agent_stopped`.

**What retention keeps.** The rule of a job is applied to three groups, and what it keeps of any of them stays: all
backups; those with files enough, which ended without a warning or have at least half as many files as the largest one;
and the same among those with every path of the job, measured only by each other. So neither nearly empty backups nor
those without a drive push out the last good ones, and what stays is bounded: about three times what the rule says,
beside the newest full ones and, with `keep_last`, those younger than two weeks. A path of the job was missing when a
warning has the `reason` `drive_missing`, `drive_moved`, `drive_removed`, `path_missing` or `path_empty`, or when one
that means a gap is about the path itself and not about something in it.

**A drive is connected.** A job with `on_connect` backs up with the trigger `connected` once the drive with that `volume`
is there, at most once within `every_hours` of its last good backup, also when the agent was started while the drive
was there already. Limits of the device put it off like a schedule. With another letter than in the paths of the job
no backup begins; the run fails with `drive_moved`. Such a job is overdue only by what its schedules say; without any it never is.

**Pause.** `PauseRequest.minutes` counts from the request; the server ends the pause by its clock and raises the
revision at both ends. While it lasts neither a schedule nor a drive starts a backup, a trial waits, and `POST
/jobs/{id}/run` gives 409 `paused`, like `POST /jobs/{id}/trial`. An order for a backup or a trial from before waits,
and after 24 hours ends: that for a backup as failed with the reason `paused`, the trial without a result. A restore is
never held up. A running backup is held between two parts and says so with `Progress.held` (`Run.held`), for at most 2
hours; then, and at once for a job with a program before the backup, it ends as failed with the reason `paused`, which
is no `backup_failed`, and is made after the pause. Such a run has `postponed` in every list (`Run`, `PastRun`), and
`DayFigures` does not count it as failed. What was missed is made up for once. A change at the computer and
one in the web interface: the later one counts. `backup_overdue` goes on counting and its text names the pause. Every
answer under `/agent/v1` has a `Date` header, by which the agent knows the clock of the server.

**Limit of a computer.** `Quota.used_bytes` is what the chunks of its backups take on the disk; what two computers share
counts for both. Each chunk counts for at least 4 KiB, since no file takes less. Before 0.2.0 it was only its bytes, so the
number of a computer with very many tiny files can grow with the first measurement after the update. It is measured in the background when the backups of the computer changed, less often the longer that
takes, at the latest after 6 hours. An older measurement still counts while all backups it saw are there; once one of
them is deleted, backups may begin until it is measured anew. At or above the limit `POST /agent/v1/runs` gives 409
`quota` and leaves one failed run with the reason `quota`, for the schedule once per time it names: another one by
itself follows after half the shortest time between two of them at the earliest (12 hours without a schedule). What running and broken backups
send counts as well until it is measured, also what a broken one sent and one that still runs has asked for since. A backup that goes beyond the limit by more than 5 % is ended there: 409
`quota` for the chunk or page, reason `quota_reached`. It keeps no list that a later run could go on with, and the next sweep
takes what it sent, so it holds no room for days. `quota_near` is told from 80 % on, and again only after it was below 75 %; settings
saved before there was such an event do not have it until the admin turns it on. Nothing is ever deleted for
it.

**Weekly report.** `NoticeSettings.weekly`: per computer the backups of the last 7 days that were good, had gaps or
failed, the last good one and what is overdue, then the store, its growth, its check and the second copy; no names of
files. Sent once a week, also across restarts; made up for when the server was off for up to 2 days. A new day or hour
holds from then on, and never gives two reports within half a week. `weekday` 1 to 7, `hour` 0 to 23, `offset_minutes`
at most 14 hours either way, else 422 `notices`, like `weekly` in `events`. The webhook gets it with the event `weekly`,
ntfy at most 3900 bytes and Discord at most 3000: computers that do not fit are only counted, those with trouble come first.

**Update of an agent.** `Device.update` is there when `/downloads` has a newer program for the `target` the poll names
and its `<name>.sig` (`SignedProgram`) beside it, name, size and SHA-256 fit, and the agent reports `update`. A version
is newer when its numbers are, compared from the left, a build behind `-` last (`0.2.0-1` after `0.2.0`); with anything
else in it nobody knows, and nothing is offered. Neither is a program the server cannot read: `GET /devices` leaves
`update` out then, and only `POST /devices/{id}/update` fails. An order no poll handed out yet gives way to one for another version.
From then on it stays open and goes out again with each poll that does not list it as `working`, also to the new agent,
whose `done` ends it; without a sign of the agent it fails after 24 hours. The agent alone decides: it checks the
Ed25519 signature with the public key it was built with, name, version (never the same or an older one), size and
SHA-256, waits until no backup, restore or owed program is left, and takes the old program back when the new one does
not reach the server. An agent built without a key does not report `update`, nor does one that is not an installed
service. The signature file has the version as `X.Y.Z`; `update_agent` carries the same. `failed` has the reason
`update_unsigned` or `update_failed` before the change, and `update_taken_back` from the old agent after it came back.
