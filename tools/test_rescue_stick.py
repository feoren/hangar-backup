import re
import shutil
import subprocess
import sys
import unittest
from pathlib import Path

IMAGE = Path(__file__).resolve().parent / "rescue-stick" / "image"
sys.path.insert(0, str(IMAGE))
import kernel  # noqa: E402

NEEDS = {
    "kernel/drivers/scsi/sd_mod.ko.xz": ["kernel/drivers/scsi/scsi_mod.ko.xz"],
    "kernel/drivers/scsi/scsi_mod.ko.xz": [],
    "kernel/drivers/scsi/st.ko.xz": ["kernel/drivers/scsi/scsi_mod.ko.xz"],
    "kernel/drivers/md/raid1.ko.xz": ["kernel/drivers/md/md-mod.ko.xz"],
    "kernel/drivers/md/md-mod.ko.xz": [],
    "kernel/fs/ext4/ext4.ko.xz": [],
    "kernel/fs/squashfs/squashfs.ko.xz": [],
}


class DriversTest(unittest.TestCase):
    def test_a_rule_adds_and_an_exclamation_mark_takes_away(self):
        kept = kernel.select(set(NEEDS), ["kernel/drivers/scsi/s*", "!kernel/drivers/scsi/st.ko"])
        self.assertEqual({Path(name).name for name in kept}, {"sd_mod.ko.xz", "scsi_mod.ko.xz"})

    def test_a_rule_that_fits_nothing_is_an_error(self):
        # A new kernel may rename a driver; then the stick would silently lack it.
        with self.assertRaisesRegex(SystemExit, "nothing fits kernel/gone/"):
            kernel.select(set(NEEDS), ["kernel/drivers/scsi/*", "kernel/gone/*"])

    def test_what_a_driver_needs_comes_along(self):
        self.assertIn("kernel/drivers/md/md-mod.ko.xz", kernel.closure({"kernel/drivers/md/raid1.ko.xz"}, NEEDS))

    def test_file_systems_of_the_computer_and_raid_are_forbidden(self):
        self.assertEqual(kernel.forbidden(set(NEEDS)), {name for name in NEEDS if "/md/" in name or "/ext4/" in name})

    def test_every_keyboard_has_a_name_of_its_own(self):
        rows = [line.split("\t") for line in kernel.patterns((IMAGE / "keymaps.txt").read_text("utf-8"))]
        self.assertTrue(all(len(row) == 4 for row in rows))
        self.assertEqual(len({row[0] for row in rows}), len(rows))

    @unittest.skipUnless(sys.platform == "linux" and shutil.which("bash"), "needs the bash of the image")
    def test_the_sources_are_linked_to_the_tag_of_the_release(self):
        line = re.search(r"^ *(tag=.*)$", (IMAGE / "iso.sh").read_text("utf-8"), re.MULTILINE)[1]
        for version, tag in {"0.2.0-231": "v0.2.0", "0.2.0": "v0.2.0", "0.3.0-rc1-231": "v0.3.0-rc1"}.items():
            named = subprocess.run(
                ["bash", "-c", f'version="$1"; {line}; echo "$tag"', "-", version],
                check=True, capture_output=True, text=True,
            )
            self.assertEqual(named.stdout.strip(), tag)
        self.assertNotIn("v@VERSION@", (IMAGE / "sources.txt").read_text("utf-8"))


if __name__ == "__main__":
    unittest.main()
