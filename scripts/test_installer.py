"""Offline installer packaging checks using the existing synthetic PE fixtures."""
import importlib.util
from pathlib import Path
import unittest
from unittest.mock import patch
import zipfile
import test_release as release

ROOT = Path(__file__).resolve().parents[1]


class Installer(unittest.TestCase):
    def setUp(self):
        self.fixture = release.Release()
        self.fixture.setUp()
        self.addCleanup(self.fixture.doCleanups)
        self.fixture.package()
        self.archive = self.fixture.out / release.ARCHIVE

    def builder(self):
        spec = importlib.util.spec_from_file_location("builder", ROOT / "scripts/build-installer.py")
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        return module

    def test_exact_payload_and_notices(self):
        original = self.archive.read_bytes()
        dest = self.fixture.root / "payload"
        self.assertEqual(self.builder().extract(self.archive, dest), "1.2.3")
        with zipfile.ZipFile(self.archive) as z:
            portable_only = {"example.toml", "SHA256SUMS"}
            self.assertTrue(portable_only.issubset(z.namelist()))
            shared = set(z.namelist()) - portable_only
            self.assertIn(release.TERMS, shared)
            self.assertEqual({p.name for p in dest.iterdir()}, shared | {"Display2MQTT.version"})
            for name in shared:
                self.assertEqual(z.read(name), (dest / name).read_bytes())
        self.assertEqual(self.archive.read_bytes(), original)
        self.assertEqual((dest / "Display2MQTT.version").read_text(), "1.2.3")

    def test_tampering_stops_compilation(self):
        builder = self.builder()
        with zipfile.ZipFile(self.archive, "a") as z:
            z.writestr("../extra", b"unexpected")
        with self.assertRaises(ValueError):
            builder.extract(self.archive, self.fixture.root / "payload")

    def test_compiler_failure_no_output(self):
        builder = self.builder()
        output = self.fixture.root / "installer"
        with patch.object(builder.subprocess, "run", side_effect=OSError), self.assertRaises(OSError):
            builder.compile_setup(self.archive, output, Path("ISCC.exe"), self.fixture.root / "LICENSE")
        self.assertFalse(output.exists())

    def test_older_fixture_isolated(self):
        builder = self.builder()
        output = self.fixture.root / "older"
        original = self.archive.read_bytes()

        def compiler(cmd, check):
            work = cmd[1].parent
            self.assertEqual((work / "payload/Display2MQTT.version").read_bytes(), b"0.0.0")
            self.assertIn('ReleaseVersion "0.0.0"', cmd[1].read_text())
            (work / "output").mkdir()
            (work / "output/Display2MQTT-0.0.0-windows-x86_64-setup.exe").write_bytes(b"MZtest")

        with patch.object(builder.subprocess, "run", compiler):
            builder.compile_setup(self.archive, output, Path("ISCC.exe"), self.fixture.root / "LICENSE",
                                  test_older=True)
        self.assertEqual([p.name for p in output.iterdir()], ["test-only.exe"])
        self.assertEqual(self.archive.read_bytes(), original)

    def test_single_microsoft_licence_page(self):
        lines = (ROOT / "packaging/display2mqtt.iss").read_text().splitlines()
        self.assertEqual([line for line in lines if line.lower().startswith("licensefile=")],
                         [f"LicenseFile=payload\\{release.TERMS}"])
        self.assertIn("WizardLicense=Microsoft runtime terms", lines)

    def test_uninstall_feedback(self):
        script = (ROOT / "packaging/display2mqtt.iss").read_text()
        body = script.split("procedure CurUninstallStepChanged")[1]
        self.assertIn("UninstallProgressForm.StatusLabel.Repaint", script)
        self.assertLess(body.index("ShowStatus('Checking"), body.index("Maintenance('preview'"))
        self.assertLess(body.index("ShowStatus('Stopping"), body.index("Maintenance(Action"))
        self.assertIn("Detail = 'Previous discovery'", body)
        self.assertIn("Detail = 'Discovery unknown'", body)
        self.assertIn("Discovery history could not be checked", body)
        self.assertIn("Detail <> 'No MQTT'", body)
        self.assertIn("Detail <> 'Done'", body)
        self.assertIn("usPostUninstall", body)
        self.assertNotIn("MsgBox(Detail, mbInformation", body)

    def test_user_only_and_small_pascal(self):
        script = (ROOT / "packaging/display2mqtt.iss").read_text()
        for item in ["PrivilegesRequired=lowest", "DefaultDirName={userpf}\\Display2MQTT",
                     "CloseApplications=no", "RestartApplications=no", "{userprograms}",
                     "Inno-LICENSE.txt", "UninstallSilent", "WizardSilent"]:
            self.assertIn(item, script)
        self.assertNotIn("PrivilegesRequiredOverridesAllowed", script)
        self.assertLessEqual(len(script.split("[Code]")[1].splitlines()), 200)


if __name__ == "__main__":
    unittest.main()
