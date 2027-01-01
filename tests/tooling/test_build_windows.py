import hashlib
from pathlib import Path
import re
import shutil
from struct import pack, pack_into, unpack_from
import subprocess
import sys
import tempfile
import unittest

SCRIPTS = Path(__file__).resolve().parents[2] / "scripts"


def expected_version():
    script = (SCRIPTS / "build-windows.sh").read_text()
    return re.search(r"^rust_version=([0-9]+[.][0-9]+[.][0-9]+)$", script, re.M)[1]


class BuildTests(unittest.TestCase):
    def test_refusals_before_download(self):
        for consent, message in [(None, "DISPLAY2MQTT_ACCEPT_MS_LICENSE"),
                                 ("yes", "DISPLAY2MQTT_ACCEPT_MS_LICENSE"),
                                 ("1", "x86_64-pc-windows-msvc")]:
            with self.subTest(consent=consent), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                script = root / "scripts/build-windows.sh"
                script.parent.mkdir()
                shutil.copy(SCRIPTS / script.name, script)
                # Isolate PATH. Even a failed attempt to start a downloader leaves a trace.
                (root / "dirname").symlink_to(shutil.which("dirname"))
                for name in ("cargo", "cargo-xwin", "curl", "wget", "rustup", "rustc"):
                    tool = root / name
                    # rustc can print a path successfully for an uninstalled target.
                    response = "echo missing-libdir" if name == "rustc" else "exit 1"
                    tool.write_text('#!/bin/sh\necho "$0 $*" >> calls\n' + response + '\n')
                    tool.chmod(0o755)
                env = {"PATH": tmp, "DISPLAY2MQTT_TOOLS_DIR": str(root / "shared")}
                if consent:
                    env["DISPLAY2MQTT_ACCEPT_MS_LICENSE"] = consent
                before = set(root.iterdir())
                result = subprocess.run(["/bin/sh", str(script)], env=env, cwd=root,
                                        capture_output=True, text=True)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(message, result.stderr)
                calls = root / "calls"
                actual = calls.read_text().splitlines() if calls.exists() else []
                self.assertEqual(actual, [f"{root}/rustc --print target-libdir --target "
                                          "x86_64-pc-windows-msvc"] if consent == "1" else [])
                self.assertEqual(set(root.iterdir()) - {calls}, before)

    def run_build(self, root, *, installed, version=None, ui=False):
        for name in ("dirname", "mkdir", "cp", "cat", "shasum"):
            (root / name).symlink_to(shutil.which(name))
        (root / "python3").symlink_to(sys.executable)
        shutil.copytree(SCRIPTS, root / "scripts")
        version = version or expected_version()
        rustc = f'if [ "$1" = "-V" ]; then echo "rustc {version} (test)"; else echo lib; fi'
        for name, body in [("rustc", rustc),
                           ("cargo", "echo invoked > cargo-called; exit 1"),
                           (".tools/bin/cargo-xwin", "echo cargo-xwin 0.25.0")]:
            if name.startswith(".tools") and not installed:
                continue
            tool = root / name
            tool.parent.mkdir(parents=True, exist_ok=True)
            tool.write_text("#!/bin/sh\n" + body + "\n")
            tool.chmod(0o755)
        env = {"PATH": str(root), "DISPLAY2MQTT_ACCEPT_MS_LICENSE": "1",
               "CDPATH": str(root / "other")}
        return subprocess.run(["/bin/sh", "./scripts/build-windows.sh"] + (["--ui"] if ui else []), cwd=root,
                              env=env, capture_output=True, text=True)

    def test_wrong_compiler_before_install(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "lib").mkdir()
            (root / "lib/libstd-test.rlib").touch()
            result = self.run_build(root, installed=False, version="0.0.0")
            self.assertNotEqual(result.returncode, 0)
            self.assertFalse((root / "cargo-called").exists())
            self.assertIn(expected_version(), result.stderr)
            self.assertIn("0.0.0", result.stderr)

    def test_empty_target_libdir(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "lib").mkdir()
            result = self.run_build(root, installed=False)
            self.assertNotEqual(result.returncode, 0)
            self.assertFalse((root / "cargo-called").exists())
            self.assertIn("Missing Rust target", result.stderr)

    def test_cdpath_cannot_redirect_checksum(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "lib").mkdir()
            (root / "lib/libstd-test.rlib").touch()
            other = root / "other/dist"
            other.mkdir(parents=True)
            (other / "display2mqtt.exe").write_bytes(b"unrelated")
            release = root / "target/x86_64-pc-windows-msvc/release"
            release.mkdir(parents=True)
            (release / "display2mqtt.exe").write_bytes(image())
            (release / "display2mqtt-launcher.exe").write_bytes(image(subsystem=2))
            result = self.run_build(root, installed=True)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertFalse((other / "display2mqtt.exe.sha256").exists())
            checksum = (root / "dist/display2mqtt.exe.sha256").read_text()
            self.assertEqual(checksum.split()[0], hashlib.sha256(image()).hexdigest())
            launcher = (root / "dist/display2mqtt-launcher.exe.sha256").read_text()
            self.assertEqual(launcher.split()[0], hashlib.sha256(image(subsystem=2)).hexdigest())

    def test_ui_build_stays_out_of_kit(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "lib").mkdir()
            (root / "lib/libstd-test.rlib").touch()
            release = root / "target/x86_64-pc-windows-msvc/release"
            release.mkdir(parents=True)
            data = stage_ui_image(root)
            (release / "display2mqtt-ui.exe").write_bytes(data)
            result = self.run_build(root, installed=True, ui=True)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertFalse((root / "dist").exists())
            checksum = (release / "display2mqtt-ui.exe.sha256").read_text()
            self.assertEqual(checksum.split()[0], hashlib.sha256(data).hexdigest())


