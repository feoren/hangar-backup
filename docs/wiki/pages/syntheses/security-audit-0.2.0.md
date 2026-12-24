---
title: Security audit of 0.2.0
type: synthesis
tags: [security, audit, store, server, agent, release]
sources: []
created: 2026-12-25
updated: 2026-12-25
---

# Security audit of 0.2.0

Reviews of the code by several independent reviewers, reviews of the fixes, and an attack on a running
server with invented data. All before the release. It is no proof that nothing is left, and nobody
from outside the project has looked at it. What stays open is in `SECURITY.md`.

## What was found and what it teaches
- **Sweeping beside running backups can lose data.** For a few hours the sweep read the pages first and
  the list of computers later. A computer removed in between shifted the comparison, and the data of
  every later computer counted as unused. Lesson: two lists read at different times never decide
  together what is deleted; what is left over ends the sweep without deleting. A random test that mixes
  runs, deletions and sweeps and then reads every backup back stays in the suite.
- **A trial restore gave out plain text to whoever held a computer's key.** Now the agent first proves
  that it has the file (a keyed hash over the whole content), and only what is proven is given out.
- **A session is not a password.** A stolen session of the admin could weaken retention, second copy,
  notices and second factors. Everything that takes protection away or gives access asks again.
- **Limits count what is on the disk**, not what a finished backup names.
- **Leaving things out silently is a loss.** Keeping the agent's own files out of backups first left out
  files of others that lay in the same folder. Only known names are left out now.
- **A release needs its key.** Without the key for updates the release now stops instead of publishing
  agents that can never be updated.

## Attack on the running server (2026-12-24)
About 100,000 requests as a stranger, a member, with a computer's key and with a session of the admin; 22
hard stops of the server in the middle of backups. No answer 500, no foreign data, no half backup
counted as complete, restored files equal. Memory at 60 slow downloads: 90 MB at most. Not attacked
there: images of disks, the rescue code, an S3 target.

See also: [[0001-foundation]], [[0005-disk-image]], [[0008-waking-and-self-update]].
