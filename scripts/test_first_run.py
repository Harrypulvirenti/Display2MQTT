import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


class FirstRun(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = root = Path(tmp.name)
        for directory in ("scripts", "config", "docs", "dist"):
            (root / directory).mkdir()
        shutil.copy(Path(__file__).with_name("package-first-run.sh"), root / "scripts")
        shutil.copy(Path(__file__).with_name("local_data.py"), root / "scripts")
        (root / "config/example.toml").write_text("example")
        (root / "docs/first-run.md").write_text("Guide")
        (root / "docs/startup-test.md").write_text("Sign in")
        (root / "docs/hardware-validation.md").write_text("Results")
        self.tool("git", """
case "$1" in
    status) echo "$DIRTY" ;;
    rev-parse) echo abc123 ;;
    *) exit 2 ;;
esac
""")
        self.tool("cargo", """echo '{"packages":[{"name":"display2mqtt","version":"1.2.3"}]}'""")
        self.tool("scripts/build-windows.sh", """
touch called
[ -z "$FAIL_BUILD" ] || exit 101
cd "${1:-dist}"
printf '%s' "$IMAGE" > display2mqtt.exe
shasum -a 256 display2mqtt.exe > display2mqtt.exe.sha256
cp display2mqtt.exe display2mqtt-launcher.exe
shasum -a 256 display2mqtt-launcher.exe > display2mqtt-launcher.exe.sha256
if [ "$BAD_LAUNCHER" ]; then echo bad >> display2mqtt-launcher.exe; fi
if [ "$BAD" ]; then echo bad >> display2mqtt.exe; fi
""")

    def tool(self, name, body):
        path = self.root / name
        path.write_text("#!/bin/sh\nset -e\n" + body)
        path.chmod(0o755)

    def package(self, **args):
        env = dict(USER="synthetic_builder", PATH=str(self.root) + os.pathsep + os.environ["PATH"])
        return subprocess.run(["./scripts/package-first-run.sh"], cwd=self.root,
                              env={**env, **args}, capture_output=True, text=True)

    def test_dirty(self):
        result = self.package(DIRTY="?? unknown")
        self.assertIn("dirty", result.stderr)
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse((self.root / "called").exists())

    def test_extra_file(self):
        (self.root / "dist/private").touch()
        self.assertNotEqual(self.package().returncode, 0)
        self.assertFalse((self.root / "called").exists())

    def test_bad_checksum(self):
        self.assertNotEqual(self.package(BAD="1").returncode, 0)

    def test_bad_launcher(self):
        self.assertNotEqual(self.package(BAD_LAUNCHER="1").returncode, 0)

    def old_kit(self):
        result = self.package(IMAGE="old")
        self.assertEqual(result.returncode, 0, result.stderr)

    def assert_retired(self):
        self.assertFalse((self.root / "dist").exists())
        old = list(self.root.glob("target/first-run.*/obsolete/display2mqtt.exe"))
        self.assertEqual([p.read_bytes() for p in old], [b"old"])

    def test_build_failure_retires_old_kit(self):
        self.old_kit()
        self.assertEqual(self.package(FAIL_BUILD="yes").returncode, 101)
        self.assert_retired()

    def test_private_path_never_published(self):
        self.old_kit()
        result = self.package(IMAGE="/Users/synthetic/project")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("possible local path", result.stderr)
        self.assertNotIn("/Users/synthetic/project", result.stderr)
        self.assert_retired()

    def test_dirty_retires_old_kit(self):
        self.old_kit()
        self.assertNotEqual(self.package(DIRTY=" M file").returncode, 0)
        self.assert_retired()

    def test_ordinary_build_records_are_retired(self):
        for name in ('display2mqtt', 'display2mqtt-launcher'):
            (self.root / 'dist' / (name + '.exe.build')).write_text('old')
        self.test_kit()
        self.assertFalse(list(self.root.glob('target/first-run.*/obsolete/*.build')))

    def test_kit(self):
        result = self.package(IMAGE="binary")
        self.assertEqual(result.returncode, 0, result.stderr)
        dist = self.root / "dist"
        self.assertEqual({p.name for p in dist.iterdir()},
                         {"display2mqtt.exe", "display2mqtt.exe.sha256", "first-run.txt",
                          "display2mqtt-launcher.exe", "display2mqtt-launcher.exe.sha256",
                          "example.toml", "build.txt", "hardware-validation.txt", "startup-test.txt"})
        self.assertEqual((dist / "build.txt").read_text(), "display2mqtt 1.2.3\nCommit abc123\n")
        self.assertEqual((dist / "startup-test.txt").read_text(), "Sign in")
        self.assertEqual((dist / "first-run.txt").read_text(), "Guide")
        self.assertEqual((dist / "hardware-validation.txt").read_text(), "Results")
        self.assertEqual((dist / "example.toml").read_text(), "example")


if __name__ == "__main__":
    unittest.main()