def image(name=b"KERNEL32.dll", subsystem=3):
    data = bytearray(1024)
    data[:2] = b"MZ"
    pack_into("<I", data, 60, 128)
    pack_into("<4sHH12xHH", data, 128, b"PE\0\0", 0x8664, 1, 240, 2)
    optional = 152
    pack_into("<H", data, optional, 0x20B)
    pack_into("<H", data, optional + 68, subsystem)
    pack_into("<I", data, optional + 108, 16)
    pack_into("<II", data, optional + 120, 4096, 40)
    pack_into("<IIII", data, optional + 240 + 8, 512, 4096, 512, 512)
    pack_into("<I", data, 512 + 12, 4096 + 64)
    data[576:576 + len(name)] = name
    pack_into("<II", data, optional + 112 + 10 * 8, 4096 + 128, 320)
    pack_into("<I", data, 640, 320)
    pack_into("<H", data, 640 + 78, 0x800)
    return data


def stage_ui_image(root):
    icon = root / "crates/ui/src/icon.ico"
    icon.parent.mkdir(parents=True)
    shutil.copy(SCRIPTS.parent / "crates/ui/src/icon.ico", icon)
    return ui_image(icon.read_bytes())


def ui_image(ico, group_id=1, name=b"KERNEL32.dll"):
    # Synthetic PE with the group and images in a second section.
    resources = bytearray()
    base = 8192
    group = bytearray(ico[:6])
    images = {}
    for i in range(8):
        entry, offset = unpack_from("<12sI", ico, 6 + 16 * i)
        length, = unpack_from("<I", entry, 8)
        group.extend(entry + pack("<H", i + 1))
        images[i + 1] = {0: ico[offset:offset + length]}

    def append(node):
        start = len(resources)
        if isinstance(node, dict):
            resources.extend(pack("<14xH", len(node)) + bytes(8 * len(node)))
            for i, (key, child) in enumerate(node.items()):
                ptr = append(child)
                pack_into("<II", resources, start + 16 + 8 * i, key, ptr)
            return start | 0x80000000
        resources.extend(pack("<II8x", base + start + 16, len(node)) + node)
        return start

    append({3: images, 14: {group_id: {0: group}}})
    data = image(name, subsystem=2)
    pack_into("<H", data, 128 + 6, 2)
    pack_into("<II", data, 152 + 128, base, len(resources))
    pack_into("<IIII", data, 152 + 240 + 40 + 8, len(resources), base, len(resources), len(data))
    return data + resources


