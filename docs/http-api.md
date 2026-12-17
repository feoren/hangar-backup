# HTTP API

Version 1. Built so far: everything marked with ✓. Types:
[`crates/hangar-backup-protocol`](../crates/hangar-backup-protocol/src). Bodies are JSON unless noted;
an error carries `ErrorBody` with a stable `code`. Requests without a body of their own may send
none. No answer may be cached.

The server speaks TLS 1.3 with a certificate it makes itself. `HANGAR_BACKUP_TLS=off` turns that
off behind a reverse proxy; the last address in `X-Forwarded-For` then counts as the client.

Setting up, signing in, every other question for the password and enrolling share a limit: after
10 wrong attempts from one address (IPv6: one /64), or 200 from everywhere, within 10 minutes the
answer is 429 with `Retry-After`. Only the right password or setup code clears an address.

One address may hold 256 connections, and a client that takes nothing of its answer for 30 seconds
is cut off.

## Agent, `/agent/v1`

`Authorization: Bearer <device token>` and `hangar-backup-protocol: 1` on every request; `enroll`
needs no token. Another version gets 426, an unknown token 401. A device reaches only its own jobs, runs and snapshots.

| Route | Body, answer |
| --- | --- |
| ✓ `POST /enroll` | `EnrollRequest`, `EnrollResponse`; 403 when the invite is wrong, used or older than an hour |
| ✓ `GET /poll?revision=&agent_version=&working=` | `PollResponse`, held open for up to 25 s; a new poll ends the device's earlier one. `working` lists the commands the agent is busy with, separated by commas: they are not handed out again and stay open |
| ✓ `POST /commands/{id}/result` | `CommandResult`; the first one counts, 422 `answer` when it is not one to this command. `done` to a backup says that it begins now: 409 `over` when the order was withdrawn, and the backup must not begin |
| ✓ `GET /commands/{id}/entries?page=` | `EntryPageResponse`: what an open restore needs of the file list, from this page on; 410 when the page is damaged |
| ✓ `GET /commands/{id}/chunks/{chunk}?page=` | plain chunk bytes, only of a file the restore needs on this page; 410 when they are damaged or gone |
| ✓ `POST /runs` | `StartRun`, `StartedRun` with what the run builds upon: the last snapshot of the job, for a differential one the last full one; without any it is a full run. A kind the job's method does not allow becomes the one it does. A run of the job that is still running has died with an earlier agent and fails. 409 `cancelled` when `after` names a run the admin wanted to end |
| ✓ `POST /chunks/missing` | `ChunkQuery`, `MissingChunks`: what this device never sent or what is gone; a full run also has the known ones read again and asks for damaged ones |
| ✓ `PUT /chunks/{id}?run_id=` | plain chunk bytes; the server checks the id; 507 when the disk has less than 1 GiB left |
| ✓ `POST /runs/{id}/entries` | `EntryPage`; 422 when it names a chunk this device has not sent, or with another length, or when the list is out of order: sorted as in `compare_paths`, nothing twice, nothing below a file or link, nothing outside the job's paths, every folder before what is in it except above those paths, pages one after the other |
| ✓ `POST /runs/{id}/progress` | `Progress`, `ProgressResponse` |
| ✓ `POST /runs/{id}/finish` | `FinishRun`; 422 when a page is missing; the same end again is fine |
| ✓ `GET /runs/{id}/earlier/{run}?page=` | `EntryPageResponse`: the files of this page that the run may take over unread, from its `baseline` or the run it `resumes`; nothing from a damaged page, and no file that lacks a chunk |

Requests for another device's run get 409 like those for a run that has ended. Bodies of chunks,
pages, ends and results need a `Content-Length`. Of these and of the answers to a restore or from `earlier` the
server holds 32 at a time, 8 per device, and works on 4, 2 per device; more wait. They have 10 minutes, every other request has one. Of warnings
and messages the server keeps 1000 characters, and only the message when the disk is full.

A run without progress for 10 minutes counts as failed, and so does one the server's end cut off. One
that goes on for 10 minutes after the admin cancelled it is ended as cancelled. What
it had listed is kept for 7 days or until the job's next snapshot: the next run of the same kind
`resumes` it, an ordered full one only when `after` says that it is another try of that order. An agent
whose line broke starts that run by itself.

