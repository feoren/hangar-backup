"""Takes the kernel's modules that modules.txt names, with what they need, and their firmware.

    python3 kernel.py <unpacked kernel package> <unpacked firmware packages> <system folder> <report>
"""

import fnmatch
import shutil
import subprocess
import sys
from pathlib import Path

# Nothing on the stick can mount a file system of the computer or put its disks together.
FORBIDDEN = ["kernel/drivers/md/*", "kernel/drivers/block/drbd/*", "kernel/drivers/block/nbd.ko"]
FILE_SYSTEMS = ("kernel/fs/squashfs/", "kernel/fs/overlayfs/", "kernel/fs/nls/")


def patterns(text):
    lines = [line.strip() for line in text.splitlines()]
    return [line for line in lines if line and not line.startswith("#")]


def plain(name):
    """The name without the ending of its compression."""
    return name.removesuffix(".xz").removesuffix(".zst")


def select(names, rules):
    """The names the rules keep, one rule after the other; a rule that fits nothing is an error."""
    kept, useless = set(), []
    for rule in rules:
        fits = {name for name in names if fnmatch.fnmatchcase(plain(name), rule.removeprefix("!"))}
        if not fits:
            useless.append(rule)
        kept = kept - fits if rule.startswith("!") else kept | fits
    if useless:
        raise SystemExit("modules.txt: nothing fits " + ", ".join(useless))
    return kept


def closure(kept, needs):
    todo, everything = list(kept), set(kept)
    while todo:
        for name in needs.get(todo.pop(), []):
            if name not in everything:
                everything.add(name)
                todo.append(name)
    return everything


def forbidden(names):
    bad = {n for n in names if any(fnmatch.fnmatchcase(plain(n), rule) for rule in FORBIDDEN)}
    return bad | {n for n in names if n.startswith("kernel/fs/") and not n.startswith(FILE_SYSTEMS)}


def main(kernel, firmware, system, report):
    release = next((kernel / "usr/lib/modules").iterdir()).name
    source = kernel / "usr/lib/modules" / release
    subprocess.run(["depmod", "-b", kernel / "usr", release], check=True)
    needs = {}
    for line in (source / "modules.dep").read_text().splitlines():
        name, _, rest = line.partition(":")
        needs[name] = rest.split()
    rules = patterns((Path(__file__).parent / "modules.txt").read_text())
    kept = closure(select(set(needs), rules), needs)
    if bad := forbidden(kept):
        raise SystemExit("modules that must not be on the stick: " + " ".join(sorted(bad)))

    target = system / "usr/lib/modules" / release
    for name in sorted(kept):
        (target / name).parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(source / name, target / name)
    for name in ("modules.builtin", "modules.builtin.modinfo", "modules.order"):
        shutil.copy2(source / name, target / name)
    subprocess.run(["depmod", "-b", system / "usr", release], check=True)

    missing = []
    folder = firmware / "usr/lib/firmware"
    for name in sorted(kept):
        command = ["modinfo", "-F", "firmware", source / name]
        wanted = subprocess.run(command, check=True, capture_output=True, text=True).stdout.split()
        for pattern in wanted:
            found = sorted(folder.glob(pattern))
            if not found:
                missing.append(f"{Path(plain(name)).stem}\t{pattern}\n")
            for file in found:
                to = system / "usr/lib/firmware" / file.relative_to(folder)
                to.parent.mkdir(parents=True, exist_ok=True)
                shutil.copy2(file, to)  # follows a link
    report.write_text("firmware a driver names that is not on the stick\n" + "".join(missing))
    print(f"{len(kept)} of {len(needs)} modules, {len(missing)} firmware files not found")


if __name__ == "__main__":
    main(*(Path(argument) for argument in sys.argv[1:]))