class VerifyTests(unittest.TestCase):
    def test_ui_requires_reference_icon(self):
        with tempfile.TemporaryDirectory() as tmp:
            exe = Path(tmp) / "display2mqtt-ui.exe"
            exe.write_bytes(stage_ui_image(Path(tmp)))
            result = subprocess.run([sys.executable, SCRIPTS / "verify-windows.py", exe],
                                    capture_output=True, text=True)
            self.assertEqual(result.returncode, 1)
            self.assertIn("icon", result.stderr)

    def test_ui_icon_resources(self):
        icon = SCRIPTS.parent / "crates/ui/src/icon.ico"
        ico = icon.read_bytes()
        valid = ui_image(ico)
        with tempfile.TemporaryDirectory() as tmp:
            exe = Path(tmp) / "display2mqtt-ui.exe"
            # Missing directory, wrong group ordinal, changed PNG and dangling image id.
            corrupt = valid.copy()
            corrupt[valid.index(b"IDAT") + 4] ^= 1
            dangling = valid.copy()
            dangling[-2] = 99
            for data in (image(subsystem=2), ui_image(ico, group_id=2), corrupt, dangling):
                exe.write_bytes(data)
                result = subprocess.run([sys.executable, SCRIPTS / "verify-windows.py", exe, icon],
                                        capture_output=True, text=True)
                self.assertEqual(result.returncode, 1)
                self.assertIn("icon", result.stderr)

    def verify(self, data, expected):
        with tempfile.NamedTemporaryFile() as exe:
            exe.write(data)
            exe.flush()
            result = subprocess.run([sys.executable, SCRIPTS / "verify-windows.py", exe.name],
                                    capture_output=True, text=True)
            self.assertEqual(result.returncode, expected, result.stderr)
            return result.stdout + result.stderr

    def test_system32_only(self):
        for offset, fmt, value in [(344, "I", 0), (348, "I", 79), (348, "I", 385),
                                   (640, "I", 79), (640, "I", 321),
                                   (718, "H", 0), (718, "H", 0xA00)]:
            with self.subTest(offset=offset, value=value):
                data = image()
                pack_into("<" + fmt, data, offset, value)
                self.verify(data, 1)

    def test_wrong_subsystems(self):
        with tempfile.TemporaryDirectory() as tmp:
            for name, wrong in [("display2mqtt.exe", 2), ("display2mqtt-launcher.exe", 3),
                                ("display2mqtt-ui.exe", 3)]:
                exe = Path(tmp) / name
                for subsystem in (wrong, 0):
                    with self.subTest(name=name, subsystem=subsystem):
                        exe.write_bytes(image(subsystem=subsystem))
                        icon = [SCRIPTS.parent / "crates/ui/src/icon.ico"] if name == "display2mqtt-ui.exe" else []
                        result = subprocess.run([sys.executable, SCRIPTS / "verify-windows.py", exe, *icon],
                                                capture_output=True, text=True)
                        self.assertEqual(result.returncode, 1)
                        self.assertIn("subsystem", result.stderr)

    def test_ui_imports_are_scoped_and_size_is_bounded(self):
        with tempfile.TemporaryDirectory() as tmp:
            ui = Path(tmp) / "display2mqtt-ui.exe"
            icon = SCRIPTS.parent / "crates/ui/src/icon.ico"
            for name, size, expected in [(b"dwrite.dll", 20000000, 0),
                                         (b"dwrite.dll", 20000001, 1),
                                         (b"other.dll", None, 1),
                                         (b"ucrtbase.dll", None, 1)]:
                with self.subTest(name=name, size=size):
                    with ui.open("wb") as file:
                        file.write(ui_image(icon.read_bytes(), name=name))
                        if size:
                            file.truncate(size)
                    result = subprocess.run([sys.executable, SCRIPTS / "verify-windows.py", ui, icon],
                                            capture_output=True, text=True)
                    self.assertEqual(result.returncode, expected, result.stderr)
            self.verify(image(b"dwrite.dll"), 1)

    def test_allowed_imports(self):
        for name in (b"KERNEL32.dll", b"api-ms-win-core-synch-l1-2-0.dll",
                     b"advapi32.dll", b"crypt32.dll", b"ncrypt.dll",
                     b"secur32.dll", b"ws2_32.dll"):
            self.assertIn(name.decode().lower(), self.verify(image(name), 0).lower())

    def test_reject_invented_api_set(self):
        name = b"api-ms-win-core-xxxxx-l1-2-0.dll"
        self.assertIn(name.decode(), self.verify(image(name), 1))

    def test_reject_runtime_and_unknown(self):
        for name in (b"VCRUNTIME140.dll", b"msvcp140.dll", b"ucrtbase.dll",
                     b"api-ms-win-crt-stdio-l1-1-0.dll", b"unknown.dll"):
            with self.subTest(name=name):
                self.assertIn(name.decode().lower(), self.verify(image(name), 1).lower())

    def test_reject_invalid_images(self):
        for offset in (0, 128, 132, 152, 272, 524, 544):
            with self.subTest(offset=offset):
                data = image()
                data[offset] ^= 0x80
                self.assertIn("invalid", self.verify(data, 1))
        self.assertIn("invalid", self.verify(image()[:580], 1))
