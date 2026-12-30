<p align="center">
  <a href="https://www.hangarverse.com/products/backup"><img src="logo.svg" alt="Hangar Backup logo" width="96" height="96"></a>
</p>

<h1 align="center">Hangar Backup</h1>

<p align="center"><strong>Backups of all your computers on your own server, controlled from one web page.</strong></p>

<p align="center">
  <a href="https://www.hangarverse.com/products/backup"><strong>Website</strong></a> ·
  <a href="https://www.hangarverse.com/download">Download</a> ·
  <a href="https://www.hangarverse.com/docs/backup">Documentation</a> ·
  <a href="https://www.hangarverse.com/changelog">Changelog</a> ·
  <a href="https://www.hangarverse.com/help">Help</a>
</p>

Hangar Backup stores the backups of your Windows, Linux and macOS computers encrypted on a server you run yourself. It is in beta: do not rely on it for your only copy yet.

Everything about Hangar Backup is on **[www.hangarverse.com](https://www.hangarverse.com/products/backup)**: what it does, the download, the documentation and what is new.

## Get started

### 1. Start the server

You need Docker with Compose, on a 64 bit Intel, AMD or ARM machine. A NAS with Docker works too.

```sh
mkdir hangar-backup && cd hangar-backup
curl -fsSLO https://raw.githubusercontent.com/feoren/hangar-backup/main/docker-compose.yml
docker compose up -d
docker compose logs server
```

In Portainer, paste [`docker-compose.yml`](docker-compose.yml) as a stack instead. No other file is
needed: the image comes from `ghcr.io/feoren/hangar-backup-server`.

### 2. Open the web interface

1. Open `https://<address of the server>:8480`. The browser warns, because the server made its
   certificate itself.
2. **Compare the certificate's SHA-256 fingerprint with the one in the log** before you enter
   anything. The warning looks the same when somebody in your network pretends to be the server.
3. Enter the setup code from the log and choose the admin password.
4. Save the recovery key somewhere apart from the backups. Without it, a lost key means lost
   backups.

### 3. Back up a computer

1. Choose **Add computer**. Windows gets an installer to download, Linux and macOS one line for the
   terminal. Open the web interface with the server's network address for this: an invite made on
   `localhost` works on no other computer. The server brings the Linux agent only for its own kind of
   processor.
2. Make a job: pick the folders and when they are backed up.
3. Restore a file now and then. Only then do you know that your backup works.

## In an emergency

- **Rescue stick:** `hangar-backup-rescue-amd64.iso` is in the
  [latest release](https://github.com/feoren/hangar-backup/releases/latest).
- **A computer or the server is lost:** the
  [emergency guide](https://www.hangarverse.com/products/backup/emergency) says what to do.
