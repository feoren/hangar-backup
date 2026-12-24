"""Makes NTFS images with known content for the tests of `server/src/image_files`.

Runs in a container of its own, on files only, no block device:

    docker run --rm --name hb-e-ntfs --device /dev/fuse --cap-add SYS_ADMIN \
        --security-opt apparmor=unconfined -v "$PWD/server/tests/fixtures/ntfs:/here" \
        -v "$PWD/tests/.tmp/ntfs:/out" debian:13 sh -c \
        "apt-get update && apt-get install -y ntfs-3g python3-minimal attr zstd && \
         python3 -I /here/make.py small /out"

`small` is the image beside this file (`small.img.zst`, `small.txt`). The others are for
`large_images_of_a_container_are_read_whole`: `clusters`, `many`, `pieces`, `big`.

The list has one line for each entry: kind, bytes, time in units of 100 ns since 1970, SHA-256 and
path, with tabs between them. Bytes and hash only of what can be read.
"""

import hashlib
import os
import struct
import subprocess
import sys

NAMES = [
    "plain.txt",
    "Größe und Maß.txt",
    "日本語のファイル名.txt",
    "ملف عربي.txt",
    "emoji 😀.txt",
    "UPPER lower.TXT",
    "x" * 251 + ".txt",
    "長" * 255,
]
JUNCTION = 0xA0000003
WOF = 0x80000017
UNKNOWN = 0x80000099


def run(*command):
    subprocess.run(command, check=True, stdout=subprocess.DEVNULL)


