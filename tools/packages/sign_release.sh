#!/usr/bin/env bash
# Writes `<program>.sig` beside each program of a release, as the example `sign-release` of the
# protocol crate does, byte for byte, but with the OpenSSL (3.0 or newer) of the machine: in the
# release the private key meets no program that was built there.
#
#   HANGAR_BACKUP_SIGNING_KEY=<64 hex digits> HANGAR_BACKUP_UPDATE_KEY=<public keys> \
#     bash tools/packages/sign_release.sh X.Y.Z <program>...
#
# What is signed is `SignedProgram::message` (crates/hangar-backup-protocol/src/ease.rs).
set -euo pipefail
export LC_ALL=C

stop() { echo "sign_release: $1" >&2; exit 1; }
seed=${HANGAR_BACKUP_SIGNING_KEY:-}
[[ $seed =~ ^[0-9a-fA-F]{64}$ ]] || stop "the signing key is not 64 hex digits"
[ $# -ge 2 ] || stop "usage: sign_release.sh X.Y.Z <program>..."
version=$1
shift
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || stop "$version is no version X.Y.Z"

umask 077
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
# The seed in the frame of PKCS #8 for Ed25519 (RFC 8410). printf is part of the shell, so the key
# is in no list of processes.
# shellcheck disable=SC2001,SC2059
printf "$(sed 's/../\\x&/g' <<< "302e020100300506032b657004220420$seed")" > "$work/key.der"
openssl pkey -inform DER -in "$work/key.der" -pubout -outform DER -out "$work/public.der"
public=$(tail -c 32 "$work/public.der" | od -A n -v -t x1 | tr -d ' \n')
case ",$(tr -d ' ' <<< "${HANGAR_BACKUP_UPDATE_KEY:-}")," in
  *",$public,"*) ;;
  *) stop "the signing key does not belong to HANGAR_BACKUP_UPDATE_KEY" ;;
esac

for file in "$@"; do
  name=${file##*/}
  [[ $name =~ ^hangar-backup-(agent|tray)-(windows|linux|macos)-(x86_64|aarch64)(\.exe)?$ ]] ||
    stop "$name is no program of a release"
  size=$(wc -c < "$file" | tr -d ' ')
  [ "$size" -ge 1 ] && [ "$size" -le $((256 * 1024 * 1024)) ] || stop "$name is empty or too large"
  sha256=$(sha256sum < "$file" | cut -c 1-64)
  printf 'hangar-backup program 1\n%s\n%s\n%s\n%s\n' "$name" "$version" "$size" "$sha256" > "$work/message"
  openssl pkeyutl -sign -rawin -keyform DER -inkey "$work/key.der" -in "$work/message" -out "$work/signature"
  signature=$(od -A n -v -t x1 "$work/signature" | tr -d ' \n')
  [ ${#signature} = 128 ] || stop "OpenSSL made no Ed25519 signature"
  printf '{"name":"%s","version":"%s","size":%s,"sha256":"%s","signature":"%s"}' \
    "$name" "$version" "$size" "$sha256" "$signature" > "$file.sig"
  chmod 644 "$file.sig"
  echo "signed $name $version"
done
