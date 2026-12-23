# Self-hosting guide

How to run the Hangar Backup server on your own machine, keep it safe and bring it back after a
loss. The short version is in the [README](../README.md#get-started).

## What you need

- A 64 bit Intel, AMD or ARM machine with Docker and Compose, or Portainer. A NAS with Docker works.
- Disk space for the backups. Chunks are compressed and stored once, however many backups use them,
  so a first full backup takes about as much as the files it holds, later ones only what changed.
- The container is limited to 1 GiB of memory and 256 processes in
  [`docker-compose.yml`](../docker-compose.yml). Raise `mem_limit` there if the server was stopped
  for lack of memory: `docker inspect` then shows `"OOMKilled": true` for its container.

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

## Settings

All settings go into `.env` (in Portainer: the environment variables of the stack).

| Setting                         | Default                         | Meaning                                                                         |
| ------------------------------- | ------------------------------- | ------------------------------------------------------------------------------- |
| `HANGAR_BACKUP_VERSION`         | the one in `docker-compose.yml` | version of the published image                                                  |
| `HANGAR_BACKUP_HOST_PORT`       | `8480`                          | port of the web interface on the machine                                        |
| `HANGAR_BACKUP_HOST_BIND`       | `0.0.0.0`                       | address of the machine the port is open on; `127.0.0.1` keeps it to the machine |
| `HANGAR_BACKUP_PUBLIC_URL`      | none                            | address the devices reach the server under, for invites                         |
| `HANGAR_BACKUP_TLS`             | `on`                            | `off` only behind a reverse proxy with a certificate of its own                 |
| `HANGAR_BACKUP_TRUSTED_PROXIES` | loopback and private networks   | whose `X-Forwarded-For` counts with `HANGAR_BACKUP_TLS=off`; see below          |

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
of the container. The proxy must append the client's address to `X-Forwarded-For`; the server uses
it to slow down password guessing. It believes the header only from the addresses in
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

Allow request bodies of a few megabytes and requests of up to 10 minutes on the proxy: an agent
sends chunks of about 4 MiB at most, which takes time on a slow line, and a device's request for
work is held open for 25 seconds.

## A host name of its own

Give the web interface a host name that no other web service uses, such as
`backup.example.org`, and not just a port on a machine that serves other things too. Browsers do
not tell ports apart for cookies: the session cookie of `https://nas:8480` is also sent to
`https://nas:5001`, `https://nas:9443` and every other HTTPS service under the name `nas`. Whoever
controls one of them, or reads its logs, could take the session and act as the admin, who may
restore files onto every device. Over HTTPS the server names the cookie
`__Host-hangar_backup_session`, so no other host under the same domain and no page without
encryption can set or replace it, but an HTTPS service on another port of the same host name still
receives it and can set or replace it. With a reverse proxy this costs one more DNS name; on a home network a second name for
the same address (a `CNAME` or a host entry) is enough. Until then, at least sign out after use.

## The two volumes

| Volume          | Mounted at | Holds                                                                             |
| --------------- | ---------- | --------------------------------------------------------------------------------- |
| `backup-data`   | `/data`    | the encrypted chunks, the database `hangar-backup.db` and one manifest per backup |
| `backup-config` | `/config`  | `master.key`, the key that opens every backup, and the server's certificate       |

**Without `master.key` the backups cannot be read by anybody.** The web interface shows the same key
as a recovery key (`HBK1-` and groups of four characters) and reminds you until you have saved it.
Keep it apart from the backups, for example printed or in a password manager: whoever has both can
read everything.

## Backing up the server

Save the recovery key first (see [The two volumes](#the-two-volumes)). Then copy the volumes with
the server stopped, so that the database is not written to meanwhile. Run this in the folder of
`docker-compose.yml`; the archives land there too:

```sh
docker compose stop server
docker run --rm -v hangar-backup_backup-data:/data:ro -v "$PWD":/out alpine:3 \
  tar -C /data -czf /out/hangar-backup-data.tar.gz .
docker run --rm -v hangar-backup_backup-config:/config:ro -v "$PWD":/out alpine:3 \
  tar -C /config --exclude=./master.key -czf /out/hangar-backup-config.tar.gz .
docker compose start server
```

In Windows PowerShell write `"${PWD}:/out"` instead of `"$PWD":/out` and put each command on one
line. In Git Bash on Windows run `export MSYS_NO_PATHCONV=1` first, or Git Bash turns `/out` and
`/data` into Windows paths, and use `"$(pwd -W)":/out`.

The volume names carry the Compose project name `hangar-backup`; `docker volume ls` shows them.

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
into the volumes of a server that still holds other backups.

1. Put `docker-compose.yml` and `.env` in place, put the archives beside them, and create the
   container and its empty volumes without starting it:

   ```sh
   docker compose up --no-start
   ```

   This also gives the volumes the owner the server runs as (user and group 65532).

2. Unpack the copy of `/data`, and the copy of `/config` if there is one:

   ```sh
   docker run --rm -v hangar-backup_backup-data:/data -v "$PWD":/in:ro alpine:3 \
     tar -C /data -xzf /in/hangar-backup-data.tar.gz
   docker run --rm -v hangar-backup_backup-config:/config -v "$PWD":/in:ro alpine:3 \
     tar -C /config -xzf /in/hangar-backup-config.tar.gz
   ```

   `tar` runs as root in the container and so keeps the owner 65532 of every file.

3. Write the recovery key into `master.key`. The command waits for one line: paste the key
   (`HBK1-` and the groups of four) and press Enter. It is read from the input, so it stays out of
   the shell's history and the list of processes:

   ```sh
   docker run --rm -i -v hangar-backup_backup-config:/config alpine:3 \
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

If you put an older copy of the database back instead, check right after the start what each job
keeps: the copy may hold older rules.

## Updating

The compose file names one exact version, and there is no `latest`. So first name the new one, from the
[releases](https://github.com/feoren/hangar-backup/releases): as `HANGAR_BACKUP_VERSION` in `.env`, or by
taking the new `docker-compose.yml`. Then:

```sh
docker compose pull
docker compose up -d
```

The server updates its database on the first start of a new version. Back it up first; an older
version does not start on a database a newer one has changed. An update may end every
session (as the one to `__Host-` cookies does); then sign in again.

## Signing in

After 10 wrong passwords from one address the server takes no more from it for up to 10 minutes.
Behind Docker Desktop or a proxy without `X-Forwarded-For` all clients look like one address. A
browser that has signed in before keeps a count of its own, so somebody else guessing does not lock
the admin out of a browser they used before. After 200 wrong passwords in 10 minutes from all
addresses together, only such browsers are let in until the time is over. A new password makes the
server forget every browser it knew.

## Lost the password

Only access to the server itself helps:

```sh
docker compose stop server
docker compose run --rm server reset-password
docker compose up -d
```

## Running it without Docker

Without other settings the server keeps its data in `data/` and its key in `config/` of the current
folder; `HANGAR_BACKUP_DATA` and `HANGAR_BACKUP_CONFIG` name others. `HANGAR_BACKUP_AGENTS` names the
folder with the agent programs the web interface offers for download when you add a computer; without
it there are none. The image sets `/agents`, which holds the programs for Windows and macOS and the
Linux agent of its own architecture.

## Removing

`docker compose down` stops the server and keeps the volumes. `docker compose down -v` also deletes
the volumes and with them every backup.
