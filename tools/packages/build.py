#!/usr/bin/env python3
"""Builds the installation packages from programs that are already built (and, for Windows and macOS,
already signed): .deb and .rpm with nfpm, .msi with WiX, .pkg with Apple's tools.

A package only carries the programs to a folder of its own and runs
`hangar-backup-agent install --from-package`: the places, the service and the rights are those of the
agent itself. The tools are fetched by version and SHA-256, never "latest".

    python tools/packages/build.py linux --programs <folder> --out <folder> [--gpg-key <file>]
    python tools/packages/build.py msi --programs <folder> --out <folder> --arch x86_64 [--signed]
    python tools/packages/build.py pkg --programs <folder> --out <folder> --arch aarch64 [--signed]

With --build the version is X.Y.Z-Build (ADR 0003): in the file names, and as the release of the
.deb and .rpm. MSI and macOS packages carry only X.Y.Z inside.

A package that is not signed says so in its name.
"""

import argparse
import hashlib
import json
import os
import platform
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import urllib.request
import zipfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent

# nfpm (MIT, goreleaser): one program that writes deb and rpm without the tools of either system.
# Hashes: the release assets of goreleaser/nfpm.
NFPM_VERSION = "2.49.2"
NFPM = {
    ("Linux", "x86_64"): ("Linux_x86_64.tar.gz", "494554fc9105c0bcea5c5e8e6cb9b4ac155ff5b22f27501c9e9e8d8803ca1c15"),
    ("Linux", "aarch64"): ("Linux_arm64.tar.gz", "c8fbda66464c76d0dff238ac6edbca5d818c14b333a10611f7dd9a492b7cefde"),
    ("Windows", "x86_64"): ("Windows_x86_64.zip", "bff0281ea31e9606b203809750309073b7a721bac09e6d866b9b917125c73aa0"),
}
# WiX 5.0.2 (MS-RL, no maintenance fee; from version 6 on the project asks one of those who earn
# money with it). The NuGet package, run with the .NET runtime that is there.
WIX_VERSION = "5.0.2"
WIX_SHA256 = "f30ef0c74e2a986126539c5780be93ac24e8136eaf723b1937b26272703ae173"
WIX_URL = f"https://api.nuget.org/v3-flatcontainer/wix/{WIX_VERSION}/wix.{WIX_VERSION}.nupkg"
# The extension of the same version with the launcher that opens no window (MS-RL as WiX itself).
WIX_UTIL_SHA256 = "dda1cc1b4d3b2305b1246f167c6af6fcded5000be84b3bbff3dda4f442bf4740"
WIX_UTIL_URL = (
    "https://api.nuget.org/v3-flatcontainer/wixtoolset.util.wixext/"
    f"{WIX_VERSION}/wixtoolset.util.wixext.{WIX_VERSION}.nupkg"
)

NAME = "hangar-backup-agent"
# Never change: Windows knows the product by it across versions.
UPGRADE_CODE = "6F1C0E3B-9A54-4C7E-9E0A-2B7C5D1F8A41"
ARCHES = ("x86_64", "aarch64")


def cargo_version(root: Path = ROOT) -> str:
    text = (root / "Cargo.toml").read_text(encoding="utf-8")
    found = re.search(r'^version = "([^"]+)"$', text, re.MULTILINE)
    if not found:
        raise SystemExit("no version in Cargo.toml")
    # The commit of a release writes the build number behind a "+" (ADR 0003).
    return found.group(1).split("+", 1)[0]


def mark(signed: bool) -> str:
    return "" if signed else "-unsigned"


def names(kind: str, version: str, arch: str, signed: bool, build: int | None = None) -> str:
    """The file name of a package; `arch` as ADR 0004 names it."""
    if kind == "rpm":
        return f"{NAME}-{version}-{build or 1}.{arch}{mark(signed)}.rpm"
    if build:
        version = f"{version}-{build}"
    if kind == "deb":
        debian = {"x86_64": "amd64", "aarch64": "arm64"}[arch]
        return f"{NAME}_{version}_{debian}{mark(signed)}.deb"
    system = {"msi": "windows", "pkg": "macos"}[kind]
    return f"{NAME}-{version}-{system}-{arch}{mark(signed)}.{kind}"


