#!/bin/bash
# Builds the rescue stick. Needs Docker and nothing else; no privileged container.
#
#   bash tools/rescue-stick/build.sh --agent <hangar-backup-agent for linux x86_64> \
#        --version 0.2.0 --out <folder> [--sources]
#
# --test-program instead of --agent takes test/program.sh, which looks at the system from inside;
# such an image is for test.sh only. --sources adds hangar-backup-rescue-amd64.sources.tar, the
# source code of Debian's packages on the stick, about 1 GB: publish it together with the image.
# BUILDX_BUILDER chooses the builder, as always with Docker.
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
agent='' version='' out='' sources=''
while [ $# -gt 0 ]; do
  case $1 in
    --agent) agent=$2; shift 2 ;;
    --test-program) agent=$here/test/program.sh; shift ;;
    --version) version=$2; shift 2 ;;
    --out) out=$2; shift 2 ;;
    --sources) sources=1; shift ;;
    *) echo "unknown: $1" >&2; exit 2 ;;
  esac
done
[ -f "$agent" ] && [ -n "$out" ] || { sed -n '2,10s/^# \{0,1\}//p' "$0" >&2; exit 2; }
[[ $version =~ ^[0-9A-Za-z][0-9A-Za-z.+-]*$ ]] || { echo "not a version: $version" >&2; exit 2; }
if [ "$agent" != "$here/test/program.sh" ]; then
  # An x86-64 program: a script or the program of another system would only fail on the console.
  [ "$(od -A n -t x1 -N 4 "$agent" | tr -d ' ')$(od -A n -t x1 -j 18 -N 2 "$agent" | tr -d ' ')" = 7f454c463e00 ] \
    || { echo "not a Linux program for x86_64: $agent" >&2; exit 2; }
fi

mkdir -p "$out"
input=$(mktemp -d "$out/.input.XXXXXX")
trap 'rm -r "${input:?}"' EXIT
cp "$agent" "$input/hangar-backup-agent"
cp "$here/../../LICENSE" "$here/../../THIRD_PARTY_LICENSES.md" "$input/"
echo "$version" > "$input/version"
make() {
  docker buildx build --target "$1" --platform linux/amd64 --build-context "input=$input" \
    --output "type=local,dest=$out" "$here"
}
make iso
if [ -n "$sources" ]; then make sources; fi
