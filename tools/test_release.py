import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import release  # noqa: E402

FILES = {
    "Cargo.toml": '[workspace.package]\nversion = "0.2.0"\n\n[dependencies]\nserde = { version = "1" }\n',
    "web/package.json": '{\n  "name": "web",\n  "version": "0.2.0"\n}\n',
    "docker-compose.yml": "image: server:${HANGAR_BACKUP_VERSION:-0.1.0}\n",
    ".env.example": "# HANGAR_BACKUP_VERSION=0.1.0\n",
    "Cargo.lock": '[[package]]\nname = "hangar-backup-server"\nversion = "0.2.0"\n\n'
    '[[package]]\nname = "serde"\nversion = "0.2.0"\nsource = "registry"\n',
    "web/src/changelog.json": '[{"version": "0.2.0", "date": null, "items": [{"en": "Größer."}]},'
    ' {"version": "0.1.0", "date": "2026-12-23", "items": [{"en": "Old."}]}]',
}


class ReleaseTest(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        for name, text in FILES.items():
            path = self.root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text, encoding="utf-8", newline="\n")

    def text(self, name):
        return (self.root / name).read_text(encoding="utf-8")

    def test_a_release_names_one_version_everywhere_and_has_a_date(self):
        with self.assertRaisesRegex(release.ReleaseError, "docker-compose.yml says 0.1.0.*Cargo.toml says 0.2.0;.*no date"):
            release.check(self.root)
        release.prepare(self.root, "0.2.0", "2027-01-02", 230)
        self.assertEqual(release.check(self.root), "0.2.0")
        self.assertIn(":-0.2.0}", self.text("docker-compose.yml"))
        self.assertIn('version = "0.2.0+230"', self.text("Cargo.toml"))
        self.assertIn('"version": "0.2.0+230"', self.text("web/package.json"))
        self.assertIn('server"\nversion = "0.2.0+230"', self.text("Cargo.lock"))
        self.assertIn('serde = { version = "1" }', self.text("Cargo.toml"))
        self.assertEqual(release.changelog(self.root)[0]["date"], "2027-01-02")
        self.assertEqual(release.notes(self.root), "- Größer.")
        release.put(self.root, "web/package.json", release.SOURCES["web/package.json"], "0.2.0+229")
        with self.assertRaisesRegex(release.ReleaseError, "package.json says 0.2.0.229"):
            release.check(self.root)

    def test_only_what_the_changelog_describes_is_released(self):
        for version in ("0.3.0", "0.2", "0.2.0-1"):
            with self.assertRaises(release.ReleaseError):
                release.prepare(self.root, version, "2027-01-02", 230)
        self.assertEqual(self.text("docker-compose.yml"), FILES["docker-compose.yml"])

    def test_the_next_version_leaves_the_published_image_alone(self):
        with self.assertRaisesRegex(release.ReleaseError, "not released yet"):
            release.start_next(self.root, "0.3.0")
        release.prepare(self.root, "0.2.0", "2027-01-02", 230)
        with self.assertRaisesRegex(release.ReleaseError, "not after"):
            release.start_next(self.root, "0.2.0")
        release.start_next(self.root, "0.10.0")
        self.assertIn('version = "0.10.0"', self.text("Cargo.toml"))
        self.assertIn('server"\nversion = "0.10.0"', self.text("Cargo.lock"))
        self.assertIn('serde"\nversion = "0.2.0"', self.text("Cargo.lock"))
        self.assertIn(":-0.2.0}", self.text("docker-compose.yml"))
        self.assertEqual(release.changelog(self.root)[0]["items"], [])
        with self.assertRaises(release.ReleaseError):
            release.check(self.root)


if __name__ == "__main__":
    unittest.main()
