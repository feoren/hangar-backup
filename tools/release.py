"""Version and changelog for a release (docs/wiki/pages/decisions/0003-version-scheme.md).

    python tools/release.py prepare X.Y.Z   the version everywhere, today's date in the changelog
    python tools/release.py check           whether everything names one version and is dated
    python tools/release.py notes           the English lines of the newest entry as Markdown
    python tools/release.py next X.Y.Z      the upcoming version, with an empty changelog entry

`docker-compose.yml` and `.env.example` name the published image, so `next` leaves them alone.
The commit of a release names X.Y.Z+Build in the sources (ADR 0003): `prepare` counts itself in, so
its changes have to be the very next commit, and that commit gets the tag.
The tag starts `.github/workflows/release.yml`, which builds and publishes.
"""

import datetime
import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CHANGELOG = "web/src/changelog.json"
VERSION = r"\d+\.\d+\.\d+"
# What the code says about itself, and which image an installation pulls. One match each.
SOURCES = {
    "Cargo.toml": r'(?m)^(version = ")([^"]+)(")',
    "web/package.json": r'(?m)^(  "version": ")([^"]+)(")',
}
IMAGES = {
    "docker-compose.yml": r"(HANGAR_BACKUP_VERSION:-)([^}]+)(\})",
    ".env.example": r"(?m)^(# HANGAR_BACKUP_VERSION=)(\S+)()$",
}


class ReleaseError(Exception):
    pass


def read(root, name):
    return (root / name).read_text(encoding="utf-8")


def write(root, name, text):
    (root / name).write_text(text, encoding="utf-8", newline="\n")


def found(root, name, pattern):
    match = re.search(pattern, read(root, name))
    if match is None:
        raise ReleaseError(f"{name} names no version")
    return match[2]


def put(root, name, pattern, version):
    text = read(root, name)
    text, count = re.subn(pattern, rf"\g<1>{version}\g<3>", text, count=1)
    if count != 1:
        raise ReleaseError(f"{name} names no version")
    write(root, name, text)


def lock(root, version):
    """The packages of this workspace are the ones without a source."""
    pattern = r'(name = "hangar-backup-[^"]+"\nversion = ")([^"]+)(")(?!\nsource)'
    text, count = re.subn(pattern, rf"\g<1>{version}\g<3>", read(root, "Cargo.lock"))
    if count == 0:
        raise ReleaseError("Cargo.lock names no package of this workspace")
    write(root, "Cargo.lock", text)


def changelog(root):
    return json.loads(read(root, CHANGELOG))


def save_changelog(root, entries):
    write(root, CHANGELOG, json.dumps(entries, ensure_ascii=False, indent=2) + "\n")


def checked(version):
    if not re.fullmatch(VERSION, version):
        raise ReleaseError(f"{version} is no version X.Y.Z")
    return version


def next_build():
    """The build number of the next commit: the number of commits, with it."""
    count = subprocess.run(
        ["git", "rev-list", "--count", "HEAD"], cwd=ROOT, check=True, capture_output=True, text=True
    )
    return int(count.stdout) + 1


def prepare(root, version, today, build):
    entries = changelog(root)
    newest = entries[0]
    if newest["version"] != checked(version):
        raise ReleaseError(f"the newest changelog entry is {newest['version']}, not {version}")
    if not newest["items"]:
        raise ReleaseError(f"the changelog says nothing about {version}")
    for name, pattern in SOURCES.items():
        put(root, name, pattern, f"{version}+{build}")
    for name, pattern in IMAGES.items():
        put(root, name, pattern, version)
    lock(root, f"{version}+{build}")
    newest["date"] = today
    save_changelog(root, entries)


def check(root):
    newest = changelog(root)[0]
    version = newest["version"]
    wrong = [
        f"{name} says {named}"
        for name, pattern in IMAGES.items()
        if (named := found(root, name, pattern)) != version
    ]
    sources = {name: found(root, name, pattern) for name, pattern in SOURCES.items()}
    wrong += [
        f"{name} says {named}"
        for name, named in sources.items()
        if not re.fullmatch(re.escape(version) + r"\+\d+", named) or named != sources["Cargo.toml"]
    ]
    if not newest["date"]:
        wrong.append("the changelog entry has no date")
    if not newest["items"]:
        wrong.append("the changelog entry is empty")
    if wrong:
        raise ReleaseError(f"not ready for {version}: " + "; ".join(wrong))
    return version


def notes(root):
    return "\n".join(f"- {item['en']}" for item in changelog(root)[0]["items"])


def start_next(root, version):
    entries = changelog(root)
    newest = entries[0]
    numbers = lambda text: [int(part) for part in text.split(".")]  # noqa: E731
    if not newest["date"]:
        raise ReleaseError(f"{newest['version']} is not released yet")
    if numbers(checked(version)) <= numbers(newest["version"]):
        raise ReleaseError(f"{version} is not after {newest['version']}")
    for name, pattern in SOURCES.items():
        put(root, name, pattern, version)
    lock(root, version)
    save_changelog(root, [{"version": version, "date": None, "items": []}, *entries])


def main(arguments, root=ROOT):
    match arguments:
        case ["prepare", version]:
            prepare(root, version, datetime.date.today().isoformat(), next_build())
        case ["check"]:
            print(check(root))
        case ["notes"]:
            print(notes(root))
        case ["next", version]:
            start_next(root, version)
        case _:
            raise ReleaseError(__doc__)


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8")
    try:
        main(sys.argv[1:])
    except ReleaseError as error:
        sys.exit(str(error))
