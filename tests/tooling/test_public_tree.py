"""Exercise the publication check on a copy with no version control."""
import tempfile
import unittest
import zlib
from pathlib import Path
from unittest.mock import patch

from scripts import public_tree as check


class PublicTree(unittest.TestCase):
    def test_planted_data(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            page = root / "notes.md"
            page.write_text("Example layout")
            self.assertEqual(list(check.problems(root)), [])
            with patch.object(check, "BLOCKED", check.BLOCKED | {check.fingerprint("draftbot")}):
                for example in ("DraftBot", "C:" + r"\Users" + r"\Sample\notes",
                                "/" + "home/" + "sample/project", "settings." + "local.md",
                                "DISPLAY" + "#QRS4321#5&abcd", "serial" + "=sample123",
                                "hardware_id = " + '"QRS4321"', "project" + "_state.md",
                                "sample" + "@example.org"):
                    with self.subTest(example=example):
                        page.write_text(example)
                        errors = list(check.problems(root))
                        self.assertTrue(errors)
                        self.assertNotIn(example, str(errors))
                page.write_text("Example layout")
                page.rename(root / "draftbot.md")
                self.assertTrue(list(check.problems(root)))

    def test_identity_and_binary(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            licence = Path(__file__).resolve().parents[2] / "LICENSE"
            (root / "LICENSE").write_bytes(licence.read_bytes())
            self.assertEqual(list(check.problems(root)), [])
            credit = licence.read_text().splitlines()[2]
            for data in (credit.encode(), b"b\0i\0n\0"):
                (root / "data").write_bytes(data)
                self.assertTrue(list(check.problems(root)))
                self.assertNotIn(credit, str(list(check.problems(root))))

    def test_picture_metadata(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "preview.png"
            picture = (Path(__file__).resolve().parents[2] / "docs/images/tray.png").read_bytes()
            path.write_bytes(picture)
            self.assertEqual(list(check.problems(path.parent)), [])
            chunk = b"tEXtAuthor\0Example"
            metadata = (len(chunk)-4).to_bytes(4, "big") + chunk + zlib.crc32(chunk).to_bytes(4, "big")
            for data in (picture[:-12] + metadata + picture[-12:],
                         picture + b"extra", picture[:-1]):
                with self.subTest(length=len(data)):
                    path.write_bytes(data)
                    self.assertTrue(list(check.problems(path.parent)))

    def test_private_examples(self):
        for example in ('password' + ' = "fixture value"', '"token"' + ': "fixture42"',
                        'api_key' + '=fixture42', 'key' + ": 'fixture42'",
                        r"R:\Profiles" + r"\Sample User", "Q:/Documents and Settings" + "/Sample",
                        "Users" + r"\Sample\notes", "D:/Users/" + "Sample",
                        r"F:\People" + r"\Sample User\AppData\Roaming",
                        *("lab." + suffix for suffix in ("local", "lan", "internal", "home.arpa"))):
            with self.subTest(example=example):
                self.assertIsNotNone(check.inspect(example, []))

    def test_workflow_names(self):
        with patch.object(check, "BLOCKED", {check.fingerprint("draft-run")}):
            self.assertIsNotNone(check.inspect("run draft-run.py", []))

    def test_public_examples(self):
        for example in ('password = "<your password>"', 'token: $TOKEN', 'key = "REDACTED"',
                        'password = "********"', 'get("key")', 'broker.example',
                        'homeassistant.local', 'CLAUDE.md'):
            with self.subTest(example=example):
                self.assertIsNone(check.inspect(example, []))
        for code in ("let password = settings.password;", "pub token: Option<String>"):
            self.assertIsNone(check.inspect(code, [], ".rs"))

    def test_shell_assignments(self):
        assignment = "export MQTT_PASSWORD="
        self.assertEqual(check.inspect(assignment + "fixture42", [], ".sh"), "literal credential")
        for value in ("$VALUE", "${VALUE}", "$(read_value)", "`read_value`", "<password>", "redacted"):
            with self.subTest(value=value):
                self.assertIsNone(check.inspect(assignment + value, [], ".sh"))

    def test_empty_quoted_values(self):
        for suffix in (".ps1", ".sh", ".toml", ".rs", ""):
            for value in ('""', "''"):
                with self.subTest(suffix=suffix, value=value):
                    self.assertIsNone(check.inspect("password=" + value, [], suffix))