def fetch(url: str, sha256: str, into: Path) -> Path:
    """The file of `url`, which has to have this hash; one that is there already is checked too."""
    target = into / url.rsplit("/", 1)[1]
    if not target.is_file():
        into.mkdir(parents=True, exist_ok=True)
        with urllib.request.urlopen(url, timeout=300) as response:
            content = response.read()
        target.write_bytes(content)
    found = hashlib.sha256(target.read_bytes()).hexdigest()
    if found != sha256:
        target.unlink()
        raise SystemExit(f"{url} has the SHA-256 {found}, not the pinned {sha256}")
    return target


def run(argv: list, **options) -> None:
    print("+", " ".join(str(arg) for arg in argv), flush=True)
    subprocess.run([str(arg) for arg in argv], check=True, **options)


def program(folder: Path, what: str, system: str, arch: str) -> Path:
    ext = ".exe" if system == "windows" else ""
    path = folder / f"hangar-backup-{what}-{system}-{arch}{ext}"
    if not path.is_file():
        raise SystemExit(f"{path} is missing")
    return path.resolve()


def nfpm_program(tools: Path) -> Path:
    machine = {"amd64": "x86_64", "arm64": "aarch64"}.get(platform.machine().lower(), platform.machine().lower())
    key = (platform.system(), machine)
    if key not in NFPM:
        raise SystemExit(f"no pinned nfpm for {key}")
    asset, sha256 = NFPM[key]
    archive = fetch(
        f"https://github.com/goreleaser/nfpm/releases/download/v{NFPM_VERSION}/nfpm_{NFPM_VERSION}_{asset}",
        sha256,
        tools,
    )
    name = "nfpm.exe" if key[0] == "Windows" else "nfpm"
    target = tools / name
    if asset.endswith(".zip"):
        with zipfile.ZipFile(archive) as packed:
            target.write_bytes(packed.read(name))
    else:
        with tarfile.open(archive) as packed:
            member = packed.extractfile(name)
            if member is None:
                raise SystemExit("nfpm is not in its archive")
            target.write_bytes(member.read())
    target.chmod(0o755)
    return target


def nfpm_config(agent: Path, arch: str, version: str, gpg_key, build: int | None = None, root: Path = ROOT) -> dict:
    scripts = HERE / "linux"
    config = {
        "name": NAME,
        "arch": {"x86_64": "amd64", "aarch64": "arm64"}[arch],
        "platform": "linux",
        "version": version,
        "release": str(build or 1),
        "section": "admin",
        "priority": "optional",
        "maintainer": "Hangar Backup project <feoren@users.noreply.github.com>",
        "description": "Hangar Backup agent\nBacks up this computer to your own Hangar Backup server.",
        "homepage": "https://github.com/feoren/hangar-backup",
        "license": "MIT",
        "recommends": ["systemd"],
        "contents": [
            {
                "src": str(agent),
                # Where the installation copies it from; the installed program is not a file of the
                # package, so it may replace itself (ADR 0008).
                "dst": f"/usr/lib/{NAME}/{NAME}",
                "file_info": {"mode": 0o755},
            },
            *(
                {
                    "src": str(root / name),
                    "dst": f"/usr/share/doc/{NAME}/{target}",
                    "file_info": {"mode": 0o644},
                }
                for name, target in (
                    ("LICENSE", "copyright"),
                    ("THIRD_PARTY_LICENSES.md", "THIRD_PARTY_LICENSES.md"),
                )
            ),
        ],
        "scripts": {
            "postinstall": str(scripts / "postinstall.sh"),
            "preremove": str(scripts / "preremove.sh"),
            "postremove": str(scripts / "postremove.sh"),
        },
    }
    if gpg_key:
        key = str(Path(gpg_key).resolve())
        config["deb"] = {"signature": {"key_file": key, "type": "origin"}}
        config["rpm"] = {"signature": {"key_file": key}}
    return config


def build_linux(args) -> None:
    nfpm = nfpm_program(args.tools)
    signed = args.gpg_key is not None
    for arch in args.arch or ARCHES:
        agent = program(args.programs, "agent", "linux", arch)
        config = nfpm_config(agent, arch, args.version, args.gpg_key, args.build)
        with tempfile.TemporaryDirectory() as work:
            # JSON is YAML, which nfpm reads.
            path = Path(work) / "nfpm.yaml"
            path.write_text(json.dumps(config), encoding="utf-8")
            for kind in ("deb", "rpm"):
                target = args.out / names(kind, args.version, arch, signed, args.build)
                run([nfpm, "package", "--config", path, "--packager", kind, "--target", target])


