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
| `crates/hangar-backup-export` | encrypted file a backup is taken along in, shared by server and agent |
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
cargo deny check                          # advisories and licenses, deny.toml
(cd web && pnpm audit --prod)             # advisories of what browsers get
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

For releases from `.github/workflows/release.yml`, do [Setting up the repository](#setting-up-the-repository)
in that order. The agents are then built with the public key and every program gets a `<name>.sig`,
made by `tools/packages/sign_release.sh` with the OpenSSL of the runner: the private key meets no
program that was built in the release. A version X.Y.Z without the variable
`HANGAR_BACKUP_UPDATE_KEY` does not release, unless the variable `HANGAR_BACKUP_ALLOW_NO_UPDATES` is
`true`; its agents then do not update themselves, and the release text says so. A pre-release such as
`v0.3.0-rc1` is never signed for updates.

- **Spare key:** make a second key before the first signed release, keep it offline, and put both
  public halves into the variable, separated by a comma. When the first key is lost or stolen, the
  next release is signed with the spare one and built without the old one. Without a spare key the
  agents that are out have to be installed again.
- **One build per version:** a version that was signed is never built again. When a release fails
  after signing, the next try gets a new number.
- **What stops a release at the start:** a tag whose commit is not on `main`, a version that has a
  release or an image already, and a rescue stick whose Debian (`SNAPSHOT`) is more than 30 days
  old. After a failure before the image was pushed, the tag can be set again, within the rule above.

### Setting up the repository

Only the owner can do this, on GitHub, once, before the first release. An environment that a workflow
names and nobody made is created empty and **without any protection**, so make them first.

1. **Settings → Environments → New environment**, for each of these: `release-publish`,
   `release-signing` (updates), and, for what you switch on, `release-signing-gpg`,
   `release-signing-apple`, `release-signing-signpath`. In each that signs: tick **Required
   reviewers** and name yourself (leave **Prevent self-review** off); `release-publish` needs none.
   In each: under **Deployment branches and tags** choose
   **Selected branches and tags** and add the **tag** rule `v*`, and untick **Allow administrators to
   bypass configured protection rules**.
2. In `release-signing` add the **environment secret** `HANGAR_BACKUP_SIGNING_KEY`, the private half
   of the first key. Never a repository secret: everybody who can push a branch could read it.
3. **Settings → Secrets and variables → Actions → Variables:** `HANGAR_BACKUP_UPDATE_KEY` = the public
   halves of the first and the spare key, separated by a comma. The spare key itself stays offline.
4. **Settings → Rules → Rulesets → New tag ruleset:** target tags `v*`; restrict creations, updates
   and deletions; bypass list: repository admin.
5. **New branch ruleset:** target the default branch; restrict deletions, block force pushes.
6. **Settings → General → Releases:** enable release immutability.
7. **Settings → Actions → General:** require actions to be pinned to a full-length commit SHA.

A release asks for an approval for each signing job. The image and the release follow without one.

## Signing the programs and packages

What users are told is in [docs/code-signing.md](docs/code-signing.md); mark it active when signing
starts.

Independent of the update key above. Each of the three is switched on by a repository **variable**;
its **secrets** belong in its own environment, `release-signing-gpg`, `release-signing-apple` or
`release-signing-signpath` ([Setting up the repository](#setting-up-the-repository)), never in the
repository. Without the variable the release goes on and file names and release text say
"unsigned". With the variable and a missing secret the release fails instead of shipping unsigned.
Each switched-on job asks for one approval. The jobs that are not switched on run in the environment
`release-unsigned`, which GitHub creates on first use and which holds nothing.

Sources read 2026-12-24; prices and conditions change, look again before you pay.

### Linux: GPG (free)

```sh
gpg --quick-generate-key "Hangar Backup releases" ed25519 sign 3y
gpg --armor --export-secret-keys "Hangar Backup releases"   # -> secret, keep a copy offline
gpg --fingerprint "Hangar Backup releases"                  # -> publish it on the website
```

Variable `HANGAR_BACKUP_GPG_SIGN` = `true`; secrets `HANGAR_BACKUP_GPG_KEY` (the armored private key)
and `HANGAR_BACKUP_GPG_PASSPHRASE`. Signed: the `.rpm` (own signature), the `.deb` (`_gpgorigin`,
which `apt` does not check by itself) and `SHA256SUMS` (`SHA256SUMS.asc`). Ed25519 and RSA keys
were checked on Fedora 43 and Debian 13; an old system may only know RSA (`rsa4096`).

### Windows: SignPath Foundation (free for open source)

Chosen over Azure Artifact Signing (formerly Trusted Signing): Artifact Signing issues public
certificates to individuals only in the USA and Canada (organizations also in the EU, UK and some
others), needs a paid Azure subscription and a monthly fee
([quickstart](https://learn.microsoft.com/en-us/azure/artifact-signing/quickstart),
[FAQ](https://learn.microsoft.com/en-us/azure/artifact-signing/faq)).
SignPath Foundation costs nothing ([conditions](https://signpath.org/terms.html)): OSI license, the
project already released, every signing request approved by hand, a code signing policy and privacy
statement on the project page, product name and version set in the programs. The certificate names
**SignPath Foundation** as publisher, not you. Apply at [signpath.org](https://signpath.org).

In SignPath: a project with two artifact configurations, `programs` (a zip of the four `.exe`) and
`packages` (a zip of the two `.msi`), each signing every file with Authenticode; connect the GitHub
repository as a trusted build system. Variables `HANGAR_BACKUP_SIGNPATH_ORGANIZATION_ID` (switches it
on), `HANGAR_BACKUP_SIGNPATH_PROJECT`, `HANGAR_BACKUP_SIGNPATH_POLICY`; secret
`HANGAR_BACKUP_SIGNPATH_TOKEN`. Two approvals per release: the programs, then the packages.

The installer that the server makes by appending an invite to the agent (ADR 0004) is no longer
signed as a file, because the appended bytes are not covered: Windows treats it as it does today.
The agent it installs has the invite stripped off and keeps its signature.

### macOS: Apple Developer ID and notarization (99 USD a year)

Join the [Apple Developer Program](https://developer.apple.com/programs/whats-included/), make the
certificates **Developer ID Application** and **Developer ID Installer**, export each as `.p12`, and
create an App Store Connect API key (`.p8`) for `notarytool`. Variable `HANGAR_BACKUP_APPLE_SIGN` =
`true`; secrets `HANGAR_BACKUP_APPLE_APPLICATION_P12` and `HANGAR_BACKUP_APPLE_INSTALLER_P12` (both
base64), `HANGAR_BACKUP_APPLE_P12_PASSWORD` (the same for both), `HANGAR_BACKUP_APPLE_API_KEY` (the
text of the `.p8`), `HANGAR_BACKUP_APPLE_API_KEY_ID`, `HANGAR_BACKUP_APPLE_API_ISSUER`.

### Order

Signing changes a program. So the release signs Windows and macOS programs first, packs them, and
only then makes the Ed25519 signature for updates: what an agent downloads is exactly what was signed.

### Building the packages here

```sh
python tools/packages/build.py linux --programs <folder> --out <folder> [--gpg-key <private key>]
python tools/packages/build.py msi --programs <folder> --out <folder> --arch x86_64
tools/packages/linux/test.sh <packages> <later packages> <server image> [<newer agent>]
```

`<folder>` holds the programs named as the server names them (`hangar-backup-agent-linux-x86_64`).
The tools are fetched pinned by version and SHA-256: nfpm 2.49.2 (MIT) and WiX 5.0.2 with its Util extension (MS-RL, needs a
.NET runtime; from version 6 on WiX asks a maintenance fee of those who earn money with it, so it is
not updated by itself). `.pkg` uses `pkgbuild` of macOS.

## Guidelines

- **Commits:** [Conventional Commits](https://www.conventionalcommits.org), one logical change each.
- **Tests:** new behavior comes with a test; a bug gets a failing test first. A change to backing up
  is tested with a restore. Test files go under the git-ignored `tests/.tmp/`.
- **Rust:** no `unwrap`/`expect` outside tests unless an invariant is documented; `thiserror` in
  modules, `anyhow` only in the binaries; `unsafe` only with a `// SAFETY:` comment.
- **TypeScript:** `strict`, no `any`, no unchecked casts.
- **Wire types:** change `crates/hangar-backup-protocol`, `docs/http-api.md` and `web/src/api.ts`
  together. `web/src/wire.ts` is made from the crate and never changed by hand; a test fails until it
  fits: `HANGAR_BACKUP_WRITE_WIRE=1 cargo test -p hangar-backup-protocol --test web_types`. The
  checks in `web/src` read it and do not compile once they no longer fit.
- **Dependencies:** only with a reason: purpose, maintenance, license (MIT, Apache-2.0, BSD), size.
- **Texts:** every text of the interface goes into `web/src/i18n/`, in all 12 languages.

## License

By contributing you agree that your contribution is licensed under the [MIT License](LICENSE).
