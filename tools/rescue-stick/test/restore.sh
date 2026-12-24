#!/bin/bash
# The whole way in QEMU: a server takes the image of a small Linux that starts, the rescue stick
# writes it back onto an empty disk of the same size and onto a larger one, and the computer then
# starts from the written disk. On the way the server is away for a while, and a code with another
# certificate's fingerprint is typed. Needs Docker and /dev/kvm; no privileged container, so no
# disk of the machine it runs on can be seen.
#
#   bash tools/rescue-stick/test/restore.sh <folder of build.sh, made with the agent>
#
# Pictures and logs go to <folder>/restore/. Look at the pictures.
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
repo=$(cd "$here/../../.." && pwd)
[ $# = 1 ] && [ -f "$1/hangar-backup-rescue-amd64.iso" ] || { sed -n '2,10s/^# \{0,1\}//p' "$0" >&2; exit 2; }
out=$(cd "$1" && pwd)
name=hb-e-restore
export MSYS2_ARG_CONV_EXCL='*'

mkdir -p "$out/restore/programs"
(cd "$repo" \
  && docker build -f server/Dockerfile -t "$name-server" . \
  && docker build -f server/Dockerfile --target linux-agent --output "type=local,dest=$out/restore/programs" .)
server=$(docker create "$name-server")
(cd "$out/restore/programs" && docker cp -q "$server:/usr/local/bin/hangar-backup-server" .)
docker rm "$server" > /dev/null

(cd "$here/.." && docker buildx build --platform linux/amd64 --target test --load -t "$name-qemu" .)
docker buildx build --platform linux/amd64 --load -t "$name" - <<DOCKERFILE
FROM $name-qemu
RUN apt-get update -q && apt-get install -y -q linux-image-amd64 initramfs-tools shim-signed \
      grub-efi-amd64-signed busybox-static mtools tesseract-ocr tesseract-ocr-eng
DOCKERFILE

container=$(docker create --name "$name-run" --network none --device /dev/kvm \
  --entrypoint python3 "$name" -B /work/test/restore.py /work/image.iso /work/programs /work/results)
trap 'docker rm -f "$container" > /dev/null' EXIT
rm -rf "${out:?}/restore/results"
mkdir -p "$out/restore/results"
# Copied to a path that does not exist, `docker cp` makes the folder itself, with this content.
staging=$(mktemp -d "$out/restore/.staging.XXXXXX")
cp -r "$here" "$staging/test"
(cd "$staging" && docker cp -q . "$container:/work")
rm -r "${staging:?}"
(cd "$out" \
  && docker cp -q hangar-backup-rescue-amd64.iso "$container:/work/image.iso" \
  && docker cp -q restore/programs "$container:/work/programs" \
  && docker cp -q restore/results "$container:/work/results")
result=0
docker start -a "$container" || result=$?
(cd "$out/restore" && docker cp -q "$container:/work/results/." results)
exit $result