def content(seed, size):
    """Every line says where it belongs, so that no piece can stand for another."""
    lines = (b"%08x %08x%s\n" % (seed, at, b"." * 46) for at in range(size // 64 + 1))
    return b"".join(lines)[:size]


def write(path, data):
    with open(path, "wb") as file:
        file.write(data)


def reparse(path, tag, data=b""):
    value = struct.pack("<IHH", tag, len(data), 0) + data
    os.setxattr(path, "system.ntfs_reparse_data", value)


def fragment(root, cluster, seed, size, use=lambda: None):
    """Writes a file whose every cluster stands alone, on a volume that is otherwise full. While
    `use` runs, the clusters between them are free, and only those."""
    target, between, rest = (os.path.join(root, it) for it in ("in pieces.bin", "between", "rest"))
    for name in (target, between, rest):
        write(name, b"")
    free = os.statvfs(root)
    write(rest, b"\xee" * (free.f_bavail * free.f_frsize - 2 * size - size // 8))
    data = content(seed, size)
    for at in range(0, size, cluster):
        for name, part in (target, data[at:at + cluster]), (between, b"\xee" * cluster):
            # Opened each time: the driver reserves more for a file that stays open.
            with open(name, "ab", buffering=0) as file:
                file.write(part)
    try:
        with open(rest, "ab", buffering=0) as file:
            while True:
                file.write(b"\xee" * cluster)
    except OSError:
        pass
    os.remove(between)
    use()
    os.remove(rest)


def common(root, names):
    folder = os.path.join(root, "Folder")
    os.makedirs(os.path.join(folder, "a", "b", "c"))
    for seed, name in enumerate(NAMES):
        write(os.path.join(folder, name), content(seed, 40 + seed * 700))
    write(os.path.join(folder, "a", "b", "c", "deep.bin"), content(50, 5000))
    write(os.path.join(folder, "empty"), b"")
    os.mkdir(os.path.join(folder, "empty folder"))
    many = os.path.join(root, "many")
    os.mkdir(many)
    for at in range(names):
        write(os.path.join(many, f"file number {at:06}.txt"), f"{at}\n".encode())
    with open(os.path.join(root, "sparse.bin"), "wb") as file:
        file.write(content(60, 3000))
        file.seek(1 << 20)
        file.write(content(61, 3000))
        file.truncate(3 << 20)
    write(os.path.join(root, "streams.txt"), b"the content")
    write(os.path.join(root, "streams.txt:other"), b"another one")
    packed = os.path.join(root, "packed")
    os.mkdir(packed)
    # FILE_ATTRIBUTE_COMPRESSED on the folder counts for what is made in it.
    os.setxattr(packed, "system.ntfs_attrib", struct.pack("<I", 0x800))
    write(os.path.join(packed, "compressed.txt"), b"the same again. " * 8192)
    write(os.path.join(packed, "small.txt"), b"too small to compress")
    target = "\\??\\C:\\Folder".encode("utf-16-le")
    names = struct.pack("<HHHH", 0, len(target), len(target) + 2, 0) + target + b"\0" * 4
    os.mkdir(os.path.join(root, "junction"))
    reparse(os.path.join(root, "junction"), JUNCTION, names)
    write(os.path.join(root, "compact.exe"), b"\0" * 9000)
    reparse(os.path.join(root, "compact.exe"), WOF, struct.pack("<IIII", 1, 2, 1, 0))
    write(os.path.join(root, "unknown.dat"), content(70, 3000))
    reparse(os.path.join(root, "unknown.dat"), UNKNOWN, b"\1\2\3\4")


KINDS = {
    "junction": "link",
    "compact.exe": "compressed",
    "packed/compressed.txt": "compressed",
    "unknown.dat": "unsupported",
}


def describe(root, out, kinds):
    lines = []
    for folder, folders, files in os.walk(root):
        for name in sorted(folders + files):
            path = os.path.join(folder, name)
            short = os.path.relpath(path, root)
            state = os.lstat(path)
            kind = kinds.get(short, "folder" if name in folders else "file")
            size, digest = 0, "-"
            if kind == "file":
                size = state.st_size
                hashed = hashlib.sha256()
                with open(path, "rb") as file:
                    while part := file.read(1 << 20):
                        hashed.update(part)
                digest = hashed.hexdigest()
            when = state.st_mtime_ns // 100
            lines.append(f"{kind}\t{size}\t{when}\t{digest}\t/{short}\n")
        folders[:] = [name for name in folders if kinds.get(name) != "link"]
    with open(out, "w", encoding="utf-8") as file:
        file.writelines(lines)


def make(name, out, size, cluster, fill):
    image = os.path.join(out, name + ".img")
    if os.path.exists(image):
        os.remove(image)
    with open(image, "wb") as file:
        file.truncate(size)
    run("mkntfs", "-F", "-q", "-L", "Test Ä", "-s", "512", "-c", str(cluster), "-p", "0",
        "-H", "16", "-S", "63", image)
    root = "/mnt/" + name
    os.makedirs(root, exist_ok=True)
    options = "compression,streams_interface=windows,big_writes"
    run("ntfs-3g", "-o", options, image, root)
    try:
        fill(root)
    finally:
        run("umount", root)
    # Mounted again: the list says what is on the disk, not what the driver still had in memory.
    run("ntfs-3g", "-o", options + ",ro", image, root)
    try:
        kinds = dict(KINDS)
        if cluster > 4096:
            # Windows does not compress there, and neither does the driver.
            del kinds["packed/compressed.txt"]
        describe(root, os.path.join(out, name + ".txt"), kinds)
    finally:
        run("umount", root)


def small(out):
    def fill(root):
        fragment(root, 512, 80, 200_000)
        common(root, 150)

    make("small", out, 4 << 20, 512, fill)
    image = os.path.join(out, "small.img")
    with open(image, "r+b") as file:
        data = file.read()
        # The table of capital letters is most of the packed image, and only a system that looks
        # up or writes names needs it.
        letters = data.index(struct.pack("<96H", *range(96)))
        file.seek(letters)
        file.write(bytes(1 << 17))
    run("zstd", "-19", "--ultra", "-f", "-q", image)


def clusters(out):
    """Index records smaller and larger than a cluster."""
    for cluster in (1024, 4096, 8192, 65536):
        make(f"clusters-{cluster}", out, 512 << 20, cluster, lambda root: common(root, 3000))


def many(out):
    make("many", out, 1 << 30, 4096, lambda root: common(root, 10_000))


def pieces(out):
    """The file table itself in many pieces, and a file in thousands."""

    def fill(root):
        def use():
            table = os.path.join(root, "table")
            os.mkdir(table)
            # Small enough to be in their records, so only the table grows.
            for at in range(15_000):
                write(os.path.join(table, f"{at:06}"), content(at, 200))

        fragment(root, 4096, 81, 20 << 20, use)

    make("pieces", out, 200 << 20, 4096, fill)


def big(out):
    def fill(root):
        with open(os.path.join(root, "big.bin"), "wb") as file:
            for at in range(1024):
                file.write(content(at, 1 << 20))

    make("big", out, 1200 << 20, 4096, fill)


if __name__ == "__main__":
    for job in sys.argv[1:-1]:
        {"small": small, "clusters": clusters, "many": many, "pieces": pieces, "big": big}[job](
            sys.argv[-1])
