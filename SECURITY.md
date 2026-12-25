# Security Policy

Hangar Backup holds copies of everything on your computers, so security reports are taken
seriously.

## Reporting a vulnerability

Please **do not open a public issue.** Use GitHub's
[private vulnerability reporting](../../security/advisories/new) with the version, the operating
system, steps to reproduce and the impact you expect. You will get a first answer within a week.

Only the latest release receives security fixes. To hear of them, watch the repository (**Watch →
Custom → Releases** and **Security alerts**).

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
  of the admin or of a member the device is given to, or to a boot stick with a rescue code. For the
  trial restore, up to 5 random files of its own newest backup, the device first has to show for each
  that it still has the same content; a program that only has the key cannot, although it can read the
  names, sizes and chunk hashes of the device's own backups, which going on with a backup needs. Of a
  file so small or so plain that all its contents can be tried out, the hash tells the content. Nor
  can it read along what the real agent has shown: each file is read with a random ticket that comes
  only with the right proof. The limits: while a restore that was ordered is open, whoever has the
  key can read along what it hands out. A trial finds damage, not a device that lies about the
  result; one that cannot or does not answer is told after three such days.
- A device can fill the disk only up to its limit and a twentieth more, if the admin has set one, and
  cannot keep the server from clearing up with a backup that never ends. Each part it sends counts for
  at least 4 KiB, so many tiny ones do not get past the limit, and neither do backups that break off
  while another one goes on. Without a limit a device can fill the disk up to the last GiB.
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
- A link gives one file or one folder of one backup to whoever has it, without signing in, and tells
  nothing but its name and size, not where a folder was. Only the admin can make one. It holds for 30 days at most and for as
  many downloads as the admin set, also when many ask at once, and ends with its backup, when the
  admin takes it back, and with a new password of the admin, `reset-password` or turning on the
  second factor; a download that is running then breaks off. The secret in it has 256 random bits; it stands behind the `#`, which browsers do not send, and
  neither in the database, where a hash of it is, nor in the log. The activity lists links and their
  use, without the name of the file. A link can have a password: without it nothing of the file is told, the 20th
  wrong one ends the link, and the hash of it lies encrypted in the database. That also means that whoever
  has the link without the password can end it. Downloads through links have places and memory of their own, so
  strangers do not keep anybody out who is signed in. The limits: whoever the link is passed on to has
  the file as well, whoever has it can use its downloads up, a download that breaks off has counted, and many at once can keep each other
  waiting. A session of the admin alone can make a link, and it outlasts that session.
- A passkey signs in without password and code, because the device that holds it checks the person. It is
  good for the server's own name only, so a copied web page gets nothing it could use. Making one needs the
  password and the second factor, tells the admin in a notice, and a new password deletes all of that person,
  as does turning the second factor on: whoever knew only the password may have made one.
  It opens nothing that asks for the password again. The limit: whoever can unlock the device or the account
  its passkeys are kept in can sign in.
- An export is encrypted with a password of its own before it leaves the server, and one that was cut, damaged
  or changed does not open ([format](docs/export-format.md)). Only the admin can make one, a session is enough
  for it as for every download, and the activity lists it. The limits: whoever gets the file can guess at its
  password for as long as they like, and neither a new password nor the server can take it back.
- The admin, and anyone who takes over the running server, can write files to every connected device
  through a restore, with the rights of the agent. That can be enough to run a program there. Only
  the agent's own folders are closed to restores.
