#!/usr/bin/env bash
# Stops a release before anything is built (release.yml, job `version`): the tagged commit is part
# of main, no release and no image of this version exist yet, and the rescue stick's Debian is at
# most 30 days old. A tag that is set again after a failure in front of the image passes.
#
#   TAG=vX.Y.Z VERSION=X.Y.Z IMAGE=ghcr.io/<owner>/<name> GITHUB_REPOSITORY=<owner>/<repo> \
#     GITHUB_ACTOR=<name> GH_TOKEN=<token> bash tools/packages/check_release.sh
set -euo pipefail
: "${TAG:?}" "${VERSION:?}" "${IMAGE:?}" "${GITHUB_REPOSITORY:?}" "${GITHUB_ACTOR:?}" "${GH_TOKEN:?}"
api=${GITHUB_API_URL:-https://api.github.com}
max_days=30

stop() { echo "::error::$1"; exit 1; }
# The HTTP status of a request. A request that does not get through ends the script.
status() { curl --silent --show-error --retry 3 --max-time 60 -o "$answer" -w '%{http_code}' "$@"; }
answer=$(mktemp)
trap 'rm -f "$answer"' EXIT

found=0
git merge-base --is-ancestor HEAD refs/remotes/origin/main || found=$?
case $found in
  0) ;;
  1) stop "the commit of $TAG is not part of main" ;;
  *) stop "git cannot tell whether $TAG is part of main" ;;
esac

code=$(status -H "Authorization: Bearer $GH_TOKEN" -H "Accept: application/vnd.github+json" \
  "$api/repos/$GITHUB_REPOSITORY/releases/tags/$TAG")
case $code in
  404) ;;
  200) stop "there is a release $TAG already: take a new version number" ;;
  *) stop "GitHub answered $code when asked for the release $TAG" ;;
esac

repository=${IMAGE#ghcr.io/}
code=$(status -u "$GITHUB_ACTOR:$GH_TOKEN" \
  "https://ghcr.io/token?service=ghcr.io&scope=repository:$repository:pull")
[ "$code" = 200 ] || stop "ghcr.io answered $code when asked for access to $repository"
token=$(jq -er .token "$answer")
types="application/vnd.oci.image.index.v1+json, application/vnd.docker.distribution.manifest.list.v2+json"
types="$types, application/vnd.oci.image.manifest.v1+json, application/vnd.docker.distribution.manifest.v2+json"
code=$(status --head -H "Authorization: Bearer $token" -H "Accept: $types" \
  "https://ghcr.io/v2/$repository/manifests/$VERSION")
case $code in
  404) ;;
  200) stop "the image $IMAGE:$VERSION exists already: take a new version number" ;;
  *) stop "ghcr.io answered $code when asked for the image $IMAGE:$VERSION" ;;
esac

snapshot=$(sed -n 's/^ARG SNAPSHOT=\([0-9]\{8\}\)T[0-9]\{6\}Z$/\1/p' tools/rescue-stick/Dockerfile)
[ -n "$snapshot" ] || stop "no SNAPSHOT in tools/rescue-stick/Dockerfile"
days=$(( ($(date -u +%s) - $(date -u -d "$snapshot" +%s)) / 86400 ))
[ "$days" -le "$max_days" ] ||
  stop "the rescue stick's Debian is $days days old, more than $max_days: raise SNAPSHOT (tools/rescue-stick/README.md)"
echo "ok  $TAG is on main, unpublished, the stick's Debian is $days days old"
