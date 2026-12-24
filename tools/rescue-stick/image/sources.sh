#!/bin/bash
# Packs the source code of everything Debian made on the stick: hangar-backup-rescue-amd64.sources.tar.
# Runs in the Dockerfile, after the image.
#
#   sources.sh <list of iso.sh> <folder for the archive> <bytes from which it is cut into parts>
#
# All packages, not only those under the GPL: a package mixes licenses, and no field says reliably
# which of them ask for the source.
set -euo pipefail
list=$1 out=$2 limit=$3
stick=/stick
name=hangar-backup-rescue-amd64.sources
tree=/work/$name
mkdir -p "$tree/packages" "$out"
epoch=$(date -u -d "$(sed -E 's/^(....)(..)(..)T(..)(..)(..)Z$/\1-\2-\3 \4:\5:\6/' <<< "$SNAPSHOT")" +%s)

# Source package and version of each package, and of what was built into it (as "glibc (= 2.41-12)").
awk -F '\t' '
  $1 == "package" && $2 == "version" { inside = 1; next }
  inside && $0 == "" { exit }
  inside {
    print $4 "\t" $5
    count = split($6, used, ", *")
    for (i = 1; i <= count; i++)
      if (match(used[i], /[^ ]+ \(= [^)]+\)/)) {
        split(substr(used[i], RSTART, RLENGTH - 1), pair, / \(= /)
        print pair[1] "\t" pair[2]
      }
  }' "$list" | LC_ALL=C sort -u > /work/wanted
[ -s /work/wanted ] || { echo "no packages in $list" >&2; exit 1; }

sed 's/^deb /deb-src /' /etc/apt/sources.list > /etc/apt/sources.list.d/sources.list
apt-get update -q
(cd /var/lib/apt/lists && sha256sum --strict -c /etc/apt/releases.sha256)
cd "$tree/packages"
# apt checks every file against the signed index of the archive.
sed 's/\t/=/' /work/wanted | xargs apt-get source -q --only-source --download-only -o APT::Sandbox::User=root

# Once more from the files themselves: each wanted version is there, complete, with the checksums of
# its description, and nothing else.
field() { sed -nE "/^$1: */{s///p;q}" "$2"; }
for file in *.dsc; do
  printf '%s\t%s\n' "$(field Source "$file")" "$(field Version "$file")" >> /work/found
  sed -n '/^Checksums-Sha256:/,/^[^ ]/s/^ \([0-9a-f]\{64\}\) [0-9]* \(.*\)$/\1  \2/p' "$file" > /work/sums
  [ -s /work/sums ] || { echo "no checksums in $file" >&2; exit 1; }
  sha256sum --quiet --strict -c /work/sums
  echo "$file" >> /work/named
  cut -c 67- /work/sums >> /work/named
done
diff /work/wanted <(LC_ALL=C sort -u /work/found) >&2 || { echo "not the sources of the stick" >&2; exit 1; }
diff <(LC_ALL=C sort -u /work/named) <(find . -type f -printf '%P\n' | LC_ALL=C sort) >&2 \
  || { echo "files that belong to no package" >&2; exit 1; }

# The scripts that put the packages together, and what this archive is.
mkdir "$tree/rescue-stick"
cp -r $stick/. "$tree/rescue-stick/"
cp /input/LICENSE "$tree/rescue-stick/LICENSE"
cp "$list" "$tree/SOURCES.txt"
cat > "$tree/README.txt" <<EOF
Source code of the Hangar Backup rescue stick $(cat /input/version)

packages/      source packages of Debian for everything on the stick, unchanged; unpack one with
               dpkg-source -x packages/<name>.dsc
rescue-stick/  the scripts that make the stick out of Debian's packages, see its README.md
SOURCES.txt    which package on the stick comes from which source package
SHA256SUMS     checksums of all files

The source code of Hangar Backup itself, under the MIT License:
https://github.com/feoren/hangar-backup
EOF
(cd "$tree" && find . -type f ! -name SHA256SUMS -printf '%P\0' | LC_ALL=C sort -z | xargs -0 sha256sum > SHA256SUMS)

cd "$out"
tar --sort=name --mtime="@$epoch" --owner=0 --group=0 --numeric-owner --mode=u=rwX,go=rX --format=gnu \
  -cf $name.tar -C /work $name
size=$(stat -c %s $name.tar)
echo "$name.tar: $size bytes, $(wc -l < /work/wanted) source packages"
if [ "$size" -ge "$limit" ]; then
  # Put together again with: cat hangar-backup-rescue-amd64.sources.tar.* > hangar-backup-rescue-amd64.sources.tar
  split -b "$limit" -d -a 2 --numeric-suffixes=1 $name.tar $name.tar.
  rm $name.tar
fi
cp "$list" $name.txt
sha256sum $name.txt $name.tar* > $name.sha256
touch -d "@$epoch" ./*
