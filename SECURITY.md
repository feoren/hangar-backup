# Security Policy

Hangar Backup will hold copies of everything on your computers, so security reports are taken
seriously, also before the first release.

## Reporting a vulnerability

Please **do not open a public issue.** Use GitHub's
[private vulnerability reporting](../../security/advisories/new) with the version, the operating
system, steps to reproduce and the impact you expect. You will get a first answer within a week.

Only the latest release receives security fixes.

## What the design promises

- Backups are encrypted on the way and on the server's disk. A stolen backup disk is useless
  without the key, which lives in a volume of its own.
- The server holds that key: its admin, and anyone who takes over the running server, can read
  the backups.
- A device reaches only its own jobs and backups, and cannot delete any. Nor can it make the
  server's retention delete them: that goes by the files the server counted itself, a snapshot
  without files pushes none with files out, and `keep_last` keeps everything younger than 14 days
  however often a device runs. After that the job's own rule applies, also to a device that was
  taken over and keeps backing up.
- The admin can write files to every connected device through a restore.

Reports that break one of the first three promises are in scope, as are ways around the sign-in
and paths that leave the chosen restore folder.
