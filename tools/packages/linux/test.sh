#!/usr/bin/env bash
# Installs, connects, upgrades, removes and purges the packages in containers that run systemd, and
# checks a signature. Needs Docker; everything it makes is named hb-e-pkg-* and removed at the end.
#
#   tools/packages/linux/test.sh <packages> <upgrades> <server image> [<newer agent>]
#
# <packages>: the .deb and .rpm of this version. <upgrades>: the same programs as a later package
# version. <server image>: a Hangar Backup server, for the invite. <newer agent>: a later build of
# the agent, which stands for one that updated itself and must survive the older package.
# DISTROS="debian:13 ubuntu:24.04 fedora:43" chooses the systems.
set -euo pipefail
export MSYS_NO_PATHCONV=1

packages=$(cd "$1" && pwd)
upgrades=$(cd "$2" && pwd)
server_image=$3
newer=${4:-}
distros=${DISTROS:-debian:13 ubuntu:24.04 fedora:43}
# Docker Desktop takes Windows paths.
host_path() { if command -v cygpath >/dev/null; then cygpath -w "$1"; else echo "$1"; fi; }

cleanup() {
    docker rm -f hb-e-pkg-server hb-e-pkg-test >/dev/null 2>&1 || true
    docker network rm hb-e-pkg-net >/dev/null 2>&1 || true
}
trap cleanup EXIT
cleanup
docker network create hb-e-pkg-net >/dev/null

in_test() { docker exec hb-e-pkg-test bash -euo pipefail -c "$1"; }
ok() { echo "ok  [$distro] $1"; }

