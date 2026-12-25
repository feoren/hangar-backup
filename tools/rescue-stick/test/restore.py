"""The whole way of the rescue stick, inside the container of restore.sh.

    restore.py <stick image> <folder with the server and the agent> <folder for results>
"""

import collections
import hashlib
import http.cookiejar
import json
import os
import re
import shutil
import signal
import ssl
import subprocess
import sys
import time
import urllib.request
from pathlib import Path

from run import FIRMWARE, Failed, Machine, check, run

WORK = Path("/tmp/restore-test")
PASSWORD = "restore test only, gone with the container"
MIB = 1 << 20
DISK_BYTES = 384 * MIB
PORT = 8480


def build_source(folder):
    """A GPT disk with a signed boot loader on an EFI partition and a root file system that says so."""
    kernel = max(Path("/boot").glob("vmlinuz-*"))
    initrd = Path("/boot") / kernel.name.replace("vmlinuz", "initrd.img")
    esp = folder / "esp.img"
    with open(esp, "wb") as file:
        file.truncate(128 * MIB)
    run("mkfs.fat", "-F", "32", esp)
    grub = folder / "grub.cfg"
    grub.write_text("set timeout=0\nsearch --no-floppy --set=root --file /vmlinuz\n"
                    "menuentry restored {\n linux /vmlinuz root=LABEL=hbroot ro console=ttyS0\n"
                    " initrd /initrd.img\n}\n")
    run("mmd", "-i", esp, "::EFI", "::EFI/BOOT", "::EFI/debian")
    for source, target in [("/usr/lib/shim/shimx64.efi.signed", "EFI/BOOT/BOOTX64.EFI"),
                           ("/usr/lib/grub/x86_64-efi-signed/grubx64.efi.signed", "EFI/BOOT/grubx64.efi"),
                           (grub, "EFI/debian/grub.cfg"), (kernel, "vmlinuz"), (initrd, "initrd.img")]:
        run("mcopy", "-i", esp, source, f"::{target}")

    tree = folder / "root"
    for name in ["bin", "sbin", "dev", "proc", "sys", "run", "etc", "tmp"]:
        (tree / name).mkdir(parents=True, exist_ok=True)
    shutil.copy("/usr/bin/busybox", tree / "bin/busybox")
    (tree / "sbin/init").write_text("#!/bin/busybox sh\n"
                                    "/bin/busybox echo HB-RESTORED-BOOTED $(/bin/busybox cat /etc/marker) > /dev/console\n"
                                    "/bin/busybox poweroff -f\n")
    (tree / "sbin/init").chmod(0o755)
    marker = os.urandom(8).hex()
    (tree / "etc/marker").write_text(marker)
    (tree / "etc/noise").write_bytes(os.urandom(48 * MIB))
    ext4 = folder / "root.img"
    with open(ext4, "wb") as file:
        file.truncate(254 * MIB)
    run("mkfs.ext4", "-q", "-L", "hbroot", "-d", tree, ext4)

    disk = folder / "source.img"
    with open(disk, "wb") as file:
        file.truncate(DISK_BYTES)
    run("sfdisk", disk, input=b"label: gpt\nstart=2048, size=262144, type=C12A7328-F81F-11D2-BA4B-00A0C93EC93B\n"
                              b"start=264192, size=520192, type=0FC63DAF-8483-4772-8E79-3D69D8477DE4\n")
    for part, start in [(esp, 2048), (ext4, 264192)]:
        run("dd", f"if={part}", f"of={disk}", "bs=1M", "oflag=seek_bytes", f"seek={start * 512}",
            "conv=notrunc,sparse")
    return disk, marker


