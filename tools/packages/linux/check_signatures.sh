#!/usr/bin/env bash
# Verifies the GPG signatures of the packages in a folder against one public key, in containers:
# rpm checks its own, a .deb carries an `_gpgorigin` member over its three parts.
#   tools/packages/linux/check_signatures.sh <packages> <public key, armored>
set -euo pipefail
export MSYS_NO_PATHCONV=1

packages=$(cd "$1" && pwd)
key=$(cd "$(dirname "$2")" && pwd)/$(basename "$2")
host_path() { if command -v cygpath >/dev/null; then cygpath -w "$1"; else echo "$1"; fi; }
mounts=(-v "$(host_path "$packages"):/packages:ro" -v "$(host_path "$key"):/key.asc:ro")

docker run --rm "${mounts[@]}" fedora:43@sha256:f01112b9a1f1d0504ad962d9adfa401425033f8ab067e0a821904ebdde5b8ca5 bash -euc '
    rpm --import /key.asc
    for package in /packages/*.rpm; do
        checked=$(rpm -Kv "$package")
        grep -qi "signature.*: OK" <<<"$checked" || { echo "$checked"; exit 1; }
        echo "ok  signature of $(basename "$package")"
    done'

docker run --rm "${mounts[@]}" debian:13@sha256:db311a288aef4e4e0a3c2c1de9a948150774c7a16ac449fc117c899faff8902c bash -euc '
    apt-get update -qq && apt-get install -y -qq gpg binutils >/dev/null
    gpg --quiet --import /key.asc
    for package in /packages/*.deb; do
        work=$(mktemp -d) && cd "$work" && ar x "$package"
        cat debian-binary control.tar.* data.tar.* | gpg --quiet --verify _gpgorigin -
        echo "ok  signature of $(basename "$package")"
    done'
