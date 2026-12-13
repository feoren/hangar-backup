<p align="center">
  <img src="web/public/logo.svg" alt="Hangar Backup logo" width="96" height="96">
</p>

<h1 align="center">Hangar Backup</h1>

<p align="center"><strong>Backups of all your computers on your own server, controlled from one web page.</strong></p>

> **Status: just started.** There is nothing to back up with yet: the server answers its health
> check and shows a start page, the agent only names its version. Do not rely on it for your data.

Hangar Backup will keep full, incremental and differential backups of Windows, Linux and macOS
computers. A server in Docker stores them encrypted, a web interface manages and controls
everything, and a small agent on each computer does the work.

## What is planned for 0.1.0

- One server image, one agent per computer, connected with a single invite
- Full, incremental and differential backups, by hand or on a schedule
- Every backup restores on its own, without a chain of earlier ones
- Browse a backup in the web interface, download a file or restore folders to a computer
- Encrypted on the way and on the server's disk; the admin of the server can read the backups

The decisions and their reasons are in the [wiki](docs/wiki/index.md), the planned
[HTTP API](docs/http-api.md) in its own page.

## Try the skeleton

```sh
docker compose up -d --build
```

Then open <http://localhost:8480>. The port is open on this computer only, because there is no
sign-in yet.

## Develop

See [CONTRIBUTING.md](CONTRIBUTING.md).

## The Hangar family

[Hangar](https://github.com/feoren/hangar) runs AI coding agents side by side,
[Hangar Drive](https://github.com/feoren/hangar-drive) syncs your files and
[Hangar Note](https://github.com/feoren/hangar-note) keeps your notes.

## License

[MIT](LICENSE). The name and the logo are covered by [TRADEMARKS.md](TRADEMARKS.md).