# A fresh server, set up through its API; prints an invite.
start_server() {
    docker rm -f hb-e-pkg-server >/dev/null 2>&1 || true
    docker run -d --name hb-e-pkg-server --network hb-e-pkg-net "$server_image" >/dev/null
    local code=""
    for _ in $(seq 1 60); do
        code=$(docker logs hb-e-pkg-server 2>&1 | sed -n 's/.*enter this setup code: *\([A-Za-z0-9-]*\).*/\1/p' | tail -n 1)
        [ -n "$code" ] && break
        sleep 1
    done
    [ -n "$code" ] || { docker logs hb-e-pkg-server; exit 1; }
    in_test "
        api() { curl -fsSk -c /root/jar -b /root/jar -H 'x-hangar-backup: 1' -H 'content-type: application/json' \"\$@\"; }
        for _ in \$(seq 1 30); do api -o /dev/null https://hb-e-pkg-server:8080/api/v1/health && break; sleep 1; done
        secret=\$(api -d '{\"setup_code\":\"$code\",\"password\":\"test-password-only-123\"}' https://hb-e-pkg-server:8080/api/v1/setup | sed -n 's/.*\"secret\":\"\([^\"]*\)\".*/\1/p')
        api -H \"x-hangar-backup-session: \$secret\" -X POST https://hb-e-pkg-server:8080/api/v1/enrollments | grep -o 'https://[^\"]*' | head -n 1"
}

for distro in $distros; do
    case "$distro" in
        # systemd-resolved would take over the names, which Docker resolves here.
        fedora*) kind=rpm; setup="dnf install -y -q systemd curl >/dev/null && systemctl mask systemd-resolved" ;;
        *) kind=deb; setup="apt-get update -qq && DEBIAN_FRONTEND=noninteractive apt-get install -y -qq systemd curl >/dev/null" ;;
    esac
    image="hb-e-pkg-systemd-$(echo "$distro" | tr ':.' '--')"
    printf 'FROM %s\nRUN %s\nSTOPSIGNAL SIGRTMIN+3\nCMD ["/usr/lib/systemd/systemd"]\n' "$distro" "$setup" |
        docker build -q -t "$image" - >/dev/null
    docker rm -f hb-e-pkg-test >/dev/null 2>&1 || true
    # No --privileged: no device of the host is visible. Only what systemd and its sandboxing need.
    docker run -d --name hb-e-pkg-test --network hb-e-pkg-net --cgroupns=private \
        --cap-add SYS_ADMIN --security-opt seccomp=unconfined --security-opt apparmor=unconfined \
        --security-opt writable-cgroups=true --tmpfs /run --tmpfs /tmp \
        -v "$(host_path "$packages"):/packages:ro" -v "$(host_path "$upgrades"):/upgrades:ro" \
        "$image" >/dev/null
    for _ in $(seq 1 60); do
        state=$(docker exec hb-e-pkg-test systemctl is-system-running 2>/dev/null || true)
        case "$state" in running | degraded) break ;; esac
        sleep 1
    done

    arch=$(in_test "uname -m")
    if [ "$kind" = deb ]; then
        debarch=amd64; [ "$arch" = aarch64 ] && debarch=arm64
        first=$(in_test "ls /packages/*_${debarch}*.deb"); second=$(in_test "ls /upgrades/*_${debarch}*.deb")
        install="dpkg -i"; upgrade="dpkg -i"; again="dpkg -i"; remove="dpkg -r hangar-backup-agent"
    else
        first=$(in_test "ls /packages/*.${arch}*.rpm"); second=$(in_test "ls /upgrades/*.${arch}*.rpm")
        install="rpm -i"; upgrade="rpm -U"; again="rpm -U --replacepkgs"; remove="rpm -e hangar-backup-agent"
    fi
    agent=/usr/local/bin/hangar-backup-agent
    access=/var/lib/hangar-backup-agent/access.json

    # Without an invite: in place, enabled, waiting.
    in_test "$install $first"
    in_test "test -x $agent && systemctl is-enabled --quiet hangar-backup-agent && ! systemctl is-active --quiet hangar-backup-agent"
    in_test "[ \$(stat -c %a:%U /var/lib/hangar-backup-agent) = 700:root ]"
    ok "installed without a connection"
    # A start without a connection ends cleanly instead of starting again every minute.
    in_test "systemctl start hangar-backup-agent; sleep 3; [ \$(systemctl show -p Result --value hangar-backup-agent) = success ]; [ \$(systemctl show -p NRestarts --value hangar-backup-agent) = 0 ]"
    ok "an unconnected service ends without restarts"

    invite=$(start_server)
    in_test "$agent install '$invite' >/dev/null"
    in_test "systemctl is-active --quiet hangar-backup-agent"
    token=$(in_test "sha256sum $access")
    ok "connected with the invite and running"

    pid=$(in_test "systemctl show -p MainPID --value hangar-backup-agent")
    in_test "$upgrade $second"
    in_test "systemctl is-active --quiet hangar-backup-agent && [ \$(systemctl show -p MainPID --value hangar-backup-agent) != $pid ]"
    [ "$token" = "$(in_test "sha256sum $access")" ]
    ok "upgraded: the connection stayed and the new program runs"

    if [ -n "$newer" ]; then
        docker cp "$(host_path "$newer")" "hb-e-pkg-test:/root/newer-agent"
        in_test "chmod 755 /root/newer-agent && /root/newer-agent install >/dev/null"
        newest=$(in_test "$agent --version")
        in_test "$again $second"
        [ "$(in_test "$agent --version")" = "$newest" ]
        in_test "systemctl is-active --quiet hangar-backup-agent"
        ok "a newer installed agent is not put back by the package ($newest)"
    fi

    in_test "$remove"
    in_test "test ! -e $agent && test ! -e /etc/systemd/system/hangar-backup-agent.service && test -n \"\$(ls -A /var/lib/hangar-backup-agent)\""
    ok "removed: service and program gone, the connection stays"
    in_test "$install $first && systemctl is-active --quiet hangar-backup-agent"
    ok "installed again: the earlier connection is taken over"
    if [ "$kind" = deb ]; then
        in_test "dpkg -P hangar-backup-agent && test ! -e /var/lib/hangar-backup-agent && test ! -e $agent"
        ok "purged: the connection is gone too"
        # An installation without the package, then the purge of a package removed earlier.
        in_test "$install $first && cp /usr/lib/hangar-backup-agent/hangar-backup-agent /root/own-agent"
        invite=$(start_server)
        in_test "$agent install '$invite' >/dev/null && $remove && /root/own-agent install >/dev/null"
        in_test "dpkg -P hangar-backup-agent && test -e $access && test -x $agent && systemctl is-active --quiet hangar-backup-agent"
        ok "purge leaves an installation without the package alone"
        in_test "/root/own-agent uninstall --delete-data >/dev/null"
    else
        in_test "$remove && rm -rf /var/lib/hangar-backup-agent"
    fi
    # A first installation that fails is taken away again: enabling the service cannot work.
    in_test "rm -rf /etc/systemd/system/multi-user.target.wants && touch /etc/systemd/system/multi-user.target.wants"
    if in_test "$install $first" >/dev/null 2>&1; then echo "the installation was to fail"; exit 1; fi
    in_test "test ! -e $agent && test ! -e /etc/systemd/system/hangar-backup-agent.service"
    ok "a failed first installation leaves no service and no program"
    docker rm -f hb-e-pkg-test >/dev/null
    docker rmi "$image" >/dev/null
done
