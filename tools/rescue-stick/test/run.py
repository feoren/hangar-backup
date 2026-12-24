"""Starts the rescue stick in QEMU and checks what it does. Runs in the container of test.sh.

    run.py <image> <folder for results> [--real] [name of a case ...]

--real: the image holds the agent itself, not test/program.sh; then only starting it is checked.
"""

import hashlib
import json
import re
import socket
import struct
import subprocess
import sys
import threading
import time
from datetime import datetime, timezone
from pathlib import Path

FIRMWARE = Path("/usr/share/OVMF")
WORK = Path("/tmp/rescue-test")
CASES = {
    # name: (firmware, how the image is attached)
    "secure-boot-usb": ("microsoft", "usb"),
    "secure-boot-dvd": ("microsoft", "dvd"),
    "bios-usb": (None, "usb"),
    "bios-dvd": (None, "dvd"),
    # The keys of somebody else: the firmware has to refuse the stick, which shows that it checks.
    "foreign-keys": ("snakeoil", "usb"),
    # One wrong byte in the system on the stick.
    "damaged": ("microsoft", "usb"),
}
START_SECONDS = 180


class Failed(Exception):
    pass


def check(condition, what):
    if not condition:
        raise Failed(what)


def run(*command, **options):
    return subprocess.run([str(part) for part in command], check=True, capture_output=True, **options)


