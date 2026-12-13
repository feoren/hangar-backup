# HTTP API

Version 1, planned: the server answers only `GET /api/v1/health` so far. Types:
[`crates/hangar-backup-protocol`](../crates/hangar-backup-protocol/src). Bodies are JSON unless noted;
an error carries `ErrorBody` with a stable `code`.

## Agent, `/agent/v1`

`Authorization: Bearer <device token>` and `hangar-backup-protocol: 1` on every request; `enroll`
needs no token. A device reaches only its own jobs, runs and snapshots.

| Route | Body, answer |
| --- | --- |
| `POST /enroll` | `EnrollRequest`, `EnrollResponse` |
| `GET /poll?revision=&agent_version=` | `PollResponse`, held open for up to 25 s |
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
which another website cannot send.

| Route | Body, answer |
| --- | --- |
| `GET /health` | version and protocol, no sign-in |
| `GET /session` | `SessionInfo`, no sign-in |
| `POST /setup`, `POST /login`, `POST /logout` | `SetupRequest`, `PasswordRequest`, none |
| `POST /password` | old and new password; ends other sessions |
| `POST /recovery-key`, `POST /recovery-key/saved` | `PasswordRequest`, `RecoveryKey`; none |
| `GET /overview` | `Overview` |
| `GET /devices`, `PATCH /devices/{id}`, `DELETE /devices/{id}` | `Device`; name; with its backups |
| `POST /enrollments` | `Enrollment`, valid for one hour |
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
