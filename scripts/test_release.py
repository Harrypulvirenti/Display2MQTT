"""Portable release checks. No compiler, network or real Windows programs."""
import hashlib
from itertools import cycle, product
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch
import zipfile

from local_data import check_local_data

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tests/tooling"))
from test_build_windows import image, stage_ui_image, ui_image

PROGRAMS = ("display2mqtt.exe", "display2mqtt-launcher.exe", "display2mqtt-ui.exe")
ARCHIVE = "Display2MQTT-1.2.3-windows-x86_64.zip"
NOTICES = "THIRD-PARTY-NOTICES.txt"
TERMS = "MICROSOFT-TERMS.txt"


@patch.dict(os.environ, GITHUB_ACTIONS="false")
class LocalData(unittest.TestCase):
    def assert_detected(self, kind, value):
        mixed = "".join(c.upper() if i % 2 else c.lower() for i, c in enumerate(value))
        for text, codec, offset in product((value.lower(), value.upper(), mixed),
                                           ("utf-8", "utf-16le", "utf-16be"), (0, 1)):
            with self.subTest(text=text, codec=codec, offset=offset):
                data = b"\xff" * offset + text.encode(codec) + b"\xff"
                with self.assertRaisesRegex(ValueError, f"^fixture: possible local {kind}$"):
                    check_local_data("fixture", data)

    @patch("local_data.getpass.getuser", return_value="synthetic_builder")
    @patch("local_data.Path.cwd", return_value=Path("/synthetic/work"))
    @patch("local_data.Path.resolve", return_value=Path("/fixture/repo/scripts/local_data.py"))
    def test_normalized_paths(self, _file, _cwd, _user):
        markers = ("/Users/", "/private/", "/opt/homebrew/", "/synthetic/work", "/fixture/repo")
        separators = (("/",), ("\\",), ("//",), ("\\\\",), ("\\", "/"), ("/", "\\"), ("\\/\\",))
        for marker, variants in product(markers, separators):
            runs = cycle(variants)
            path = "".join(next(runs) if c == "/" else c for c in marker)
            self.assert_detected("path", "C:" + path + "synthetic")

    def test_hosted_paths_and_prose(self):
        for account in ("runner", "runneradmin", "build"):
            with self.subTest(account=account), patch("local_data.getpass.getuser", return_value=account):
                self.assert_detected("account", account)
                with patch.dict(os.environ, GITHUB_ACTIONS="true"):
                    check_local_data("fixture", f"test {account} and tools/{account}.rs".encode())
                    for path in (r"D:\a\project\project", r"C:\hostedtoolcache\windows",
                                 rf"D:\profiles\{account}\src", rf"C:\Users\{account}\src"):
                        self.assert_detected("path", path)
                    for value in (f"/home/{account}/src", f"{account}@example.org"):
                        self.assert_detected("account", value)
                    for field, sep in product(("user", "username", "account", "owner"), (": ", "=")):
                        self.assert_detected("account", field + sep + account)

    def test_normalized_accounts(self):
        for account in ("éxample_builder", "ÉXAMPLE_BUILDER", "straße_fixture"):
            with patch("local_data.getpass.getuser", return_value=account):
                self.assert_detected("account", account)

    def test_composed_and_decomposed_accounts(self):
        composed = "éxample_builder"
        decomposed = "e\u0301xample_builder"
        for account, content in ((composed, decomposed), (decomposed, composed)):
            with patch("local_data.getpass.getuser", return_value=account):
                self.assert_detected("account", content)


