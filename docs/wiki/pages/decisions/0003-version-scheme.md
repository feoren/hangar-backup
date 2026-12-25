---
title: "ADR 0003: Version scheme X.Y.Z-Build"
type: decision
status: accepted
superseded_by:
tags: [release, version, web]
sources: []
created: 2026-12-17
updated: 2026-12-25
---

# ADR 0003: Version scheme X.Y.Z-Build

## Context
The owner wants versions like those of Hangar, and a list of what is new in the web interface.

## Decision
- **Shown** as `X.Y.Z-Build`, for example `0.1.0-19`: by `--version` of server and agent, for a device
  and in the web interface. The image carries only `X.Y.Z`.
- **In the version files** (`Cargo.toml`, `Cargo.lock`, `web/package.json`) the commit of a release holds
  `X.Y.Z+Build`, because SemVer would take `-19` for a pre-release. `tools/release.py prepare` writes the
  number that its own commit will have, and the release build refuses a tag on a commit with another
  one. Between releases the files hold only `X.Y.Z`: the number would be wrong with the next commit.
  What is shown always comes from counting.
- **Build** is the number of commits of the source (`git rev-list --count HEAD`), so it names the
  source. `crates/hangar-backup-protocol/build.rs` puts it together, and server and agent use the one
  `VERSION` of that crate. Where the repository is missing, as in Docker, the environment variable
  `HANGAR_BACKUP_BUILD` gives the number. Without either, and in a shallow copy, there is only `X.Y.Z`:
  no number is better than a wrong one.
- **Everything published names the build (owner, 2026-12-25, the same for all Hangar products):** the
  title of the release, the file names of the packages, the release of the `.deb` and `.rpm`, and the
  version on the rescue stick. It counts from 0.2.0 on. Without it stay the Git tag `vX.Y.Z`, the tag
  of the image and the version inside MSI and macOS packages, which other programs read, and the
  programs and the stick, whose fixed file names carry no version at all.
- **X** changes with something incompatible, **Y** with features, **Z** with fixes. Every release raises
  one of them.
- **The code carries the upcoming version.** `Cargo.toml`, `web/package.json` and the first entry of
  `web/src/changelog.json` name it, the last without the build; a test compares them. The entry has no date until the release.
- `web/src/changelog.json` is the source of "What's new", in the 12 languages. The dialog opens by itself
  once after an update, with only the newest version unfolded.

## Consequences
- A change a user notices gets its line in the first entry of the changelog in the same commit.
- The server tells its version with the build number only to whoever is signed in. `X.Y.Z` stands in the
  changelog, which is part of the page everybody can load, as the source is public anyway. Agents need only the protocol version.
- Equal `X.Y.Z` with another build are different programs; peers compare the protocol, not this.