def digest(path):
    with open(path, "rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def make_disks(folder):
    """Disks as a computer has them, with everything a live system likes to touch by itself."""
    windows = folder / "nvme.img"
    with open(windows, "wb") as file:
        file.truncate(600 << 20)
    # EFI system partition, root and swap by the types systemd looks for.
    table = """label: gpt
start=2048, size=131072, type=C12A7328-F81F-11D2-BA4B-00A0C93EC93B
start=133120, size=524288, type=4F68BCE3-E8CD-4DB1-96E7-FBCAF984B709
start=657408, size=262144, type=0657FD6D-A4AB-43C4-84E5-0933C84B4F4F
"""
    run("sfdisk", windows, input=table.encode())
    parts = {2048: (64, ["mkfs.fat", "-F", "32", "-n", "ESP"]), 133120: (256, ["mkfs.ext4", "-q", "-L", "root"]),
             657408: (128, ["mkswap", "-L", "swap"])}
    for start, (size, command) in parts.items():
        part = folder / "part.img"
        part.unlink(missing_ok=True)
        with open(part, "wb") as file:
            file.truncate(size << 20)
        run(*command, part)
        if "mkfs.ext4" in command:
            # As after a power cut: whoever mounts it, even read-only, writes the journal back.
            run("debugfs", "-w", "-R", "feature needs_recovery", part)
        run("dd", f"if={part}", f"of={windows}", "bs=1M", "oflag=seek_bytes", f"seek={start * 512}", "conv=notrunc")
        part.unlink()

    old = folder / "sata.img"
    with open(old, "wb") as file:
        file.truncate(200 << 20)
    # Linux RAID, which kernels once put together by themselves, and LVM.
    run("sfdisk", old, input=b"label: dos\nstart=2048, size=131072, type=fd\nstart=133120, size=131072, type=8e\n")
    data = folder / "scsi.img"
    data.write_bytes(hashlib.shake_256(b"rescue").digest(32 << 20))
    return [windows, old, data]


def time_server():
    """Answers NTP with the time of this container."""
    server = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    server.bind(("127.0.0.1", 123))
    while True:
        request, sender = server.recvfrom(512)
        now = time.time() + 2208988800
        stamp = struct.pack(">II", int(now), int(now % 1 * 2**32))
        head = struct.pack(">BBbbII4s", 0x24, 1, 6, -20, 0, 0, b"TEST")
        server.sendto(head + stamp + request[40:48] + stamp + stamp, sender)


def web_server():
    server = socket.create_server(("127.0.0.1", 8000))
    while True:
        server.accept()[0].close()


class Machine:
    def __init__(self, name, image, results):
        firmware, medium = CASES[name]
        self.name, self.results, self.events = name, results, []
        self.folder = WORK / name
        self.folder.mkdir(parents=True)
        self.serial = results / f"{name}.log"
        self.serial.unlink(missing_ok=True)
        self.stick = self.folder / "stick.img"
        self.stick.write_bytes(image.read_bytes())
        if name == "damaged":
            with open(self.stick, "r+b") as file:
                file.seek(image.stat().st_size // 2)
                byte = file.read(1)[0]
                file.seek(-1, 1)
                file.write(bytes([byte ^ 1]))
        self.disks = make_disks(self.folder)
        self.before = {path: digest(path) for path in [*self.disks, self.stick]}
        self.vars = None

        command = ["qemu-system-x86_64", "-accel", "kvm", "-cpu", "host", "-smp", "2", "-m", "1024",
                   "-display", "none", "-vga", "std", "-serial", f"file:{self.serial}",
                   "-qmp", f"unix:{self.folder}/qmp,server=on,wait=off",
                   # A clock that ran down: the stick has to come up with a usable time.
                   "-rtc", "base=2001-01-01T00:00:00",
                   "-nic", "user,model=e1000e",
                   # A second card, on a network without a gateway.
                   "-nic", "user,model=virtio-net-pci,net=10.0.3.0/24,ipv6=off,restrict=on",
                   "-device", "virtio-scsi-pci"]
        if firmware:
            self.vars = self.folder / "vars.fd"
            template = {"microsoft": "OVMF_VARS_4M.ms.fd", "snakeoil": "OVMF_VARS_4M.snakeoil.fd"}[firmware]
            self.vars.write_bytes((FIRMWARE / template).read_bytes())
            command += ["-machine", "q35,smm=on", "-global", "driver=cfi.pflash01,property=secure,value=on",
                        "-drive", f"if=pflash,unit=0,format=raw,readonly=on,file={FIRMWARE}/OVMF_CODE_4M.ms.fd",
                        "-drive", f"if=pflash,unit=1,format=raw,file={self.vars}"]
        else:
            command += ["-machine", "q35"]
        nodes = zip(["nvme", "sata", "scsi"], self.disks)
        for node, path in [*nodes, ("stick", self.stick)]:
            command += ["-drive", f"if=none,id={node},format=raw,file={path}"
                        + (",readonly=on" if node == "stick" and medium == "dvd" else "")]
        # A disk of which nothing can be read.
        command += ["-blockdev", json.dumps({"driver": "raw", "node-name": "broken", "file": {
            "driver": "blkdebug", "image": {"driver": "null-co", "size": 64 << 20},
            "inject-error": [{"event": "read_aio", "errno": 5}]}})]
        command += ["-device", "nvme,drive=nvme,serial=TEST-NVME", "-device", "ide-hd,drive=sata,bus=ide.1,serial=TEST-SATA",
                    "-device", "scsi-hd,drive=scsi,serial=TEST-SCSI", "-device", "scsi-hd,drive=broken,serial=TEST-BROKEN"]
        if medium == "usb":
            command += ["-device", "qemu-xhci", "-device", "usb-storage,drive=stick,removable=on,bootindex=0"]
        else:
            command += ["-device", "ide-cd,drive=stick,bus=ide.2,bootindex=0"]
        self.errors = open(results / f"{name}.qemu.log", "wb")
        self.process = subprocess.Popen(command, stderr=self.errors)
        self.control = self.connect()

    def connect(self):
        control = socket.socket(socket.AF_UNIX)
        for _ in range(100):
            try:
                control.connect(f"{self.folder}/qmp")
                break
            except OSError:
                time.sleep(0.1)
        else:
            raise Failed("QEMU does not start: " + Path(self.errors.name).read_text())
        self.answers = control.makefile("r")
        self.answers.readline()
        self.control = control
        self.ask("qmp_capabilities")
        return control

    def ask(self, command, **arguments):
        self.control.sendall(json.dumps({"execute": command, "arguments": arguments}).encode())
        while True:
            line = self.answers.readline()
            if not line:
                raise Failed("QEMU has ended")
            answer = json.loads(line)
            if "event" in answer:
                self.events.append(answer["event"])
            elif "error" in answer:
                raise Failed(f"{command}: {answer['error']}")
            else:
                return answer["return"]

    def log(self):
        return self.serial.read_text("utf-8", "replace") if self.serial.exists() else ""

    def wait(self, text, seconds):
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            if text in self.log():
                return
            if self.process.poll() is not None:
                break
            time.sleep(0.2)
        raise Failed(f"not seen: {text!r}")

    def picture(self, what):
        self.ask("screendump", filename=str(self.results / f"{self.name}-{what}.png"), format="png")

    def type(self, *keys):
        for key in keys:
            self.ask("send-key", keys=[{"type": "qcode", "data": key}])
            time.sleep(0.15)

    def writes(self):
        """How many writes the machine sent to each disk, whatever they held."""
        stats = self.ask("query-blockstats")
        return {disk["device"]: disk["stats"]["wr_operations"] + disk["stats"]["unmap_operations"]
                for disk in stats if disk.get("device") in ("nvme", "sata", "scsi", "stick")}

    def close(self):
        if self.process.poll() is None:
            self.process.kill()
        self.process.wait()
        self.errors.close()


def values(log, what):
    return re.findall(rf"^test: {re.escape(what)}(?: (.*?))?\r?$", log, re.M)


def network(log, what, number=0):
    """A line of `hangar-rescue-net list`: the addresses and the gateways of one card."""
    lines = values(log, what)
    check(len(lines) > number, f"{what}: no card {number + 1}: {lines}")
    # An empty field at the end is still a field.
    fields = (lines[number].split("\t") + [""] * 6)[:6]
    return set(fields[4].split(",")), set(fields[5].split(","))


def seconds_off(clock):
    moment = datetime.fromisoformat(clock.split()[1]).replace(tzinfo=timezone.utc)
    return abs((datetime.now(timezone.utc) - moment).total_seconds())


def look_inside(machine, medium, version):
    """What test/program.sh reported."""
    log = machine.log()
    check(values(log, "start") == ["1", "2", "3"], f"starts: {values(log, 'start')}, one while switching off?")
    check(values(log, "arguments") == ["rescue"], "the program is not called with `rescue`")
    check(values(log, "user") == ["0"], "not root")
    check(values(log, "environment") == [f"1 {version} linux C.UTF-8"], "environment")
    check(values(log, "failed") == [], "a unit failed: " + str(values(log, "failed")))

    # Nothing of the computer's disks is mounted, used as swap or put together.
    mounted = [line.split()[0] for line in values(log, "mount") if line.startswith("/dev/")]
    check(mounted in ([], ["/dev/loop0"]), f"mounted: {mounted}")
    check(values(log, "swap") == [], "swap is in use")
    check(values(log, "module") == [], "file system or RAID drivers: " + str(values(log, "module")))
    check(values(log, "holder") == [], "disks put together: " + str(values(log, "holder")))
    disks = values(log, "disk")
    check({"nvme0n1", "sda", "sdb"} <= set(disks), f"not every disk is there: {disks}")
    found = [line.split("\t") for line in values(log, "medium")]
    sticks = [path for path, reason in found if reason == "stick"]
    check(len(sticks) == 1 and sticks[0].startswith("/dev/sr" if medium == "dvd" else "/dev/sd"), f"stick: {found}")
    check([reason for _, reason in found].count("unreadable") == 1 and len(found) == 2, f"broken disk: {found}")

    check(values(log, "dhcp-wait") == ["0"], "no address by DHCP")
    # QEMU also gives an address and a gateway (fe80::2) for IPv6, sometimes only after a while.
    addresses, gateways = network(log, "dhcp")
    check("10.0.2.15/24" in addresses and "10.0.2.2" in gateways, f"DHCP: {values(log, 'dhcp')}")
    check(values(log, "cards") == ["2"], f"cards: {values(log, 'cards')}")
    check(values(log, "name-server") != [], "no name server")
    check(values(log, "refused") == ["2"] * 10, "wrong network settings are taken")
    check(values(log, "static-wait") == ["0"], "no fixed address")
    check(network(log, "static") == ({"10.0.2.77/24"}, {"10.0.2.2"}), f"fixed address: {values(log, 'static')}")
    check(values(log, "second-card") == ["0"], "a fixed address for the second card is refused")
    check(network(log, "static", 1) == ({"10.0.3.77/24"}, {""}), f"second card: {values(log, 'static')}")
    check(values(log, "server") == ["reached"], "a server is not reached with the fixed address")
    addresses, _ = network(log, "dhcp-again-list")
    check("10.0.2.15/24" in addresses, "back to DHCP")
    check("10.0.2.77/24" not in addresses, "the fixed address stays")

    # No port is open: no listening TCP; UDP and raw sockets only those of asking for an address.
    check(any(line.split()[2].endswith(":0009") for line in values(log, "listening")), "the list of ports is empty")
    for line in values(log, "listening"):
        protocol, local, remote, _ = line.split()
        port, connected = int(local.rsplit(":", 1)[1], 16), int(remote.rsplit(":", 1)[1], 16) != 0
        dhcp = protocol.endswith(("udp", "udp6")) and port in (68, 546)
        icmp = protocol.endswith("raw6") and port == 58
        check(connected or dhcp or icmp, f"an open port: {line}")

    start, late = values(log, "clock-at-start")[0], values(log, "clock")[0]
    check(start.split()[1] >= "2026-", f"the clock starts at {start}")
    check(late.startswith("synchronized ") and seconds_off(late) < 300, f"the clock is {late}")
    check(values(log, "clock-refused") == ["2"] * 2 and values(log, "clock-set") == ["0"], "setting the clock")
    check(int(values(log, "certificates")[0]) > 100, "no certificates")
    check(values(log, "keyboard-broken") == [], "keyboards: " + str(values(log, "keyboard-broken")))
    check(values(log, "keyboard-refused") == ["2"] * 2, "a keyboard outside the list is taken")
    check(values(log, "typed") == ["zyß"], f"the German keyboard gives {values(log, 'typed')}")


def secure(machine):
    """Secure Boot was really on: the kernel saw it, and the firmware still has it switched on."""
    log = machine.log()
    check("hangar-rescue: secure boot 3" in log, "the kernel does not see Secure Boot")
    kept = run("virt-fw-vars", "-i", machine.vars, "-p").stdout.decode()
    check(re.search(r"^SecureBootEnable +: bool: ON$", kept, re.M), "the firmware has Secure Boot off")


def case(name, image, results, real):
    firmware, medium = CASES[name]
    machine = Machine(name, image, results)
    try:
        if firmware == "snakeoil":
            machine.wait("Access Denied", 60)
            time.sleep(10)
            machine.picture("refused")
            check("hangar-rescue:" not in machine.log(), "started although the firmware does not trust Microsoft")
            check(set(machine.writes().values()) == {0}, "something was written")
            return
        if name == "damaged":
            machine.wait("hangar-rescue: stopped: the system on the stick is damaged", START_SECONDS)
            time.sleep(1)
            machine.picture("stopped")
            check(set(machine.writes().values()) == {0}, "something was written")
            return
        began = time.monotonic()
        time.sleep(4)
        machine.picture("menu")
        machine.wait("hangar-rescue: program starts", START_SECONDS)
        print(f"  started after {time.monotonic() - began:.0f} s", flush=True)
        # The firmware sets the clock of the computer itself at its start; from here on nobody may.
        machine.ask("query-status")
        machine.events.clear()
        if real:
            time.sleep(15)
            machine.picture("program")
            check("program ended" not in machine.log(), "the program ends by itself")
        else:
            machine.wait("test: type now", 120)
            machine.type("y", "z", "minus", "ret")
            machine.wait("hangar-rescue: program ended with 3", 20)
            time.sleep(1)
            machine.picture("ended")
            check(log_starts(machine) == 1, "the program starts again without being asked")
            # Three keys at once that must do nothing, then "Start it again".
            machine.ask("send-key", keys=[{"type": "qcode", "data": key} for key in ("ctrl", "alt", "delete")])
            time.sleep(1)
            machine.type("9", "ret", "1", "ret")
            machine.wait("test: start 3", 20)
        check(set(machine.writes().values()) == {0}, f"something was written: {machine.writes()}")
        if not real:
            try:
                machine.process.wait(60)
            except subprocess.TimeoutExpired:
                raise Failed("the computer does not switch off") from None
        if firmware:
            secure(machine)
        else:
            check("hangar-rescue: secure boot 3" not in machine.log(), "Secure Boot without UEFI")
        if not real:
            look_inside(machine, medium, (results / "version").read_text().strip())
            if firmware:
                check(values(machine.log(), "secure-boot") == ["3"], "Secure Boot is off")
                check("[integrity]" in values(machine.log(), "lockdown")[0], "the kernel is not locked down")
                check(any("Secure boot enabled" in line for line in values(machine.log(), "kernel-says")),
                      "the kernel does not say that Secure Boot is on")
            # QEMU's last words include whether the computer's clock was set.
            for line in machine.answers:
                machine.events.append(json.loads(line).get("event"))
            check("RTC_CHANGE" not in machine.events, "the clock of the computer was set")
    finally:
        machine.close()
    for path, before in machine.before.items():
        check(digest(path) == before, f"{path.name} was changed")


def main():
    arguments = [a for a in sys.argv[1:] if a != "--real"]
    image, results = Path(arguments[0]), Path(arguments[1])
    names = arguments[2:] or list(CASES)
    for server in (time_server, web_server):
        threading.Thread(target=server, daemon=True).start()
    failed = []
    for name in names:
        print(name, flush=True)
        try:
            case(name, image, results, "--real" in sys.argv)
            print("  ok", flush=True)
        except Failed as reason:
            failed.append(name)
            print(f"  FAILED: {reason}", flush=True)
    sys.exit(f"failed: {' '.join(failed)}" if failed else 0)


def log_starts(machine):
    return machine.log().count("hangar-rescue: program starts")


if __name__ == "__main__":
    main()
