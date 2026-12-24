# Security Policy

Hangar Backup holds copies of everything on your computers, so security reports are taken
seriously.

## Reporting a vulnerability

Please **do not open a public issue.** Use GitHub's
[private vulnerability reporting](../../security/advisories/new) with the version, the operating
system, steps to reproduce and the impact you expect. You will get a first answer within a week.

Only the latest release receives security fixes.

## What the design promises

- Backups are encrypted on the way and on the server's disk. A stolen backup disk is useless without
  the key, which lives in a volume of its own.
- A member sees and restores only the backups of the devices the admin gave to them, each only onto
  the device it is from, and there only to the original place or, without overwriting anything, into
  folders a job backs up, never into those of the system and its programs. The original place can be
  one of the system, when a job backs it up. A job can also have other folders whose files a program
  runs, such as that of a website: do not give such a device to somebody who may not write there.
  Locking or removing a member, or a new invite, ends their sessions at once. A restore the device
  has already begun goes on.
- Whole disk images can be opened and restored by the admin only. A member who is given a computer can
  read everything its file backups hold, including files that only the system can read on that
  computer.
- A member cannot fill the server's memory and cannot keep the admin from downloads. The limit: members
  can keep each other waiting. They have one ZIP of a folder at a time among them and a fixed room for
  files, so whoever loads slowly or very much holds up the other members for as long as that lasts. Only
  a download slower than 16 KiB a second is broken off: a time limit would also hit honest slow lines,
  and a ZIP cannot go on where it stopped.
- The server holds that key: its admin, and anyone who takes over the running server, can read the
  backups.
- A device reaches only its own jobs and backups, and cannot delete any. Nor can it make the
  server's retention delete them: that goes by the files the server counted itself, a snapshot
  without files pushes none with files out, and `keep_last` keeps everything younger than 14 days
  however often a device runs. After that the job's own rule applies, also to a device that was
  taken over and keeps backing up.
- The key of a device alone opens none of its backups: the server hands out files only on an order
  of the admin or of a member the device is given to. One exception is the trial restore, for which
  the device is given up to 5 random files of its own newest backup, once a week per job unless set
  otherwise. A trial finds damage, not a device that lies about the result.
- A member can write files to the devices given to them with the rights of the agent, also over
  newer versions in their original place. On Linux and macOS a folder that was there keeps its owner
  and permissions unless it belongs to the same user as in the backup. Give a device only to people
  who may change its files.
- A boot stick gets in with a rescue code, which the admin makes with the password and the second
  factor. It works once, within an hour, and opens a session that only reads, and only the images
  of the one computer. It lasts 24 hours from the last read of image data and 7 days at most; the
  stick ends it when it is through. The server keeps hashes of both, lists every use with its address
  and sends a notice of each code and of its use. The secret in the code has 80 random bits, so
  guessing it is hopeless; a right code is never held up by somebody who guesses. A new code, a new
  password, turning the second factor on or off, the web interface or deleting the computer ends the
  session at once. The limit: whoever has the code
  first, or the running stick, can read these images in full, with every file in them.
- The admin, and anyone who takes over the running server, can write files to every connected device
  through a restore, with the rights of the agent. That can be enough to run a program there. Only
  the agent's own folders are closed to restores.
- A session of the admin alone, without the password and the second factor, adds no member, lets no
  locked one in again, removes nobody's second factor and gives nobody more computers. It has no job
  keep fewer backups, changes neither the place nor the days of a second copy that is set up, and
  silences no channel of the notices and makes none of them hear later. The limit: it can read and
  restore the backups, delete those the lock period does not hold, and stop new ones: have a job back up
  less or nothing, turn it off, pause a computer, give it a small limit or end its access. The activity
  lists each of these changes, and a notice tells of deleted backups, of a job that backs up less or is
  off, and of an ended access; of a pause it tells once the backups of a planned job are overdue. The
  second copy keeps what was deleted for its days.
- While the lock period is on, nobody can delete a backup before its time through the web interface,
  the API or a rule, not even the admin. A shorter period waits until the present one has passed; a
  longer one holds at once and needs the password and the second factor again. A notice tells of
  both, and a channel that is taken out or changed first gets a last one that says so. The days do
  not go by the clock of the system. The limit: whoever has access to the disk, the database, the
  key or the container can delete everything, and so can whoever can restart the server again and
  again with a clock set forward, which gains up to a day each time. Against them only a second copy
  that this server cannot delete helps.

Reports that break one of these promises beyond the limits they name are in scope, as are ways around
the sign-in and paths that leave the chosen restore folder.

## What it expects of the host

Browsers send a cookie to every port of a host name. Run the web interface under a host name of its
own, not beside other web services on the same name: any of them receives the admin's session
cookie and could act as the admin
([self-hosting guide](docs/self-hosting.md#a-host-name-of-its-own)). The `__Host-` prefix of the
cookie keeps other hosts and unencrypted pages from setting it, but not other ports of the same
host name from reading, setting or replacing it; such reports are out of scope while the guide's advice is not followed.
