"""Writes THIRD_PARTY_LICENSES.md: the license texts of everything in the server image.

    py -3 tools/licenses.py            write the file
    py -3 tools/licenses.py --check    fail if the committed file is out of date

Needs cargo-about (cargo install cargo-about --version 0.9.3 --locked --features cli) and the
packages of web/ (pnpm install).
"""
import glob
import os
import re
import subprocess
import sys
import tempfile

sys.dont_write_bytecode = True
ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..")
OUT = os.path.join(ROOT, "THIRD_PARTY_LICENSES.md")
WEB_PACKAGES = ["react", "react-dom", "scheduler"]
# C code that crates bring along under a license of its own: (title, crate, file in the crate).
C_LIBRARIES = [
    ("AWS-LC", "aws-lc-sys", "aws-lc/LICENSE"),
    ("Zstandard", "zstd-sys", "zstd/LICENSE"),
]
MIT = """Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE."""
# Linked in by the compiler, so no manifest names them.
RUNTIME = [
    ("musl libc", "Copyright (c) 2005-2020 Rich Felker, et al.\n\n" + MIT),
    ("Rust standard library", "Copyright (c) The Rust Project Contributors\n\n" + MIT),
]


def tidy(text):
    """LF, and no blanks at the end of a line."""
    return "\n".join(line.rstrip() for line in text.replace("\r\n", "\n").split("\n")).strip("\n")


def read(path):
    with open(path, encoding="utf-8") as file:
        return tidy(file.read())


def section(title, text):
    return "\n### %s\n\n```text\n%s\n```\n" % (title, text)


def crate_folder(name, crates):
    """The sources of a crate in the version the server is built with."""
    version = re.search(r"^- %s (\S+)" % re.escape(name), crates, re.M)
    if not version:
        raise RuntimeError("the server does not contain the crate %s" % name)
    cargo = os.environ.get("CARGO_HOME") or os.path.join(os.path.expanduser("~"), ".cargo")
    found = glob.glob(os.path.join(cargo, "registry", "src", "*", "%s-%s" % (name, version[1])))
    if not found:
        raise RuntimeError("no sources of %s %s; run cargo fetch" % (name, version[1]))
    return found[0]


def generate():
    with tempfile.TemporaryDirectory() as folder:
        raw = os.path.join(folder, "raw.md")
        subprocess.run(["cargo", "about", "generate", "--locked", "--fail",
                        "-m", "server/Cargo.toml", "-c", "about.toml", "about.hbs", "-o", raw],
                       cwd=ROOT, check=True)
        crates = read(raw)
    # Our own crates go without a version, so a new one does not change the file.
    crates = re.sub(r"^- (hangar-backup-\S+) \S+.*$", r"- \1 (this program)", crates, flags=re.M)
    parts = [crates, "\n\n## C libraries in those crates\n"]
    for title, crate, path in C_LIBRARIES:
        parts.append(section(title, read(os.path.join(crate_folder(crate, crates), path))))
    parts.append("\nSQLite is in the public domain.\n\n## Runtime\n")
    parts += [section(title, text) for title, text in RUNTIME]
    parts.append("\n## Web interface\n")
    for name in WEB_PACKAGES:
        found = glob.glob(os.path.join(ROOT, "web", "node_modules", ".pnpm", name + "@*",
                                       "node_modules", name, "LICENSE"))
        if len(found) != 1:
            raise RuntimeError("expected one version of %s in web/node_modules" % name)
        parts.append(section(name, read(found[0])))
    return "".join(parts)


def main(argv):
    text = generate()
    if "--check" in argv:
        if not os.path.exists(OUT) or read(OUT) != tidy(text):
            print("THIRD_PARTY_LICENSES.md is out of date: run tools/licenses.py and commit it")
            return 1
        print("THIRD_PARTY_LICENSES.md is up to date")
        return 0
    with open(OUT, "w", encoding="utf-8", newline="\n") as file:
        file.write(text)
    print("THIRD_PARTY_LICENSES.md written")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
