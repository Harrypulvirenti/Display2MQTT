from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock, patch

from scripts.test_installer_windows import tray_generation


class InstallerTray(unittest.TestCase):
    def test_wait_requires_a_new_locked_tray(self):
        crt = Mock()
        with tempfile.TemporaryDirectory() as folder, patch.dict("sys.modules", msvcrt=crt):
            state = Path(folder)
            (state / "ui.lock").touch()
            marker = state / "ui.pid"
            marker.write_bytes(b"42 100\n")
            self.assertFalse(tray_generation(state, pid=42))  # Left over after exit.

            crt.locking.side_effect = PermissionError  # Both exclusive probes conflict.
            crt.locking.reset_mock()
            stale = marker.stat()
            self.assertFalse(tray_generation(state, stale=stale))
            crt.locking.assert_not_called()
            self.assertFalse(tray_generation(state, pid=43))
            self.assertFalse(tray_generation(state, previous=100))
            fresh = state / "ui-101.pid"
            fresh.write_bytes(b"42 101\n")  # PID reuse with a new generation.
            fresh.replace(marker)
            self.assertEqual(tray_generation(state, previous=100, stale=stale), 101)

            crt.locking.side_effect = [PermissionError, None, None]
            self.assertFalse(tray_generation(state, pid=42))
