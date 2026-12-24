#!/bin/bash
# Starts the rescue stick in QEMU: UEFI with Secure Boot and Microsoft's keys, and BIOS, each from a
# USB stick and from a DVD. Needs Docker and /dev/kvm. The disks it sees are files in the container.
#
#   bash tools/rescue-stick/test.sh <folder of build.sh> [--real] [case ...]
#
# The folder has to hold an image made with --test-program; with --real one that holds the agent,
# of which only the start is checked. Pictures and logs go to <folder>/test/.
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
[ $# -ge 1 ] && [ -f "$1/hangar-backup-rescue-amd64.iso" ] || { sed -n '2,8s/^# \{0,1\}//p' "$0" >&2; exit 2; }
out=$1
shift
name=${RESCUE_TEST_NAME:-hangar-backup-rescue-test}
export MSYS2_ARG_CONV_EXCL='*' # Git Bash would turn /dev/kvm into a Windows path

(cd "$out" && sha256sum -c hangar-backup-rescue-amd64.sha256)
(cd "$here" && docker buildx build --platform linux/amd64 --target test --load -t "$name" .)
container=$(docker create --name "$name" --network none --device /dev/kvm "$name" /image.iso /results "$@")
trap 'docker rm -f "$container" > /dev/null' EXIT
mkdir -p "$out/test"
(cd "$out" \
  && sed -n '1s/^Hangar Backup rescue stick //p' hangar-backup-rescue-amd64.sources.txt > test/version \
  && docker cp -q hangar-backup-rescue-amd64.iso "$container:/image.iso" \
  && docker cp -q test/. "$container:/results")
result=0
docker start -a "$container" || result=$?
(cd "$out" && docker cp -q "$container:/results/." test)
exit $result