def build_msi(args) -> None:
    if args.arch is None or len(args.arch) != 1:
        raise SystemExit("name one --arch")
    arch = args.arch[0]
    # An MSI knows numbers only.
    version = args.version.split("-", 1)[0]
    package = fetch(WIX_URL, WIX_SHA256, args.tools)
    wix = args.tools / f"wix-{WIX_VERSION}"
    if not wix.is_dir():
        with zipfile.ZipFile(package) as packed:
            packed.extractall(wix)
    util = args.tools / f"wix-util-{WIX_VERSION}"
    extension = fetch(WIX_UTIL_URL, WIX_UTIL_SHA256, args.tools)
    if not util.is_dir():
        with zipfile.ZipFile(extension) as packed:
            packed.extractall(util)
    target = args.out / names("msi", args.version, arch, args.signed, args.build)
    run(
        [
            "dotnet", wix / "tools" / "net6.0" / "any" / "wix.dll", "build",
            HERE / "windows" / "agent.wxs",
            "-arch", {"x86_64": "x64", "aarch64": "arm64"}[arch],
            "-ext", util / "wixext5" / "WixToolset.Util.wixext.dll",
            "-d", f"Version={version}",
            "-d", f"UpgradeCode={UPGRADE_CODE}",
            "-d", f"Agent={program(args.programs, 'agent', 'windows', arch)}",
            "-d", f"Tray={program(args.programs, 'tray', 'windows', arch)}",
            "-intermediatefolder", args.tools / f"obj-{arch}",
            "-pdbtype", "none",
            "-o", target,
        ],
        # WiX is built for .NET 6; a newer runtime runs it as well.
        env={**os.environ, "DOTNET_ROLL_FORWARD": "Major"},
    )


def build_pkg(args) -> None:
    if args.arch is None or len(args.arch) != 1:
        raise SystemExit("name one --arch")
    arch = args.arch[0]
    version = args.version.split("-", 1)[0]
    target = args.out / names("pkg", args.version, arch, args.signed, args.build)
    with tempfile.TemporaryDirectory() as work:
        root = Path(work) / "root"
        folder = root / "Library" / "Application Support" / "Hangar Backup" / "package"
        folder.mkdir(parents=True)
        for what in ("agent", "tray"):
            copy = folder / f"hangar-backup-{what}"
            shutil.copyfile(program(args.programs, what, "macos", arch), copy)
            copy.chmod(0o755)
        shutil.copyfile(ROOT / "LICENSE", folder / "LICENSE")
        shutil.copyfile(ROOT / "THIRD_PARTY_LICENSES.md", folder / "THIRD_PARTY_LICENSES.md")
        # Git on Windows keeps no executable bit, and pkgbuild runs the script only with one.
        scripts = Path(work) / "scripts"
        shutil.copytree(HERE / "macos" / "scripts", scripts)
        (scripts / "postinstall").chmod(0o755)
        run(
            [
                "pkgbuild",
                "--root", root,
                "--identifier", "com.feoren.hangar-backup.agent",
                "--version", version,
                "--install-location", "/",
                "--ownership", "recommended",
                "--scripts", scripts,
                target,
            ]
        )


def main(argv=None) -> None:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("kind", choices=("linux", "msi", "pkg"))
    parser.add_argument("--programs", type=Path, required=True, help="the built programs, named as ADR 0004 does")
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--tools", type=Path, default=ROOT / "target" / "package-tools")
    parser.add_argument("--version", default=None, help="default: the version of Cargo.toml")
    parser.add_argument("--build", type=int, help="the number of commits of the source; without it the names have none")
    parser.add_argument("--arch", action="append", choices=ARCHES)
    parser.add_argument("--gpg-key", help="linux: an armored private key; its passphrase in NFPM_PASSPHRASE")
    parser.add_argument("--signed", action="store_true", help="msi, pkg: the package is going to be signed")
    args = parser.parse_args(argv)
    args.version = args.version or cargo_version()
    args.out.mkdir(parents=True, exist_ok=True)
    args.out = args.out.resolve()
    args.tools = args.tools.resolve()
    {"linux": build_linux, "msi": build_msi, "pkg": build_pkg}[args.kind](args)


if __name__ == "__main__":
    main()