class Server:
    def __init__(self, programs, folder, log):
        self.command = [str(programs / "hangar-backup-server")]
        self.environment = dict(os.environ, HANGAR_BACKUP_DATA=str(folder / "data"),
                                HANGAR_BACKUP_CONFIG=str(folder / "config"), HANGAR_BACKUP_BIND="0.0.0.0",
                                HANGAR_BACKUP_PORT=str(PORT))
        self.log, self.token, self.secret = log, None, None
        context = ssl.create_default_context()
        context.check_hostname, context.verify_mode = False, ssl.CERT_NONE  # this test's own server
        self.web = urllib.request.build_opener(urllib.request.HTTPSHandler(context=context),
                                               urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()))
        self.start()
        self.protocol = self.ask("GET", "/health")["protocol_version"]

    def start(self):
        self.process = subprocess.Popen(self.command, env=self.environment, stdout=open(self.log, "ab"),
                                        stderr=subprocess.STDOUT)
        for _ in range(100):
            try:
                self.ask("GET", "/health")
                return
            except OSError:
                time.sleep(0.1)
        raise Failed("the server does not start: " + self.log.read_text())

    def stop(self):
        self.process.send_signal(signal.SIGTERM)
        self.process.wait(30)

    def ask(self, method, path, body=None):
        headers = {"x-hangar-backup": "1"}
        if self.secret:
            headers["x-hangar-backup-session"] = self.secret
        return self.send(method, f"/api/v1{path}", body, headers)

    def agent(self, method, path, body=None, raw=None):
        headers = {"hangar-backup-protocol": str(self.protocol)}
        if self.token:
            headers["authorization"] = f"Bearer {self.token}"
        return self.send(method, f"/agent/v1{path}", body, headers, raw)

    def send(self, method, path, body, headers, raw=None):
        if raw is None and body is not None:
            raw = json.dumps(body).encode()
        kind = "application/octet-stream" if method == "PUT" else "application/json"
        request = urllib.request.Request(f"https://127.0.0.1:{PORT}{path}", method=method, data=raw,
                                         headers={**headers, "content-type": kind})
        with self.web.open(request, timeout=30) as answer:
            text = answer.read()
        return json.loads(text) if text else None


def until(what, seconds, ask):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        try:
            found = ask()
        except urllib.error.HTTPError as error:
            found = None
            last = f"{error.code} {error.read().decode()}"
        else:
            last = found
        if found:
            return found
        time.sleep(0.5)
    raise Failed(f"not in time: {what}: {last}")


def back_up(server, source):
    """Sets the server up and sends it the source as the image of a whole disk, over the routes of
    an agent: there is no disk here that the agent itself would back up."""
    code = until("the setup code", 30, lambda: re.search(r"setup code: (\S+)", server.log.read_text()))[1]
    server.secret = server.ask("POST", "/setup", {"setup_code": code, "password": PASSWORD})["secret"]
    invite = server.ask("POST", "/enrollments")["invite"]
    server.version = server.ask("GET", "/session")["server_version"]
    enrolled = server.agent("POST", "/enroll", {"code": invite.rsplit("#", 1)[1].split(".")[0],
                            "name": "Office PC", "platform": "linux", "os_version": "test",
                            "agent_version": server.version})
    server.token, device = enrolled["token"], enrolled["device_id"]
    server.agent("GET", f"/poll?revision=0&agent_version={server.version}&working=&features=image,disks")
    data = source.read_bytes()
    settings = {"name": "Whole disk", "enabled": True, "method": "incremental", "paths": [], "excludes": [],
                "schedules": [], "retention": {},
                "image": {"source": "/dev/sda", "disk": {"serial": "SOURCE", "bytes": len(data)}}}
    job = server.ask("POST", f"/devices/{device}/jobs", settings)["id"]
    server.ask("POST", f"/jobs/{job}/run", {"kind": "full"})
    run_id = server.agent("POST", "/runs", {"job_id": job, "kind": "full", "trigger": "manual"})["run_id"]
    blocks = []
    for at in range(0, len(data), MIB):
        block = data[at:at + MIB]
        if block.count(0) == len(block):
            blocks.append(None)
        else:
            blocks.append(hashlib.sha256(block).hexdigest())
            server.agent("PUT", f"/chunks/{blocks[-1]}?run_id={run_id}", raw=block)
    server.agent("POST", f"/runs/{run_id}/blocks",
                 {"page": 0, "parts": [{"len": len(data), "sector": 512}], "first": 0, "blocks": blocks})
    server.agent("POST", f"/runs/{run_id}/finish",
                 {"state": "succeeded", "pages": 1, "warnings": [], "message": None,
                  "stats": {"files": 1, "folders": 0, "bytes": len(data), "files_read": 1,
                            "bytes_read": len(data), "bytes_uploaded": len(data), "files_skipped": 0}})
    return device


