import hashlib
import tempfile
import unittest
from pathlib import Path

from . import build


class Packages(unittest.TestCase):
    def test_a_package_without_a_signature_says_so_in_its_name(self):
        for kind in ("deb", "rpm", "msi", "pkg"):
            with self.subTest(kind):
                self.assertIn("-unsigned." + kind, build.names(kind, "0.3.0", "x86_64", False))
                self.assertNotIn("unsigned", build.names(kind, "0.3.0", "x86_64", True))
        self.assertEqual(build.names("deb", "0.3.0", "aarch64", True), "hangar-backup-agent_0.3.0_arm64.deb")
        self.assertEqual(build.names("rpm", "0.3.0", "aarch64", True), "hangar-backup-agent-0.3.0-1.aarch64.rpm")

    def test_the_build_number_follows_the_version(self):
        for kind, name in (
            ("deb", "hangar-backup-agent_0.3.0-372_amd64.deb"),
            ("rpm", "hangar-backup-agent-0.3.0-372.x86_64.rpm"),
            ("msi", "hangar-backup-agent-0.3.0-372-windows-x86_64.msi"),
            ("pkg", "hangar-backup-agent-0.3.0-372-macos-x86_64.pkg"),
        ):
            self.assertEqual(build.names(kind, "0.3.0", "x86_64", True, 372), name)
        self.assertEqual(build.nfpm_config(Path("agent"), "x86_64", "0.3.0", None, 372)["release"], "372")

    def test_the_installed_program_is_no_file_of_the_package(self):
        config = build.nfpm_config(Path("agent"), "x86_64", "0.3.0", None)
        targets = [entry["dst"] for entry in config["contents"]]
        self.assertIn("/usr/lib/hangar-backup-agent/hangar-backup-agent", targets)
        self.assertFalse(any(target.startswith(("/usr/local", "/var", "/etc")) for target in targets))
        self.assertNotIn("rpm", config)
        signed = build.nfpm_config(Path("agent"), "x86_64", "0.3.0", "key.asc")
        self.assertIn("signature", signed["rpm"])
        self.assertIn("signature", signed["deb"])
        for script in config["scripts"].values():
            self.assertTrue(Path(script).is_file(), script)

    def test_a_download_with_another_hash_is_refused_and_removed(self):
        with tempfile.TemporaryDirectory() as folder:
            there = Path(folder) / "tool.zip"
            there.write_bytes(b"not the pinned one")
            with self.assertRaises(SystemExit):
                build.fetch("https://example.invalid/tool.zip", "0" * 64, Path(folder))
            self.assertFalse(there.exists())
            there.write_bytes(b"pinned")
            found = build.fetch("https://example.invalid/tool.zip", hashlib.sha256(b"pinned").hexdigest(), Path(folder))
            self.assertEqual(found, there)

    def test_the_version_is_that_of_cargo(self):
        self.assertRegex(build.cargo_version(), r"^\d+\.\d+\.\d+$")


if __name__ == "__main__":
    unittest.main()