- A session of the admin alone, without the password and the second factor, adds no member, lets no
  locked one in again, removes nobody's second factor and gives nobody more computers. It has no job
  keep fewer backups, sets up no second copy and changes neither the place nor the days of one, and
  silences no channel of the notices, adds none and makes none of them hear later. So it has the server
  talk to no address of its choice, not even for a test message. The address of the monitoring service
  that hears when the server is down is set only in the environment of the server; it appears neither in
  the web interface nor in the log. It can have the server ask GitHub once a day for the newest version,
  an address nobody can change. The limit: it can read and
  restore the backups, delete those the lock period does not hold, and stop new ones: have a job back up
  less or nothing, much more rarely or without its program, turn it off, pause a computer, give it a
  small limit or end its access. It can also connect a new computer, turn off the regular restore tests
  and let the rules for old backups delete again after a rebuilt database. The activity lists each of
  these changes, and a notice tells of deleted backups, of a job that backs up less, much more rarely
  or without its program or is off, of an ended access, of a new computer and of restore tests that
  were turned off; of a pause it tells once the backups of a planned job are overdue. Much more rarely
  means that the longest wait between two planned backups is at least twice as long as before; a job
  thinned out in smaller steps stands in no notice. The second copy keeps what was deleted for its
  days.
- The limit of network shares: whoever may browse a computer or make a job for it can name a share
  such as `\\server\share`. The agent then signs in there as its computer, and a hostile machine in the
  same network could try to use that sign-in elsewhere. Block outgoing SMB (port 445) to addresses that
  hold no share of yours, and require SMB signing.
- While the lock period is on, nobody can delete a backup before its time through the web interface,
  the API or a rule, not even the admin. A shorter period waits until the present one has passed; a
  longer one holds at once and needs the password and the second factor again. A notice tells of
  both, and a channel that is taken out or changed first gets a last one that says so. The days do
  not go by the clock of the system. The limit: whoever has access to the disk, the database, the
  key or the container can delete everything, and so can whoever can restart the server again and
  again with a clock set forward, which gains up to a day each time. Against them only a second copy
  that this server cannot delete helps
  ([how](docs/self-hosting.md#a-copy-that-survives-the-server)).

## What can be read without the key

File contents, file lists, orders and what devices answered are encrypted. The database is not, as a
whole: whoever has the disk without the key can read the names of computers, jobs, members and
channels, the paths, excludes and schedules of the jobs, when backups ran, how many files and bytes
they had, how large each stored chunk is, which backup of which computer uses which of them, and to
which backup a link was made, until when, how often it was used and how many wrong passwords it got, but not to which file, and which
person has how many passkeys, their names, public keys and when they were used. Put
nothing into such a name or path that nobody may know, or keep the volume on an encrypted disk.

## The key cannot be changed

`master.key` opens every backup, from the first to the last, and there is no way to give a server
another one: every stored chunk would have to be written anew. When somebody may have copied it:

1. Set up a new server with empty volumes. It makes a key of its own.
2. Connect the computers to it and let each make a full backup.
3. Try a restore from it. Then delete the old server, its volumes and every second copy: whoever has
   the old key and any copy of these can still read them.

A new password of the admin does not help against a copied key. On Linux and macOS the server warns at
the start when other users of the system can read the file.

Reports that break one of these promises beyond the limits they name are in scope, as are ways around
the sign-in and paths that leave the chosen restore folder.

## What it expects of the host

Browsers send a cookie to every port of a host name. The session cookie alone therefore opens
nothing: every request also needs a secret that only the tab has that signed in, and what a browser
loads without it needs a ticket for this one address, which works once, within a minute and only
together with the cookie. A way to use a session with the cookie alone is in scope. Another service
under the same name can still replace the cookie and so sign you out. It also receives the cookie by
which the server knows a browser that has signed in before. With that it can use up this browser's
attempts and so keep you from signing in for a while, and, if it has the right password too, get
around the pause after wrong codes of the second factor, which is counted apart for known browsers.
All of this is out of scope, so run the web interface under a host name of its own
([self-hosting guide](docs/self-hosting.md#a-host-name-of-its-own)). The `__Host-` prefix of the
cookie keeps other hosts and unencrypted pages from setting it. The secret does not help against a
script that runs in the web interface itself; against that stands its `Content-Security-Policy`.
