# Self-hosting guide

How to run the Hangar Backup server on your own machine, keep it safe and bring it back after a
loss. The short version is in the [README](../README.md#get-started).

## What you need

- A 64 bit Intel, AMD or ARM machine with Docker and Compose, or Portainer. A NAS with Docker works.
- Disk space for the backups. Chunks are compressed and stored once, however many backups use them,
  so a first full backup takes about as much as the files it holds, later ones only what changed.
- The container is limited to 1 GiB of memory and 256 processes in
  [`docker-compose.yml`](../docker-compose.yml). Raise `mem_limit` there if the server was stopped
  for lack of memory: `docker inspect` then shows `"OOMKilled": true` for its container. Cleaning up
  and listing the second copy need the most: reckon with 300 MB and 100 MB more for each million
  chunks. 1 GiB is enough for about 7 million chunks, `2g` for about 15 million. When every download,
  ZIP and backup the server allows at once goes on as well, those take up to 600 MB more: then 1 GiB is
  enough for about 1.5 million chunks and `2g` for about 12 million. A chunk is about
  1 MiB of a large file on average, and every small file is one of its own. To count them, with
  `$DATA` and `$ALPINE` from [Backing up the server](#backing-up-the-server):

  ```sh
  docker run --rm --network none -v "$DATA":/data:ro "$ALPINE" sh -c 'find /data/chunks -type f | wc -l'
  ```

## Install

1. Put [`docker-compose.yml`](../docker-compose.yml) into an empty folder.
2. Optional: copy [`.env.example`](../.env.example) to `.env` beside it and change what you need.
   Every setting has a default.
3. Start it:

   ```sh
   docker compose up -d
   docker compose logs server
   ```

   The log shows the SHA-256 fingerprint of the server's certificate and a setup code.

4. Open `https://<address of the machine>:8480`. The browser warns, because the server made its
   certificate itself. Compare the fingerprint the browser shows with the one in the log, then enter
   the setup code and choose the admin password.
5. Save the recovery key the web interface shows (see [The two volumes](#the-two-volumes)).

To check that the image you run was built from the source code of this repository, with the
[GitHub CLI](https://cli.github.com), signed in:

```sh
gh attestation verify oci://ghcr.io/feoren/hangar-backup-server:<version> -R feoren/hangar-backup
```

## Settings

All settings go into `.env` (in Portainer: the environment variables of the stack).

| Setting                         | Default                         | Meaning                                                                         |
| ------------------------------- | ------------------------------- | ------------------------------------------------------------------------------- |
| `HANGAR_BACKUP_VERSION`         | the one in `docker-compose.yml` | version of the published image                                                  |
| `HANGAR_BACKUP_HOST_PORT`       | `8480`                          | port of the web interface on the machine                                        |
| `HANGAR_BACKUP_HOST_BIND`       | `0.0.0.0`                       | address of the machine the port is open on; `127.0.0.1` keeps it to the machine |
| `HANGAR_BACKUP_PUBLIC_URL`      | none                            | address the devices reach the server under, for invites; also the only one [passkeys](#passkeys) work under |
| `HANGAR_BACKUP_TLS`             | `on`                            | `off` only behind a reverse proxy with a certificate of its own                 |
| `HANGAR_BACKUP_TRUSTED_PROXIES` | loopback and private networks   | whose `X-Forwarded-For` counts with `HANGAR_BACKUP_TLS=off`; see below          |
| `HANGAR_BACKUP_COPY`            | none                            | folder in the container for the [second copy](#a-second-copy), such as `/copy`  |
| `HANGAR_BACKUP_HEARTBEAT_URL`   | none                            | [monitoring service](#when-the-server-itself-is-down) that warns about an outage |
| `HANGAR_BACKUP_HEARTBEAT_SECONDS` | `300`                           | time between two heartbeats, 60 to 86400                                        |

On a rented server "every address" is the whole internet, and Docker usually goes past a firewall
like ufw. Either bind the port to `127.0.0.1` and put a reverse proxy in front, or make sure the
machine's provider firewall closes the port.

## Behind a reverse proxy

With a proxy such as Caddy, nginx or Traefik that has a certificate of its own:

```sh
HANGAR_BACKUP_TLS=off
HANGAR_BACKUP_PUBLIC_URL=https://backup.example.org
HANGAR_BACKUP_HOST_BIND=127.0.0.1
```

The server refuses to start with `HANGAR_BACKUP_TLS=off` without `HANGAR_BACKUP_PUBLIC_URL`,
because passwords and backups would then cross the network unencrypted. The address must begin with
`https://`: only then do the cookies get `Secure` and their protecting prefixes. In the container this holds
also with `HANGAR_BACKUP_HOST_BIND=127.0.0.1`: the server itself always listens on every interface
of the container. The proxy must put the client's address, as it sees it, last into
`X-Forwarded-For`; the server reads only that last one and uses it to slow down password guessing. It believes the header only from the addresses in
`HANGAR_BACKUP_TRUSTED_PROXIES`, a list of networks such as `172.16.0.0/12, 192.168.1.10`, or `none`.
The default, loopback, `10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16` and `fc00::/7`, covers a
proxy on the same machine or in Docker's networks. Anybody else in those networks who reaches the
port directly could name any address there and so get around the limits on sign-in attempts.
**Set `HANGAR_BACKUP_TRUSTED_PROXIES` to the proxy's address**, for example
`HANGAR_BACKUP_TRUSTED_PROXIES=172.18.0.2` for a proxy container with a fixed address; the server
warns at every start while it is left at the default with `HANGAR_BACKUP_TLS=off`. Write IPv4
addresses as such: the `::ffff:` form is refused. Also keep the port to the proxy with
`HANGAR_BACKUP_HOST_BIND=127.0.0.1`: through Docker's port mapping every client may arrive from
Docker's own gateway address.

**The proxy must speak HTTP/1.1 with the server.** A folder is downloaded as a ZIP that is made
while it is sent, so its length is not known before. Over HTTP/1.0 a download that breaks off would
look like a whole one, so the server refuses it with 505 `http_version`.

It must also let a request of 64 MiB through, the largest list a device sends, and give a request up
to 10 minutes: uploads take time on a slow line, and a device's request for work is held open for 25
seconds.

**nginx** (the certificate's paths are those of certbot):

```nginx
server {
    listen 443 ssl;
    listen [::]:443 ssl;
    server_name backup.example.org;
    ssl_certificate     /etc/letsencrypt/live/backup.example.org/fullchain.pem;
    ssl_certificate_key /etc/letsencrypt/live/backup.example.org/privkey.pem;

    # A device's lists are up to 64 MiB; without this nginx takes 1 MiB.
    client_max_body_size 65m;

    location / {
        proxy_pass http://127.0.0.1:8480;
        proxy_http_version 1.1;
        proxy_set_header Host $host;
        # Only the address nginx saw itself. What a client writes there is dropped.
        proxy_set_header X-Forwarded-For $remote_addr;
        # Nothing of a backup or a restore waits in a file on the proxy.
        proxy_request_buffering off;
        proxy_max_temp_file_size 0;
        client_body_timeout 10m;
        proxy_send_timeout 10m;
        proxy_read_timeout 10m;
        send_timeout 10m;
    }
}
```

`proxy_http_version` is needed before nginx 1.29.7, which otherwise uses HTTP/1.0.
`X-Forwarded-For` is overwritten, not appended to with `$proxy_add_x_forwarded_for`: appending works
too, as the server reads the last address, but passes on what a client made up. With another proxy
or a CDN in front of nginx, `$remote_addr` is that one's address; then let nginx's
[realip module](https://nginx.org/en/docs/http/ngx_http_realip_module.html) take the client's from
it.

**Caddy** needs only this; it drops the `X-Forwarded-For` of a client and sets its own:

```caddyfile
backup.example.org {
    reverse_proxy 127.0.0.1:8480
}
```

**Traefik** also sets the header itself unless you told it to trust others, but gives a request only
60 seconds to arrive. Raise that on the entry point of the server, in its static configuration:

```sh
--entrypoints.websecure.transport.respondingTimeouts.readTimeout=600s
```

## A host name of its own

Give the web interface a host name that no other web service uses, such as
`backup.example.org`, and not just a port on a machine that serves other things too. Browsers do
not tell ports apart for cookies: the session cookie of `https://nas:8480` is also sent to
`https://nas:5001`, `https://nas:9443` and every other HTTPS service under the name `nas`.
Put no other service under a path of the same address either, such as
`https://backup.example.org/wiki`: for the browser both are one site, so its scripts can read the
secret described below and do everything you can.

The cookie alone opens nothing. Signing in also gives the page a secret that stays in its tab and
that no other port receives, and the server asks for both. That is why every new tab asks you to sign
in; reloading or duplicating a tab does not, and your other tabs stay signed in. Signing out ends all
tabs of the browser. One person can be signed in 64 times at once; after that a new sign-in ends the
one used longest ago. Downloads and previews, which a browser loads without the secret, get an address
that works once, within a minute and only in your browser. A copied address opens nothing, and "save
link as" does not work on a download: click it.

A name of its own is still better. Over HTTPS the server names the cookie
`__Host-hangar_backup_session`, so no other host under the same domain and no page without
encryption can set or replace it, but an HTTPS service on another port of the same host name still
can, and so sign you out. It also receives the cookie by which the server knows a browser that has
signed in before: with it, that service can keep you from signing in for a while by guessing wrong,
and, if it knows your password as well, get around the pause after wrong codes of the second factor.
Your browser may also offer it the password saved for that name. With a reverse proxy
a name of its own costs one more DNS name; on a home network a second name for the same address (a
`CNAME` or a host entry) is enough.

## The two volumes

| Volume          | Mounted at | Holds                                                                             |
| --------------- | ---------- | --------------------------------------------------------------------------------- |
| `backup-data`   | `/data`    | the encrypted chunks, the database `hangar-backup.db` and one manifest per backup |
| `backup-config` | `/config`  | `master.key`, the key that opens every backup, and the server's certificate       |

**Without `master.key` the backups cannot be read by anybody.** The web interface shows the same key
as a recovery key (`HBK1-` and groups of four characters) and reminds you until you have saved it.
Keep it apart from the backups, for example printed or in a password manager: whoever has both can
read everything.

On a NAS both are often folders instead of volumes, for example
`/volume1/docker/hangar-backup/data:/data` in `docker-compose.yml`. The server runs as user and group
65532, which must own them: `sudo chown 65532:65532 <folder>` for each while they are still empty.

## When the disk is full

Backups stop while 1 GiB is still free. Should other programs fill the rest, the server also holds
32 MiB back in the file `reserve.bin` in `/data`: with no byte left its database could not even be
opened. It deletes the file then, so that you can sign in, see what happened and delete backups
(the lock period still holds), and makes it again once 64 MiB are free. The log says when it was
freed. It holds nothing, so leave it out of copies you make of the volume yourself; the second copy
does not take it.

## A second copy

The server can keep a second copy of the backups in another place and does it by itself after every
backup: a folder, such as a USB disk or a share of a NAS, or a bucket of any S3 storage. The copy
holds the same encrypted files, so whoever has it can read nothing without the recovery key. What was
deleted on the server stays there for 30 days more, or as many as you set. Another
number of days, a first place, any change of it or its keys and turning the copy off need the password again, and fewer days
hold only once those of before have passed. When the check of the
store finds something damaged, it comes back from the copy.

**A bucket** needs no change to the server: enter address, region, bucket and keys in the web
interface. Give the keys rights on this one bucket only: to list it and to read, write and delete
its objects. The bucket is named in the path (`https://<server>/<bucket>/`). Without TLS the server
reaches only addresses of your own network. In a bucket that keeps old versions, deleted objects
go on taking space until a rule of the bucket removes them.

**A folder** is named by the server's environment, never by the web interface:

1. Let the server write there: `sudo chown 65532:65532 /mnt/usb/hangar-backup-copy`. A disk without
   owners of its own (exFAT, NTFS) or a network share is mounted for this user instead, for example
   with the options `uid=65532,gid=65532`.
2. Add the folder to `volumes` in `docker-compose.yml`, below `/config`:

   ```yaml
   - /mnt/usb/hangar-backup-copy:/copy
   ```

3. Set `HANGAR_BACKUP_COPY=/copy` in `.env` and run `docker compose up -d`.

The folder must lie outside `/data` and `/config`, best on another disk; the server does not start
otherwise. It may be a link itself, but the folders the server makes in it must be real ones: with a link
among them the copy stops, and the log says so.

Then choose the place in the web interface and prepare it once. The server writes a marker
there, `hangar-backup-copy.json`, and copies nothing to a place without its marker: a disk that is not
plugged in only leaves an empty folder, and the web interface then says so. After plugging a disk in
again, restart the server (`docker compose restart server`), because the container may still see the
empty folder.

- Only one server writes to a copy, and the marker names it. A second one with the same key, or this one
  after `rebuild-database`, writes and deletes nothing there until you prepare the copy in its web
  interface. It then takes the copy over, and the other server stops copying and says so. Backups that
  only the other one knew stay in the copy for as many days as deleted ones, then they go.
- The marker also has a number that each round draws anew. When a server was set up from a copy of the
  whole data volume, database included, and both run, the first one to copy keeps the copy; the other
  one stops and says so until you prepare the copy there. The same happens after you put an older
  database back: prepare the copy once. Give a second server a folder or bucket of its own.
- The copy does not hold the recovery key, the certificate and what is only in the database: the
  passwords, the second factors, the members, and the settings of notices and of the copy. Save the recovery key, and
  the copy of `/config` from the next section.
- The files in the copy are not read again by the check of the store. Once in a while, set up a server
  from it as in [Restoring from the second copy](#restoring-from-the-second-copy) and restore a file.

### A copy that survives the server

Whoever takes over the server has its key to the copy and can delete and overwrite what lies there. A
folder offers no protection against that, unless you unplug the disk. A bucket does, when it **keeps
old versions** and the server's key **cannot delete them**:

1. Turn versioning on for a bucket of its own.
2. Give the server a key with exactly this policy (written for a bucket `backups`):

   ```json
   {
     "Version": "2012-10-17",
     "Statement": [
       { "Effect": "Allow", "Action": ["s3:ListBucket"], "Resource": ["arn:aws:s3:::backups"] },
       {
         "Effect": "Allow",
         "Action": ["s3:GetObject", "s3:PutObject", "s3:DeleteObject"],
         "Resource": ["arn:aws:s3:::backups/*"]
       },
       { "Effect": "Deny", "Action": ["s3:DeleteObjectVersion"], "Resource": ["arn:aws:s3:::backups/*"] }
     ]
   }
   ```

   Keep the `Deny`: some storages, such as MinIO, otherwise let `s3:DeleteObject` delete versions too.
3. With your own account, never the server's key, add a lifecycle rule that removes old versions
   after some time, say 90 days, and the delete markers left over. **This is the time you have to
   notice an attack.**
4. Set no default retention of Object Lock: S3 then asks for a checksum header with every upload,
   which the server does not send.
5. Check it: with the server's key, try to delete an old version of an object. The storage must
   refuse.

This was tried with MinIO. Not every provider can give a key these rights and no more; a key that
may "read and write" often may delete versions as well.

**To restore after an attack**, first withdraw the server's key. Then, with your own account and
[rclone](https://rclone.org), fetch the copy as it was at a time before the attack (UTC):

```sh
rclone copy --s3-version-at "2026-12-01T00:00:00Z" <remote>:<bucket>/<subfolder> ./copy
```

and go on as in [Restoring from the second copy](#restoring-from-the-second-copy).

## Backing up the server

Save the recovery key first (see [The two volumes](#the-two-volumes)). Then say where the server keeps
its files. The commands from here on use these three names; set them again in every new terminal.

With the volumes of `docker-compose.yml` as it is:

```sh
DATA=hangar-backup_backup-data
CONFIG=hangar-backup_backup-config
ALPINE=alpine@sha256:deacde40308b959536d03736c06b3d40e090189155a25fe244ec5c606cf9dc2e
```

With folders of your own instead, as on many a NAS, the full paths from the left side of `volumes`:

```sh
DATA=/volume1/docker/hangar-backup/data
CONFIG=/volume1/docker/hangar-backup/config
```

`ALPINE` is the small image that does the copying, named by its content; set it in this case too.

Volume names carry the Compose project name `hangar-backup`; `docker volume ls` shows them. A name that
is wrong makes a new, empty volume without a warning, so look at the size of the archives afterwards.

Copy both with the server stopped, so that the database is not written to meanwhile. Run this in the
folder of `docker-compose.yml`; the archives land in its folder `backup`, which only you may open:

```sh
mkdir -p backup && chmod 700 backup
docker compose stop server
docker run --rm --network none -v "$DATA":/data:ro -v "$PWD/backup":/out "$ALPINE" \
  sh -c 'umask 077 && tar -C /data -czf /out/hangar-backup-data.tar.gz .'
docker run --rm --network none -v "$CONFIG":/config:ro -v "$PWD/backup":/out "$ALPINE" \
  sh -c 'umask 077 && tar -C /config --exclude=./master.key -czf /out/hangar-backup-config.tar.gz .'
docker compose start server
```

On Linux the archives belong to root and only root can read them: copy them elsewhere with `sudo`.

With a [second copy](#a-second-copy) the backups are safe already, and the archive of `/config`, which
is small, is enough. The archive of `/data` then only adds the database, so the password and settings.

In Windows PowerShell write `$DATA = "hangar-backup_backup-data"` (`$CONFIG` and `$ALPINE` alike),
`"${DATA}:/data:ro"` and `"${PWD}/backup:/out"`, make the folder with `mkdir backup` somewhere only
your account reaches, and put each command on one line. In Git Bash on Windows run
`export MSYS_NO_PATHCONV=1` first, or Git Bash turns `/out` and `/data` into Windows paths, and use
`"$(pwd -W)/backup":/out`.

- `hangar-backup-data.tar.gz` holds the backups, the database and the manifests; the backups
  cannot be read without `master.key`.
- `hangar-backup-config.tar.gz` holds the server's certificate with its private key, and on purpose
  not `master.key`: the key belongs apart from the backups. The copy is small but worth keeping,
  because with it the devices go on as before after a restore. Without it the server makes a new
  certificate, and every device must be connected again (see below). Keep it as private as a
  password.

Chunks are written to a temporary file and only then renamed, so a copy of `/data` never holds half
a chunk. A copy of a running server is still not recommended: the database may be in the middle of
a change.

## Restoring the server

On a new machine, or after the volumes were lost. The volumes must be new and empty: never unpack
into the volumes of a server that still holds other backups. Set `DATA` and `CONFIG` as in
[Backing up the server](#backing-up-the-server) first.

1. Put `docker-compose.yml` and `.env` in place, the archives into a folder `backup` beside them, and create the
   container and its empty volumes without starting it:

   ```sh
   docker compose up --no-start
   ```

   This also gives the volumes the owner the server runs as (user and group 65532). Folders of your
   own need it from you:

   ```sh
   docker run --rm --network none -v "$DATA":/data -v "$CONFIG":/config "$ALPINE" chown 65532:65532 /data /config
   ```

2. Unpack the copy of `/data`, and the copy of `/config` if there is one:

   ```sh
   docker run --rm --network none -v "$DATA":/data -v "$PWD/backup":/in:ro "$ALPINE" \
     tar -C /data -xzf /in/hangar-backup-data.tar.gz
   docker run --rm --network none -v "$CONFIG":/config -v "$PWD/backup":/in:ro "$ALPINE" \
     tar -C /config -xzf /in/hangar-backup-config.tar.gz
   ```

   `tar` runs as root in the container and so keeps the owner 65532 of every file.

3. Write the recovery key into `master.key`. The command waits for one line: paste the key
   (`HBK1-` and the groups of four) and press Enter. It is read from the input, so it stays out of
   the shell's history and the list of processes:

   ```sh
   docker run --rm -i --network none -v "$CONFIG":/config "$ALPINE" \
     sh -c 'umask 077 && head -n 1 > /config/master.key && chown 65532:65532 /config/master.key'
   ```

   The file then belongs to the server's user and only it may read it (`-rw-------`).

4. Start the server and check it:

   ```sh
   docker compose up -d
   docker compose logs server
   ```

   The log shows the certificate's fingerprint, and no setup code: the server is set up already.
   Sign in with the admin password the server had before. Devices, jobs and the history of
   backups are there, and every backup can be browsed and restored.

For PowerShell and Git Bash, write the paths as in [Backing up the server](#backing-up-the-server).

With the copy of `/config` the fingerprint is the old one and the devices go on by themselves.
Without it the server makes a new certificate, and each device refuses it (`invalid peer
certificate`) until it is connected again: create an invite in the web interface and run
`hangar-backup-agent connect <invite> --replace` on the device, or `install <invite> --replace` where
the agent runs as a service. The device then comes back as a new device without jobs; its old entry
keeps the backups, which can be restored onto the new device. Set up its jobs again and delete the
old entry once nothing of it is needed.

A wrong or missing `master.key` keeps the server from starting, with a message in the log that
says so.

## Restoring from the second copy

When only the [second copy](#a-second-copy) and the recovery key are left. The old server must not run
any more. Do this before the new server is started for the first time.

1. Do step 1 of [Restoring the server](#restoring-the-server).
2. Set `COPY` to the folder of the copy on this machine. From a bucket, first load everything below
   the subfolder you had set into an empty folder, for example with
   `rclone copy <remote>:<bucket>/<subfolder> ./copy`. Then copy it into the new server:

   ```sh
   COPY=/mnt/usb/hangar-backup-copy
   docker run --rm --network none -v "$DATA":/data -v "$COPY":/copy:ro "$ALPINE" \
     sh -c 'cp -R /copy/chunks /copy/pages /copy/manifests /data/ && chown -R 65532:65532 /data'
   ```

3. Unpack the copy of `/config` if there is one, and write the recovery key into `master.key`: the
   second command of step 2 and step 3 of [Restoring the server](#restoring-the-server).
4. Make the database from the manifests, then start:

   ```sh
   docker compose run --rm server rebuild-database
   docker compose up -d
   docker compose logs server
   ```

5. The log shows a setup code: open the web interface and choose a new password. Devices, jobs and
   backups are there. Backups that were deleted in the last days before the loss are there again too.
   Look at what each job keeps; until you have confirmed it, nothing old is deleted.
6. Restore a file. Then set the lock period, the second copy, the notices and the second factor again. Prepare
   the same folder or bucket once: this server then takes the copy over. Until then it leaves it alone.

Whether the devices go on by themselves depends on the copy of `/config`, as described above.

## Lost the database

If `hangar-backup.db` in the data volume is lost, but not the rest, the server refuses to start instead
of starting anew. This makes the list of backups again from the manifests:

```sh
docker compose stop server
docker compose run --rm server rebuild-database
docker compose up -d
```

`rebuild-database` names the computers that may connect again; remove those you had taken out. It also
names backups whose entry is damaged. The server deletes nothing more until you give such a backup up,
with the server stopped again: `docker compose run --rm server discard-manifest <number>`.

If you put an older copy of the database back instead, do it while the server is stopped, and delete
`hangar-backup.db-wal` and `hangar-backup.db-shm` beside it first: they belong to the newer one. Check
right after the start what each job keeps: the copy may hold older rules. It also brings back members
that were removed, locked or lost a computer since, with the passwords of that time: look through the
members before you let anybody in.

The lock period and the computers whose access you took away are kept twice: in the database and in
the file `safeguards` beside it. Where the two differ, the longer period counts, a shorter one that
was asked for has to be asked for again, and an access that was taken away stays so. After
`rebuild-database` the days are counted on from the newest backup, so backups may stay locked for
longer than before, never shorter. The second copy does not hold that file: on a new server made from
it, set the lock period and take the accesses away again before you let anybody in.
The passwords, the second factors, the members and the settings of notices and of the second copy are
only in the database. After `rebuild-database` set them again and prepare the second copy once; the log shows a setup
code.

## Notices and a certificate of your own

The server sends notices by mail, to ntfy or to a webhook, also of Discord; set them in the web
interface. Mail always
goes encrypted. For ntfy, webhooks and buckets the server trusts the usual public certificate
authorities, and without TLS it reaches only addresses of your own network. A job counts as overdue after
the days you choose there, but one that is planned more rarely only after the longest time between two of
its planned backups and one day more: a weekly job after 8 days. A new plan starts the
count anew, and a job without a schedule is never overdue. A mail goes out as soon as the mail server
takes one of its recipients; **Send test message** names those it refuses. A job that fails and succeeds in turn is told of at most every 6 hours; alarms about unusually
many changed files, about damaged backups, about the lock period, about a new rescue code or its use, about a known password, new or unlocked members, deleted backups, jobs and computers that are backed up less, new computers, new links to files or folders, regular restore tests that were turned off, and a weaker second copy are always sent.

A channel you take out or change gets one last message, and so does every channel when you turn off the
messages about the lock period, rescue codes, a known password, new or unlocked members, deleted backups, weaker jobs, new computers, new links to files or folders, regular restore tests that were turned off, or a weaker second copy. A new or changed channel, taking one or an event out, or a longer time until a job counts as overdue, needs the password again. If one arrives that you did not cause, somebody
else has your session: change the password, then check the notices and the lock period. For that message the server
keeps the old channel, encrypted, for up to 3 days.

A mail server or bucket with a certificate of an authority of your own needs its certificate in the
container:

```yaml
volumes:
  - ./authorities.pem:/authorities.pem:ro
environment:
  SSL_CERT_FILE: /authorities.pem
```

The file replaces the public authorities: put those you also need into it.

## When the server itself is down

A server that is down sends no notice. A monitoring service can notice it instead: the server sends it
a heartbeat every 5 minutes, and the service warns you when they stop coming. Any service works that
gives you an address to be called regularly. **Let it run on another machine**, or it goes down
together with the server.

A heartbeat goes out only while the server could take a backup: the database takes a write, the data
folder takes a small file, which is deleted again at once, and the disk has the 1 GiB left that backups
leave free. So a warning can also mean a full or broken disk; `docker compose logs server` then says why.
The heartbeat does not say whether devices reach the server or whether backups succeed: the
[notices](#notices-and-a-certificate-of-your-own) tell about backups.

**Healthchecks** ([healthchecks.io](https://healthchecks.io) or your own):

1. Add a check with a simple schedule: period **5 minutes**, grace time **10 minutes**.
2. Copy its ping address into `.env`, then run `docker compose up -d`:

   ```sh
   HANGAR_BACKUP_HEARTBEAT_URL=https://hc-ping.com/<id>
   ```

3. After a minute the check must turn green. Look at it: Healthchecks also answers an unknown address
   with success, so the server cannot tell a typing error.

**Uptime Kuma:**

1. Add a monitor of the type **Push** with a heartbeat interval of **600 seconds**. The interval is all
   the time it waits, so it must be longer than that of the server.
2. Copy its push address as it is, `?status=up&msg=OK&ping=` included, into `.env`, then run
   `docker compose up -d`:

   ```sh
   HANGAR_BACKUP_HEARTBEAT_URL=http://192.168.1.20:3001/api/push/<token>?status=up&msg=OK&ping=
   ```

3. After a minute the monitor must be up.

Now try it: stop the server until the warning arrives, then start it again.

- With another `HANGAR_BACKUP_HEARTBEAT_SECONDS` set the period to the same time, and let the service
  wait at least twice as long altogether, and never less than 5 minutes more than the period: an update
  or a restart takes a moment, the first heartbeat comes a minute after the start, and one that failed is
  tried again after a minute.
- **The address is a secret.** Whoever knows it can send heartbeats for a server that is down. The server
  never logs it, but `docker inspect` shows it, as every setting. A heartbeat holds nothing about computers,
  jobs or the version; the service sees your IP address and that a Hangar Backup server calls.
- With `http://` the server reaches only addresses of your own network, for an Uptime Kuma without a
  certificate; there others in that network could read the address along the way. Over the internet it must
  be `https://` with a valid certificate. For an authority of your own see `SSL_CERT_FILE`
  [above](#notices-and-a-certificate-of-your-own).
- Redirects are not followed: enter the final address. One with a user name and password in it is refused.
- A wrong setting keeps the server from starting and the log names it. A heartbeat that fails holds nothing
  up; the log names the trouble once and says when it is over.

## Updating

The compose file names one exact version, so that an update happens only when you want it. `latest` is the
newest release; with it, every pull may update the database for good. To update, first name the new version, from the
[releases](https://github.com/feoren/hangar-backup/releases): as `HANGAR_BACKUP_VERSION` in `.env`, or by
taking the new `docker-compose.yml`. Then:

```sh
docker compose pull
docker compose up -d
```

The server updates its database on the first start of a new version. Back it up first; an older
version does not start on a database a newer one has changed. An update may end every
session (as the one that asks every new tab to sign in does); then sign in again.

**To hear of security fixes**, choose on GitHub **Watch → Custom → Releases** and **Security
alerts**: a fix comes as a release, and only the latest release gets fixes.

## Signing in

The admin signs in without a name, or as `admin`. Members have a name and a password of their own, which
they set through an invite that works once within 24 hours. Adding or inviting one, and giving one more computers, needs your password again. They see only the computers you gave them,
restore each backup to the computer it is from, and change nothing else. A second factor belongs to one person; when a
member has lost the phone and the recovery codes, you can take it away. What everybody did is listed
for 180 days, without the names of files. What a member repeats within an hour is one entry.

Locking or removing a member ends their sessions at once, and no computer begins a restore they
ordered any more. One that already runs goes on to its end.

After 10 wrong passwords from one address the server takes no more from it for up to 10 minutes.
Behind Docker Desktop or a proxy without `X-Forwarded-For` all clients look like one address. A
browser that has signed in before keeps a count of its own, so somebody else guessing does not lock
the admin out of a browser they used before. After 200 wrong passwords in 10 minutes from all
addresses together, only such browsers are let in until the time is over. All such browsers of one
person together have 200 as well, and use up nobody else's. A new password makes the
server forget every browser that person used. A member who signs in does not take back the wrong
passwords counted for the address, so nobody buys guesses at the admin's password that way.

Passwords that everybody tries first are refused, and so are the name of the member and of the program.

With the second factor on, signing in also needs a code from an app on your phone. Wrong codes count
like wrong passwords. After five wrong codes behind a right password the next one has to wait, up to an hour, from whatever address it
comes, and a notice tells you that somebody knows the password. A browser you used before and the recovery codes still let you in. Each of the ten recovery codes works once when the phone is lost. The codes
depend on the time: the clock of the server must be right to about half a minute.

## A boot stick and its rescue code

A boot stick writes the image of a disk back when the computer itself does not start any more. It
needs a rescue code from the web interface, made for one computer with the password and the second
factor. The code works once, within an hour, and lets the stick read the images of that computer for
24 hours, nothing else. Treat it like a password: whoever has it first can read those images. A new
code, a new password, turning the second factor on or off, or ending the access in the web interface
stops a stick at once. A notice tells you when a stick uses a code, and the activity shows its address.

With its own certificate the server puts the start of the fingerprint into the code, so the stick
knows that it talks to the right one. Behind a reverse proxy it needs a certificate the stick trusts,
from a public authority.

## Passkeys

Signing in with a passkey needs `HANGAR_BACKUP_PUBLIC_URL` with a host name, `https` and a certificate the
browser trusts, because browsers offer passkeys nowhere else; an IP address does not do. Open the web interface
under exactly this address. A passkey belongs to the name: under another one it signs nobody in, and after the
server got a new name everybody signs in with the password and makes a new one.

## Lost the password

Only access to the server itself helps:

```sh
docker compose stop server
docker compose run --rm server reset-password
docker compose up -d
```

This also switches the admin's second factor off, deletes the admin's passkeys and ends the open invites, for computers and for
members, as well as every rescue code and the access of every boot stick. Stop the server first, as shown: while it runs,
a stick that is just reading is only cut off after about 30 seconds. Members keep their passwords and stay signed in. A member who forgot the password gets a new
invite from the admin.

If you suspect that somebody else knew the admin's password, change it, which ends the other sessions,
the open invites and the access of boot sticks too, and then look through the members and their computers: lock or remove whom
you do not know, and give a new invite to whoever might have been given a password by somebody else.
Look through the list of computers as well.

## Running it without Docker

Without other settings the server keeps its data in `data/` and its key in `config/` of the current
folder; `HANGAR_BACKUP_DATA` and `HANGAR_BACKUP_CONFIG` name others, and `HANGAR_BACKUP_COPY` the
folder of the second copy. It listens on `127.0.0.1`, port 8080: only the computer itself reaches it.
`HANGAR_BACKUP_BIND=0.0.0.0` opens it to the network, and `HANGAR_BACKUP_PORT` names another port.
`HANGAR_BACKUP_AGENTS` names the
folder with the agent programs the web interface offers for download when you add a computer; without
it there are none. The image sets `/agents`, which holds the programs for Windows and macOS and the
Linux agent of its own architecture.

## Removing

`docker compose down` stops the server and keeps the volumes. `docker compose down -v` also deletes
the volumes and with them every backup.
