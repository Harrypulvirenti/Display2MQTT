import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch
import zipfile

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import test_ui_windows as probe


class Window(unittest.TestCase):
    @patch.object(probe, "prepare")
    @patch.object(subprocess, "Popen")
    @patch.object(subprocess, "run")
    def test_driver_requires_completion_for_the_requested_scenario(self, run, launch, prepare):
        ui = launch.return_value
        ui.pid = 123
        ui.returncode = 0
        ui.wait.return_value = 0
        for output in (b"", b"WINDOW-PASS C\r\n", b"Displays ready\r\nWINDOW-PASS B\r\n"):
            with self.subTest(output=output), tempfile.TemporaryDirectory() as folder:
                run.return_value = subprocess.CompletedProcess([], 0, stdout=output)
                ui.poll.side_effect = [None, 0]
                if output.endswith(b"WINDOW-PASS B\r\n"):
                    probe.exercise(None, Path(folder), "B")
                else:
                    with self.assertRaisesRegex(RuntimeError, "completion marker"):
                        probe.exercise(None, Path(folder), "B")

    def test_sibling_is_isolated_and_requires_real_confirmation_protocol(self):
        with tempfile.TemporaryDirectory() as folder:
            work = Path(folder)
            archive = work / "portable.zip"
            with zipfile.ZipFile(archive, "w") as z:
                z.writestr(probe.CLI, b"shipping CLI")
                z.writestr(probe.UI, b"shipping UI")
            original = archive.read_bytes()
            docs = [dict(profile_order=["Desk", "Cable", "Both"], effective_mqtt=None),
                    dict(running=False), dict(text="fixture"), dict(path="fixture")]
            with patch.object(subprocess, "check_output", side_effect=[json.dumps(d) for d in docs]):
                probe.prepare(archive, work, {"APPDATA": str(work / "roaming")}, "F")
            self.assertEqual(archive.read_bytes(), original)
            self.assertEqual((work / probe.UI).read_bytes(), b"shipping UI")
            self.assertEqual((work / "original" / probe.CLI).read_bytes(), b"shipping CLI")

            def run(args, answer="", expected=0):
                result = subprocess.run([work / probe.CLI, "--json", "--config", "fixture", *args],
                                        input=answer, cwd=work, text=True, capture_output=True, timeout=5)
                self.assertEqual(result.returncode, expected, result.stderr)
                return [json.loads(line) for line in result.stdout.splitlines()]

            preview, = run(["config", "init", "--dry-run"])
            rows, = run(["displays", "list"])
            self.assertIsNone(preview["revision"])
            self.assertEqual(preview["profile_order"], ["current", "dp_only", "hdmi_only"])
            self.assertEqual(rows["displays"], run(["status"])[0]["displays"])
            self.assertEqual(run(["status"])[0]["profile"], "Both")
            apply = ["profiles", "apply", "--confirm", "15", "--progress"]
            for stale in (["--", "Desk"], ["--revision", "", "--", "Desk"]):
                run([*apply, *stale], "keep\n", expected=2)
            apply += ["--revision", "opaque", "--"]
            run([*apply, "Cable"], expected=2)
            self.assertFalse((work / "rolled-back").exists())
            progress, kept = run([*apply, "Desk"], "keep\n")
            self.assertEqual(progress["event"], "confirmation_required")
            self.assertEqual(kept["outcome"], "applied")
            self.assertEqual(run([*apply, "Cable"])[1]["outcome"], "rolled_back")
            self.assertEqual(run(["status"])[0]["profile"], "Desk")
            run([*apply, "Desk"], "keep\n", expected=2)
            run(["restore", "--extend"], expected=2)