def black_on_white(ppm):
    """The console's picture for text recognition, which reads neither colored bars nor small
    letters: in every cell of the 8x16 font the most frequent color is the background."""
    size = re.match(rb"P6\s+(\d+)\s+(\d+)\s+255\s", ppm)
    width, height = int(size[1]), int(size[2])
    pixels = memoryview(ppm)[size.end():]
    at = [[pixels[(y * width + x) * 3:(y * width + x) * 3 + 3].tobytes() for x in range(width)]
          for y in range(height)]
    rows = [bytearray(b"\xff" * width) for _ in range(height)]
    for top in range(0, height, 16):
        for left in range(0, width, 8):
            cell = [(x, y) for y in range(top, min(top + 16, height)) for x in range(left, min(left + 8, width))]
            colors = collections.Counter(at[y][x] for x, y in cell)
            if len(colors) > 1:
                ground = colors.most_common(1)[0][0]
                for x, y in cell:
                    if at[y][x] != ground:
                        rows[y][x] = 0
    larger = b"".join(b"".join(bytes([value]) * 3 for value in row) * 3 for row in rows)
    return b"P5 %d %d 255\n" % (width * 3, height * 3) + larger


class Stick(Machine):
    """The computer with the rescue stick in it, and one disk to write."""

    def __init__(self, name, image, results, serial, size, throttle=None):
        self.name, self.results, self.events = name, results, []
        self.folder = WORK / name
        self.folder.mkdir(parents=True)
        self.serial = results / f"{name}.log"
        self.disk = self.folder / "target.img"
        with open(self.disk, "wb") as file:
            file.truncate(size)
        self.vars = self.folder / "vars.fd"
        self.vars.write_bytes((FIRMWARE / "OVMF_VARS_4M.ms.fd").read_bytes())
        target = f"if=none,id=target,format=raw,file={self.disk}"
        if throttle:
            target += f",throttling.bps-write={throttle}"
        command = ["qemu-system-x86_64", "-accel", "kvm", "-cpu", "host", "-smp", "2", "-m", "2048",
                   "-display", "none", "-vga", "std", "-serial", f"file:{self.serial}",
                   "-qmp", f"unix:{self.folder}/qmp,server=on,wait=off",
                   "-nic", "user,model=e1000e", "-device", "virtio-scsi-pci",
                   "-machine", "q35,smm=on", "-global", "driver=cfi.pflash01,property=secure,value=on",
                   "-drive", f"if=pflash,unit=0,format=raw,readonly=on,file={FIRMWARE}/OVMF_CODE_4M.ms.fd",
                   "-drive", f"if=pflash,unit=1,format=raw,file={self.vars}",
                   "-drive", target, "-device", f"scsi-hd,drive=target,serial={serial}",
                   "-drive", f"if=none,id=stick,format=raw,readonly=on,file={image}",
                   "-device", "qemu-xhci", "-device", "usb-storage,drive=stick,removable=on,bootindex=0"]
        self.errors = open(results / f"{name}.qemu.log", "wb")
        self.process = subprocess.Popen(command, stderr=self.errors)
        self.control = self.connect()
        self.pictures = 0

    def text(self):
        """What is on the screen, as far as it can be read back from a picture."""
        picture = self.folder / "screen.ppm"
        self.ask("screendump", filename=str(picture), format="ppm")
        picture.write_bytes(black_on_white(picture.read_bytes()))
        read = subprocess.run(["tesseract", str(picture), "-", "--psm", "6"], capture_output=True)
        return " ".join(read.stdout.decode("utf-8", "replace").split())

    def see(self, what, seconds=60):
        """Waits for words on the screen and keeps a picture of it."""
        end = time.monotonic() + seconds
        said = ""
        while time.monotonic() < end:
            said = self.text()
            if what.lower() in said.lower():
                self.pictures += 1
                self.picture(f"{self.pictures:02}-{re.sub(r'[^a-z]+', '-', what.lower())}")
                return said
            time.sleep(1)
        self.picture("not-seen")
        raise Failed(f"not on the screen: {what!r}; there is: {said}")

    def write(self, text):
        names = {"-": "minus", ".": "dot", " ": "spc"}
        for character in text:
            if character == ":":
                self.ask("send-key", keys=[{"type": "qcode", "data": key} for key in ("shift", "semicolon")])
                time.sleep(0.1)
            else:
                self.type(names.get(character, character.lower()))

    def line(self, text):
        self.write(text)
        self.type("ret")


def to_the_code(machine):
    machine.see("Language", 240)
    machine.type("ret")
    machine.see("Keyboard")
    machine.type("ret")
    machine.see("Go on")
    machine.type("ret")
    machine.see("Hangar Backup server")
    machine.line("10.0.2.2")
    machine.see("Code for the boot stick")


