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
| ✓ `GET /poll?revision=&agent_version=` | `PollResponse`, held open for up to 25 s; has no jobs and commands yet |
| `POST /commands/{id}/result` | `CommandResult` |
| `POST /runs` | `StartRun`, `StartedRun`; 409 while the job already runs |
| `POST /chunks/missing` | `ChunkQuery`, `MissingChunks` |
| `PUT /chunks/{id}?run_id=` | plain chunk bytes; the server checks the id |
| `POST /runs/{id}/entries` | `EntryPage` |
| `POST /runs/{id}/progress` | `Progress`, `ProgressResponse` |
| `POST /runs/{id}/finish` | `FinishRun`; 422 when a chunk or page is missing |
| `GET /snapshots/{id}/entries?page=` | `EntryPageResponse` |
| `GET /chunks/{id}?snapshot_id=` | plain chunk bytes, only of a snapshot the device may restore |

A run without progress for 10 minutes counts as failed. A restore to another device gives that
device access to the one snapshot for as long as the order is open.

## Web interface, `/api/v1`

Session cookie; every request that changes something also needs the header `x-hangar-backup: 1`,
which another website cannot send. Without a session the answer is 401. A session ends 24 hours
after its last use and 30 days after signing in.

| Route | Body, answer |
| --- | --- |
| ✓ `GET /health` | version and protocol, no sign-in |
| ✓ `GET /session` | `SessionInfo`, no sign-in |
| ✓ `POST /setup`, `POST /login`, `POST /logout` | `SetupRequest`, `PasswordRequest`, none |
| ✓ `POST /password` | `PasswordChange`; ends other sessions and open invites |
| ✓ `POST /recovery-key`, `POST /recovery-key/saved` | `PasswordRequest`, `RecoveryKey`; none |
| `GET /overview` | `Overview` |
| ✓ `GET /devices`, `PATCH /devices/{id}`, `DELETE /devices/{id}` | `Device`; `DeviceName`; with its backups |
| ✓ `POST /enrollments` | `Enrollment`, valid for one hour; 409 without an https:// address |
| `GET /devices/{id}/browse?path=` | `BrowseResponse`; 504 when the device does not answer |
| `GET /jobs`, `POST /devices/{id}/jobs` | `Job`, `JobSettings` |
| `PUT /jobs/{id}`, `DELETE /jobs/{id}` | `JobSettings`; with its backups |
| `POST /jobs/{id}/run` | `{ "kind": BackupKind }`, `CommandStatus` |
| `GET /runs?device_id=&job_id=&before=&limit=` | `Run`, newest first |
| `GET /runs/{id}`, `POST /runs/{id}/cancel` | `RunDetails` |
| `GET /snapshots/{id}/entries?path=` | `SnapshotEntry`, one folder |
| `GET /snapshots/{id}/file?path=` | the file as a download |
| `POST /snapshots/{id}/restore` | `RestoreRequest`, `CommandStatus` |
| `DELETE /snapshots/{id}` | 409 while it is being restored |
| `GET /commands/{id}` | `CommandStatus` |