class Release(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        (self.root / "scripts").mkdir()
        for script in ("package-release.py", "verify-windows.py", "local_data.py"):
            shutil.copy(ROOT / "scripts" / script, self.root / "scripts")
        (self.root / "config").mkdir()
        (self.root / "config/example.toml").write_bytes(b"# Synthetic example")
        (self.root / "LICENSE").write_bytes(b"Synthetic licence")
        self.terms = self.root / "packaging" / TERMS
        self.terms.parent.mkdir()
        shutil.copy(ROOT / "packaging" / TERMS, self.terms)
        self.stage = self.root / "stage"
        self.stage.mkdir()
        (self.stage / NOTICES).write_bytes(b"Synthetic licence notice\r\n")
        self.out = self.root / "release"
        for index, name in enumerate(PROGRAMS[:2]):
            self.put(name, image(subsystem=2 if index else 3) + bytes([index]))
        self.put(PROGRAMS[2], stage_ui_image(self.root))

    def test_rejects_ui_without_icon(self):
        self.put(PROGRAMS[2], image(subsystem=2))
        self.package("missing icon resource directory")

    def put(self, name, data, version="1.2.3", commit="a" * 40):
        (self.stage / name).write_bytes(data)
        digest = hashlib.sha256(data).hexdigest()
        (self.stage / (name + ".build")).write_text(f"{name} {version} {commit} {digest}\n")

    def package(self, error=None, user="synthetic_builder"):
        result = subprocess.run([sys.executable, self.root / "scripts/package-release.py",
                                 self.stage, self.out], cwd=self.root, capture_output=True, text=True,
                                env=dict(os.environ, LOGNAME=user, USER=user, GITHUB_ACTIONS="false"))
        if error:
            self.assertNotEqual(result.returncode, 0)
            self.assertIn(error, result.stderr)
            self.assertFalse(self.out.exists())
        else:
            self.assertEqual(result.returncode, 0, result.stderr)
        return result

    def test_missing_terms(self):
        self.terms.unlink()
        self.package(TERMS)

    def test_empty_terms(self):
        for data in (b"", b" \t\r\n"):
            with self.subTest(data=data):
                self.out = self.root / f"release-{len(data)}"
                self.terms.write_bytes(data)
                self.package(f"empty {TERMS}")

    def test_exact_archive_and_sums(self):
        self.package()
        self.assertEqual(sorted(p.name for p in self.out.iterdir()), [ARCHIVE, "SHA256SUMS"])
        archive = self.out / ARCHIVE
        with zipfile.ZipFile(archive) as z:
            expected = {name: (self.stage / name).read_bytes() for name in PROGRAMS}
            expected[NOTICES] = (self.stage / NOTICES).read_bytes()
            expected[TERMS] = self.terms.read_bytes()
            expected["LICENSE"] = (self.root / "LICENSE").read_bytes()
            expected["example.toml"] = (self.root / "config/example.toml").read_bytes()
            self.assertEqual(sorted(z.namelist()), sorted([*expected, "SHA256SUMS"]))
            for name, data in expected.items():
                self.assertEqual(z.read(name), data)
            self.assertEqual(z.read("SHA256SUMS"), "".join(
                f"{hashlib.sha256(expected[n]).hexdigest()}  {n}\n"
                for n in sorted(expected)).encode())
        self.assertEqual((self.out / "SHA256SUMS").read_bytes(),
                         f"{hashlib.sha256(archive.read_bytes()).hexdigest()}  {ARCHIVE}\n".encode())

    def test_reproducible(self):
        self.package()
        first = self.out
        self.out = self.root / "again"
        for path in self.stage.iterdir():
            os.utime(path, (1000000000, 1000000000))
        self.package()
        for name in (ARCHIVE, "SHA256SUMS"):
            self.assertEqual((first / name).read_bytes(), (self.out / name).read_bytes())

    def test_mixed_versions_and_commits(self):
        for version, commit in [("1.2.4", "a"), ("1.2.3", "b")]:
            with self.subTest(version=version):
                self.put(PROGRAMS[2], image(subsystem=2), version, commit * 40)
                self.package("different builds")

    def test_invalid_receipt(self):
        for version in ("../escape", "1.2", "1.02.3", "1.2.3\nextra"):
            with self.subTest(version=version):
                self.put(PROGRAMS[0], image(), version)
                self.package("invalid build record")

    def test_changed_binary(self):
        (self.stage / PROGRAMS[1]).write_bytes(image(subsystem=2) + b"changed")
        self.package("checksum")

    def test_swapped_gui_programs_and_records(self):
        for suffix in ("", ".build"):
            a, b = (self.stage / (name + suffix) for name in PROGRAMS[1:])
            first, second = a.read_bytes(), b.read_bytes()
            a.write_bytes(second)
            b.write_bytes(first)
        self.package("wrong program")

    def test_duplicate_program(self):
        self.put(PROGRAMS[2], (self.stage / PROGRAMS[1]).read_bytes())
        self.package("duplicate program")

    def test_private_data(self):
        for name, marker, kind in [
                (PROGRAMS[0], "/uSeRs/synthetic/project", "path"),
                (PROGRAMS[1], "/private/synthetic", "path"),
                (PROGRAMS[2], "/opt/homebrew/synthetic", "path"),
                (NOTICES, "SYNTHETIC_BUILDER", "account"),
                ("LICENSE", "synthetic_builder", "account"),
                ("example.toml", "/Users/synthetic", "path")]:
            path = (self.root / "config" / name if name == "example.toml" else
                    self.root / name if name == "LICENSE" else self.stage / name)
            original = path.read_bytes()
            for codec in ("utf-8", "utf-16le", "utf-16be"):
                with self.subTest(name=name, codec=codec):
                    self.out = self.root / (name + codec)
                    data = original + marker.encode(codec)
                    if name in PROGRAMS:
                        self.put(name, data)
                    else:
                        path.write_bytes(data)
                    result = self.package(f"{name}: possible local {kind}")
                    self.assertEqual(result.stdout, "")
                    self.assertEqual(result.stderr, f"Cannot package release: {name}: possible local {kind}\n")
            if name in PROGRAMS:
                self.put(name, original)
            else:
                path.write_bytes(original)

    def test_checks_generated_sums(self):
        # A synthetic account matching a digest prefix occurs only in the generated list.
        user = hashlib.sha256((self.root / "LICENSE").read_bytes()).hexdigest()[:16]
        self.package("SHA256SUMS: possible local account", user)

    def test_verifies_every_image(self):
        for name in PROGRAMS:
            with self.subTest(name=name):
                original = (self.stage / name).read_bytes()
                data = (ui_image((self.root / "crates/ui/src/icon.ico").read_bytes(), name=b"unapproved.dll")
                        if name == PROGRAMS[2] else image(b"unapproved.dll", 3 if name == PROGRAMS[0] else 2))
                self.put(name, data)
                self.package("unexpected DLL")
                self.put(name, original)

    def test_missing_notices(self):
        (self.stage / NOTICES).unlink()
        self.package("unexpected or missing")

    def test_empty_notices(self):
        for data in (b"", b" \t\r\n"):
            with self.subTest(data=data):
                (self.stage / NOTICES).write_bytes(data)
                self.package("empty THIRD-PARTY-NOTICES.txt")

    def test_exact_input(self):
        extra = self.stage / "private.toml"
        extra.touch()
        self.package("unexpected or missing")
        extra.unlink()
        (self.stage / PROGRAMS[2]).unlink()
        self.package("unexpected or missing")

    def test_linked_inputs(self):
        source = self.stage / PROGRAMS[0]
        other = self.root / "other"
        source.rename(other)
        source.symlink_to(other)
        self.package("linked")
        source.unlink()
        os.link(other, source)
        self.package("linked")

    def test_output_outside_stage(self):
        self.out = self.stage / "release"
        self.package("outside staging")

    def test_previous_output_untouched(self):
        self.out.mkdir()
        old = self.out / ARCHIVE
        old.write_bytes(b"old")
        result = subprocess.run([sys.executable, ROOT / "scripts/package-release.py",
                                 self.stage, self.out], capture_output=True, text=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("already exists", result.stderr)
        self.assertEqual(old.read_bytes(), b"old")


if __name__ == "__main__":
    unittest.main()
