# Contributing to Hangar Backup

Thanks for your interest. Bug reports, ideas and pull requests are welcome, in English.
Everyone taking part follows the [Code of Conduct](CODE_OF_CONDUCT.md).

For larger changes, open an issue first so we can agree on the approach. Decisions are recorded in
[`docs/wiki`](docs/wiki/index.md).

## Layout

| Folder | What |
| --- | --- |
| `crates/hangar-backup-protocol` | wire types shared by server and agent |
| `crates/hangar-backup-tls` | TLS client that accepts exactly the server's own certificate |
| `crates/hangar-backup-disk` | partition table of a disk, shared by server and agent |
| `server` | server (Rust, axum) and its `Dockerfile` |
| `agent` | agent for Windows, Linux and macOS (Rust) |
| `tray` | icon beside the clock for Windows and macOS (Rust) |
| `web` | web interface (React, TypeScript), embedded in the server |

## Development

You need Rust (the version in `rust-toolchain.toml` installs itself), Node.js 24 and pnpm; Docker
only for the image. Build the web interface once first: the server embeds `web/dist`.

```sh
cd web && pnpm install && pnpm build && cd ..
cargo run -p hangar-backup-server     # https://localhost:8080
cd web && pnpm dev                    # http://localhost:1430, with the server above
```

The server creates `data/` and `config/` in the folder it is started in, both git-ignored.

The whole check suite must pass before a pull request is merged:

```sh
cd web && pnpm format:check && pnpm lint && pnpm test && pnpm build && cd ..
(cd web && pnpm exec prettier --check ../tray/src/window ../tray/tests) && node --test 'tray/tests/*.test.mjs'
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
python -B -m unittest discover tools
```

A change to the server should also pass `docker build -f server/Dockerfile .` After a change of the
server's or the web interface's dependencies run `python tools/licenses.py`: the image carries the
license texts of everything in it.

After a visible change, build the web interface and run `pnpm readme:shots` in `web/`: it renders the
screenshots of the README into `docs/images/` with invented data, in a headless Edge or Chrome.

## Signing a release

Agents replace themselves only with a program that the release key signed. The key is an Ed25519
seed of 32 bytes in hex, such as from `openssl rand -hex 32`. It never lies on a server.

```sh
export HANGAR_BACKUP_SIGNING_KEY_FILE=<file with the private key, kept offline>
cargo run -p hangar-backup-protocol --example sign-release -- public-key   # the other half
cargo run -p hangar-backup-protocol --example sign-release -- X.Y.Z <programs>...
```

For releases from `.github/workflows/release.yml`, put the public half into the repository variable
`HANGAR_BACKUP_UPDATE_KEY` and the private one into the secret `HANGAR_BACKUP_SIGNING_KEY` of the
environment `release-signing`, not of the repository: limit that environment to tags `v*` and require
your approval, or everybody who can push a branch can read the key. The agents are then built with
the public key and every program gets a `<name>.sig`. Without the variable a release is built as
before, and its agents do not update themselves; the same goes for a pre-release such as
`v0.3.0-rc1`.

- **Spare key:** make a second key before the first signed release, keep it offline, and put both
  public halves into the variable, separated by a comma. When the first key is lost or stolen, the
  next release is signed with the spare one and built without the old one. Without a spare key the
  agents that are out have to be installed again.
- **One build per version:** a version that was signed is never built again. When a release fails
  after signing, the next try gets a new number.

## Guidelines

- **Commits:** [Conventional Commits](https://www.conventionalcommits.org), one logical change each.
- **Tests:** new behavior comes with a test; a bug gets a failing test first. A change to backing up
  is tested with a restore. Test files go under the git-ignored `tests/.tmp/`.
- **Rust:** no `unwrap`/`expect` outside tests unless an invariant is documented; `thiserror` in
  modules, `anyhow` only in the binaries; `unsafe` only with a `// SAFETY:` comment.
- **TypeScript:** `strict`, no `any`, no unchecked casts.
- **Wire types:** change `crates/hangar-backup-protocol`, `docs/http-api.md` and `web/src/api.ts`
  together.
- **Dependencies:** only with a reason: purpose, maintenance, license (MIT, Apache-2.0, BSD), size.
- **Texts:** every text of the interface goes into `web/src/i18n/`, in all 12 languages.

## License

By contributing you agree that your contribution is licensed under the [MIT License](LICENSE).
