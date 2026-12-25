#!/bin/sh
# All hardening tests that need Docker or root, in one call, the parts side by side:
#   sh tools/hardening/run.sh
# Full disks of the server and of the computer (tmpfs), a FAT stick on a loop device and sshfs.
# Everything it makes is named hb-e-* and removed at the end; KEEP=1 keeps the image and the build
# cache, so the next call only takes as long as the tests (the first one builds for some minutes).
# ONLY="usb sshfs" runs just these parts.
set -eu
# Git Bash would turn the paths inside containers into Windows paths.
export MSYS_NO_PATHCONV=1
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && { pwd -W 2>/dev/null || pwd; })
logs="$root/tests/.tmp/hardening"
# The server embeds web/dist; these tests never ask for a page, an empty folder is enough.
mkdir -p "$logs" "$root/web/dist"

cleanup() {
    docker ps -aq --filter name=hb-e-hard- --filter name=hb-e-sshd | xargs -r docker rm -f >/dev/null
    docker network rm hb-e-net >/dev/null 2>&1 || true
    docker volume rm hb-e-tmp hb-e-keys >/dev/null 2>&1 || true
    if [ "${KEEP:-0}" != 1 ]; then
        docker volume rm hb-e-target hb-e-cargo >/dev/null 2>&1 || true
        docker image rm hb-e-runner >/dev/null 2>&1 || true
    fi
}
trap cleanup EXIT INT TERM

docker build -q -t hb-e-runner "$root/tools/hardening" >/dev/null
mounts="-v $root:/src:ro -v hb-e-tmp:/src/tests/.tmp -v hb-e-target:/target"

echo "building the tests"
docker run --rm --name hb-e-hard-build $mounts -v hb-e-cargo:/usr/local/cargo/registry \
    -w /src -e CARGO_TARGET_DIR=/target hb-e-runner sh -ec '
    cargo test --locked -p hangar-backup-agent --test small_disk --test removable --no-run \
        --message-format=short 2>&1 | tee /tmp/build
    mkdir -p /target/hardening
    for name in small_disk removable; do
        built=$(sed -n "s|.*Executable tests/$name.rs (\(.*\))|\1|p" /tmp/build)
        cp "$built" "/target/hardening/$name"
    done'

parts=""
start() {
    part=$1
    shift
    case " ${ONLY:-$part} " in *" $part "*) ;; *) return 0 ;; esac
    parts="$parts $part"
    docker run --rm --name "hb-e-hard-$part" $mounts "$@" >"$logs/$part.log" 2>&1 &
    eval "pid_$part=$!"
}
small() {
    part=$1
    test=$2
    shift 2
    start "$part" "$@" hb-e-runner /target/hardening/small_disk --ignored --exact "$test" --nocapture
}
server_disk="--tmpfs /small:size=96m -e HB_SMALL_SERVER=/small"
reserve_disk="--tmpfs /reserve:size=1200m -e HB_RESERVE_SERVER=/reserve"
target_disk="--tmpfs /target-disk:size=32m -e HB_SMALL_TARGET=/target-disk"
small enospc the_operating_system_refuses_a_write_of_the_server $server_disk
small reserve the_server_stops_at_its_reserve_of_a_real_disk $reserve_disk
small delete_reserve what_is_deleted_makes_room_when_backups_stopped_at_the_reserve $reserve_disk
small delete_none the_server_lives_through_a_disk_with_no_byte_left $server_disk
small restore a_restore_onto_a_full_disk_keeps_what_was_there $target_disk
small image an_image_written_onto_a_full_disk_keeps_the_file_that_was_there $target_disk
small restore_many many_small_files_onto_a_full_disk_leave_nothing_half_written $target_disk

start usb --privileged hb-e-runner sh /src/tools/hardening/usb.sh

docker network create hb-e-net >/dev/null
docker run --rm -v hb-e-keys:/keys hb-e-runner ssh-keygen -q -t ed25519 -N "" -f /keys/id
docker run -d --name hb-e-sshd --network hb-e-net -v hb-e-keys:/keys:ro hb-e-runner sh -ec '
    ssh-keygen -A >/dev/null
    mkdir -p /run/sshd /srv /root/.ssh
    cp /keys/id.pub /root/.ssh/authorized_keys
    chmod 700 /root/.ssh
    exec /usr/sbin/sshd -D -e' >/dev/null
start sshfs --network hb-e-net --device /dev/fuse --cap-add SYS_ADMIN \
    --security-opt apparmor:unconfined -v hb-e-keys:/keys:ro hb-e-runner sh /src/tools/hardening/sshfs.sh

failed=0
for part in $parts; do
    eval "pid=\$pid_$part"
    if wait "$pid"; then
        echo "ok      $part"
    else
        echo "FAILED  $part  (tests/.tmp/hardening/$part.log)"
        grep -A6 "panicked at" "$logs/$part.log" || tail -5 "$logs/$part.log"
        failed=1
    fi
    grep "MEASURED" "$logs/$part.log" || true
done
exit $failed