def to_the_end(machine, code, tail):
    machine.line(code)
    machine.see("Backups of Office PC")
    machine.type("ret")
    machine.see("Disk to write to")
    machine.type("ret")
    machine.see("Check and confirm")
    machine.line(tail)


def other_certificate(code):
    """The same secret, another fingerprint: one character of the second half is another."""
    at = 30
    return code[:at] + ("7" if code[at] != "7" else "8") + code[at + 1:]


def same_except_tables(source, written):
    """Everything between the two partition tables of the source."""
    head, tail = 34 * 512, 33 * 512
    with open(source, "rb") as one, open(written, "rb") as other:
        one.seek(head)
        other.seek(head)
        left = DISK_BYTES - head - tail
        while left:
            part = min(left, MIB)
            check(one.read(part) == other.read(part), "the written disk differs from the image")
            left -= part
        other.seek(-512, 2)
        check(other.read(8) == b"EFI PART", "no second partition table at the end of the larger disk")


def boots(disk, folder, results, marker):
    variables = folder / "boot-vars.fd"
    variables.write_bytes((FIRMWARE / "OVMF_VARS_4M.ms.fd").read_bytes())
    serial = results / f"{disk.parent.name}-booted.log"
    command = ["qemu-system-x86_64", "-accel", "kvm", "-cpu", "host", "-m", "1024", "-display", "none",
               "-serial", f"file:{serial}", "-no-reboot", "-device", "virtio-scsi-pci",
               "-machine", "q35,smm=on", "-global", "driver=cfi.pflash01,property=secure,value=on",
               "-drive", f"if=pflash,unit=0,format=raw,readonly=on,file={FIRMWARE}/OVMF_CODE_4M.ms.fd",
               "-drive", f"if=pflash,unit=1,format=raw,file={variables}",
               "-drive", f"if=none,id=disk,format=raw,file={disk}", "-device", "scsi-hd,drive=disk"]
    subprocess.run(command, timeout=180)
    check(f"HB-RESTORED-BOOTED {marker}" in serial.read_text("utf-8", "replace"),
          "the written disk does not start")


def main():
    image, programs, results = map(Path, sys.argv[1:4])
    results.mkdir(parents=True, exist_ok=True)
    WORK.mkdir(parents=True)
    for program in programs.iterdir():
        program.chmod(0o755)
    source, marker = build_source(WORK)
    boots_source = WORK / "check"
    boots_source.mkdir()
    shutil.copy(source, boots_source / "source.img")
    boots(boots_source / "source.img", boots_source, results, marker)
    print("the source starts", flush=True)
    server = Server(programs, WORK / "server", results / "server.log")
    device = back_up(server, source)
    print("backed up", flush=True)

    def new_code():
        return server.ask("POST", f"/devices/{device}/rescue", {"password": PASSWORD})["code"]

    same = Stick("same-size", image, results, "HBSAME1111", DISK_BYTES)
    try:
        code = new_code()
        to_the_code(same)
        same.line(other_certificate(code))
        same.see("NOT the server")
        same.type("ret")
        same.see("Code for the boot stick")
        for _ in range(45):
            same.type("backspace")
        # The same code still works: it never left the stick.
        to_the_end(same, code, "1111")
        same.see("every block checked", 600)
        same.type("down", "ret")
        same.process.wait(120)
    finally:
        same.close()
    check(source.read_bytes() == same.disk.read_bytes(), "the written disk differs from the image")
    print("same size: byte for byte", flush=True)
    boots(same.disk, same.folder, results, marker)
    print("same size: starts", flush=True)

    larger = Stick("larger", image, results, "HBLARGE2222", DISK_BYTES + 200 * MIB + 512, throttle=6 * MIB)
    try:
        to_the_code(larger)
        to_the_end(larger, new_code(), "2222")
        larger.see("MB/s", 120)
        server.stop()
        larger.see("connection to the server is gone", 180)
        server.start()
        larger.see("every block checked", 900)
        larger.type("down", "ret")
        larger.process.wait(120)
    finally:
        larger.close()
    same_except_tables(source, larger.disk)
    run("sfdisk", "--verify", larger.disk)
    print("larger disk: every byte between the tables", flush=True)
    boots(larger.disk, larger.folder, results, marker)
    print("larger disk: starts", flush=True)
    server.stop()


if __name__ == "__main__":
    try:
        main()
    except Failed as reason:
        sys.exit(f"FAILED: {reason}")