The agent keeps the schedules of its jobs itself, by the clock of the device, and starts those runs
with the trigger `schedule`. The server looks every half minute for what `Retention` no longer keeps and deletes
it, so a lower number takes effect right after it was saved. The space comes back with a sweep, never
while a backup runs. With `keep_last` and `keep_days` a snapshot stays when one of them keeps it; the days count back
from the newest snapshot. After the server found its database older than the backups, or made anew,
`retention_held` is set and nothing is deleted this way until the admin has looked at the rules.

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
| ✓ `GET /downloads/{file}` | the program, `application/octet-stream` as an attachment, asked for again each time (`no-cache`); only the names `hangar-backup-agent-<os>-<arch>` and `hangar-backup-tray-<os>-<arch>` (`.exe` on Windows, no tray on Linux) of a file that lies in the folder itself, never a link, a folder or a path; 404 otherwise; 503 `busy` with `Retry-After` while 16 programs, installers included, are being sent |

## Web interface, `/api/v1`

Session cookie; every request that changes something also needs the header `x-hangar-backup: 1`,
which another website cannot send. Without a session the answer is 401. A session ends 24 hours
after its last use and 30 days after signing in.

| Route | Body, answer |
| --- | --- |
| ✓ `GET /health` | the protocol, no sign-in |
| ✓ `GET /session` | `SessionInfo`, no sign-in; the server's version only with one |
| ✓ `POST /setup`, `POST /login`, `POST /logout` | `SetupRequest`, `PasswordRequest`, none |
| ✓ `POST /password` | `PasswordChange`; ends other sessions and open invites |
| ✓ `POST /recovery-key`, `POST /recovery-key/saved` | `PasswordRequest`, `RecoveryKey`; none |
| ✓ `GET /overview` | `Overview`; what the store takes on the disk is measured in the background; `sweep_blocked` is set while the server cannot delete anything, with the damaged snapshot when deleting that one helps; `retention_held` while old backups stay until `POST /retention/resume` |
| ✓ `GET /statistics?days=&offset_minutes=` | `DayFigures` per day and device, at most 366 days; the days are those of a clock so many minutes ahead of UTC |
| ✓ `POST /retention/resume` | none; the admin has checked what each job keeps |
| ✓ `GET /devices`, `PATCH /devices/{id}`, `DELETE /devices/{id}` | `Device`; `DeviceName`; with its backups, 409 `restoring` while another device restores one |
| ✓ `POST /enrollments` | `Enrollment`, valid for one hour; 409 without an https:// address |
| ✓ `GET /downloads` | `Downloads`: the systems whose agent the server has, and the pin of its own certificate's public key for `curl --pinnedpubkey`; no pin with `HANGAR_BACKUP_TLS=off` |
| ✓ `POST /installers/{target}` | `InstallerRequest`, the Windows agent with the invite appended (ADR 0004) as `hangar-backup-setup.exe`; only checks that it is an invite, 422 `invite` otherwise; 404 for another system or one whose agent is missing; 503 `busy` as for `/downloads`. The invite stays out of the URL and every log |
| ✓ `POST /devices/{id}/browse` | `BrowseRequest`, `BrowseResponse`: at most 5000 entries, folders first, without `path` the drives or `/`; no `GET`, because the device does something; 409 `not_listed` when the device cannot list it, 504 `silent` when it does not answer within 20 seconds |
| ✓ `GET /jobs`, `POST /devices/{id}/jobs` | `Job`, `JobSettings` |
| ✓ `PUT /jobs/{id}`, `DELETE /jobs/{id}` | `JobSettings`, 409 `method` when that is another one; with its backups, 409 `restoring` while one is being restored |
| ✓ `POST /jobs/{id}/run` | `RunJobRequest`, `CommandStatus`; 409 while the job runs, 409 `method` for the kind it does not make; open until the backup begins, withdrawn after a day without the device |
| ✓ `GET /runs?device_id=&job_id=&before=&limit=` | `Run`, newest first |
| ✓ `GET /runs/{id}`, `POST /runs/{id}/cancel` | `RunDetails`; the device hears of it with its next progress |
| ✓ `GET /snapshots/{id}/entries?path=&after=` | `SnapshotFolder`, what lies directly in one folder; without `path` what the snapshot starts with; `next` is the `after` of the next question |
| ✓ `GET /snapshots/{id}/file?path=` | the file as a download; 410 when its backup is damaged. Damage found further on cuts the download off, so it is shorter than its `Content-Length` |
| ✓ `POST /snapshots/{id}/restore` | `RestoreRequest`, `CommandStatus`; 422 `paths` for more than 1000 or invalid ones, 422 `target` for a folder that is no path of the device; 409 `platform` for the original place on another platform, 409 `too_many_restores` with 50 open ones for the device |
| ✓ `DELETE /snapshots/{id}` | 409 `restoring` while it is being restored; the run stays in the history, the space comes back with the next sweep |
| ✓ `GET /restores` | `Restore`, the newest 20 that are open or were answered in the last 7 days, newest first |
| ✓ `GET /commands/{id}`, `POST /commands/{id}/cancel` | `CommandStatus`, kept for 7 days after the answer; withdraws the command, the device hears of it with its next request |
