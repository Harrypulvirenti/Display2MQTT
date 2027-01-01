"""Small release fixtures and one offline check against the actual Windows graph."""
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

SCRIPTS = Path(__file__).resolve().parent
sys.path.insert(0, str(SCRIPTS.parent / 'tests/tooling'))
from test_build_windows import image, stage_ui_image


class Notices(unittest.TestCase):
    def setUp(self):
        import notices
        self.n = notices
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.pkg = dict(name='sample', version='1.0.0', license='MIT',
                        manifest_path=str(self.root / 'Cargo.toml'))
        (self.root / 'LICENSE-MIT').write_text('Copyright Fixture\nComplete text')

    def test_native_toolchain_drift(self):
        header = self.root / "crtversion.h"
        header.write_text("".join(f"#define _VC_CRT_{key}_VERSION {value}\n" for key, value in
                                  zip(("MAJOR", "MINOR", "BUILD", "RBUILD"), (14, 44, 35220, 0))))
        self.n.check_native(header, "10.0.26100.0\\")
        with self.assertRaisesRegex(ValueError, r"14\.44\.35220\.0.*10\.0\.22000\.0.*10\.0\.26100\.0"):
            self.n.check_native(header, "10.0.22000.0")
        header.write_text(header.read_text().replace("35220", "99999"))
        with self.assertRaisesRegex(ValueError, r"14\.44\.99999\.0.*14\.44\.35220\.0"):
            self.n.check_native(header, "10.0.26100.0")

    def test_license_choices_and_version_scoped_exceptions(self):
        allow = self.n.policy(SCRIPTS.parent / 'deny.toml')
        self.assertEqual(self.n.choose('sample@1', 'Apache-2.0 WITH LLVM-exception', allow),
                         ['Apache-2.0 WITH LLVM-exception'])
        self.assertEqual(self.n.choose('sample@1', 'Unlicense OR MIT', allow), ['MIT'])
        self.assertEqual(self.n.choose('sample@1', 'Apache-2.0 AND MIT', allow), ['Apache-2.0', 'MIT'])
        self.assertEqual(self.n.choose('clipboard-win@5.5.0', 'BSL-1.0', allow), ['BSL-1.0'])
        for expr in (None, 'MIT AND Nope', 'BSL-1.0', 'MIT OR', '(MIT)', 'MIT WITH invented'):
            with self.assertRaisesRegex(ValueError, 'sample'):
                self.n.choose('sample@1', expr, allow)
        bad = self.root / 'deny.toml'
        bad.write_text('[licenses]\nallow = ["MIT"]\nexceptions = []\nextra = true\n')
        with self.assertRaises(ValueError):
            self.n.policy(bad)
        bad.write_text('[licenses]\nallow = ["MIT",]\nexceptions = [\n'
                       '    { crate = "sample@1", allow = ["One", "Two"] },\n]\n')
        self.assertEqual(self.n.policy(bad)['sample@1'], {'One', 'Two'})

    def test_missing_or_ambiguous_license_names_package(self):
        for other in (False, True):
            path = self.root / 'LICENSE-MIT'
            path.rename(self.root / 'other')
            if other:
                path.write_text('Copyright A')
                (self.root / 'LICENSE-MIT.md').write_text('Copyright B')
            with self.assertRaisesRegex(ValueError, 'sample'):
                self.n.entry(self.pkg, self.n.policy(SCRIPTS.parent / 'deny.toml'))
            if not other:
                (self.root / 'other').rename(path)

    def test_mismatched_generic_licence_is_refused(self):
        (self.root / 'LICENSE-MIT').rename(self.root / 'LICENSE')
        self.pkg['license'] = 'Apache-2.0'
        with self.assertRaisesRegex(ValueError, 'sample'):
            self.n.entry(self.pkg, self.n.policy(SCRIPTS.parent / 'deny.toml'))

    def test_preserves_copyright_license_and_notice_text(self):
        (self.root / 'NOTICE').write_text('Special terms')
        text = self.n.entry(self.pkg, self.n.policy(SCRIPTS.parent / 'deny.toml'))
        for value in ('sample', '1.0.0', 'MIT', 'Copyright Fixture\nComplete text', 'Special terms'):
            self.assertIn(value, text)
        self.assertNotIn(str(self.root), text)

    def test_generated_and_embedded_material_requires_evidence(self):
        self.pkg.update(name='i-slint-compiler')
        with self.assertRaisesRegex(ValueError, 'i-slint-compiler'):
            self.n.entry(self.pkg, self.n.policy(SCRIPTS.parent / 'deny.toml'))
        self.pkg['version'] = '1.19.1'
        files = self.root / 'LICENSES'
        files.mkdir()
        (self.root / 'LICENSE-MIT').rename(files / 'MIT.txt')
        for licence in self.n.ICONS.keys() - {'MIT'}:
            (files / (licence + '.txt')).write_text('Synthetic ' + licence)
        with self.assertRaisesRegex(ValueError, 'unapproved widget icons'):
            self.n.entry(self.pkg, {'*': {'MIT'}})
        text = self.n.entry(self.pkg, {'*': set(self.n.ICONS)})
        for credit in self.n.ICONS.values():
            self.assertIn(credit, text)

    def test_no_hidden_licence_settings(self):
        policy = self.root / 'deny.toml'
        for header in ('[[licenses.clarify]]', '[licenses.extra]', '[ licenses.unknown ]',
                       '  [[licenses.clarify]] # extra', 'licenses.other = true'):
            policy.write_text((SCRIPTS.parent / 'deny.toml').read_text() + '\n' + header + '\n')
            with self.assertRaises(ValueError):
                self.n.policy(policy)

    def test_cold_cache_advice(self):
        with patch('subprocess.check_output', side_effect=subprocess.CalledProcessError(1, 'cargo')):
            with self.assertRaisesRegex(ValueError, 'cargo fetch --locked'):
                list(self.n.packages())
        workflow = (SCRIPTS.parent / '.github/workflows/ci.yml').read_text()
        self.assertLess(workflow.index('cargo fetch --locked'), workflow.index('./scripts/check.sh'))

    def test_whole_source_comments(self):
        blocks = {'nested/a.rs': '//! start\n//! Copyright Owner\n//! end',
                  'nested/doc.rs': '/** Copyright 2025\n /* nested */\nAll rights reserved. */',
                  'b.h': '/* beginning\nPermission to copy\nend */',
                  'c.c': '// start\n// Redistribution and use\n// finish',
                  'table.txt': '# title\n# © Unicode\n# final',
                  'data.rs': '/// first\n/// must acknowledge the authors\n/// last'}
        (self.root / 'inline.h').write_text('int x; // Copyright Inline\n// more terms')
        for name, block in blocks.items():
            path = self.root / name
            path.parent.mkdir(exist_ok=True)
            path.write_text('code\n' * 400 + block + '\ncode\n' + block)
        text = self.n.entry(self.pkg, self.n.policy(SCRIPTS.parent / 'deny.toml'))
        self.assertIn('// Copyright Inline\n// more terms', text)
        for block in blocks.values():
            self.assertEqual(text.count(block), 1, block)

    def test_named_origins_and_excluded_directories(self):
        for name in ('examples', 'tests', 'benches', 'fuzz'):
            folder = self.root / 'src' / name
            folder.mkdir(parents=True)
            (folder / 'helper.rs').write_text('// Copyright Excluded ' + name)
        blocks = ['// Licence: ISC', '// MIT license', '/* Licensed under Simplified BSD */',
                  '// SPDX-License-Identifier: Apache-2.0', '//! Based on Example',
                  '/// Ported from https://example.org', '// Derived from Project',
                  '// Adapted from Another', '// Credit to Example', '// Credits to Others',
                  '// Adaptation of Example', '// Borrowed Example', '// Stolen from Example',
                  '// Thanks to Example', '// Ported to Example']
        (self.root / 'src/lib.rs').write_text('\nfn f() {}\n'.join(blocks))
        text = self.n.entry(self.pkg, self.n.policy(SCRIPTS.parent / 'deny.toml'))
        for block in blocks:
            with self.subTest(block=block):
                self.assertIn(block, text)
        self.assertNotIn('Copyright Excluded', text)

    def test_real_source_credits(self):
        expected = {
            'muda': ('port of combination of https://github.com/hrydgard/ppsspp',),
            'hashbrown': ('Extracted from the scopeguard crate',),
            'rowan': ('Vendored and stripped down version of triomphe',),
            'skrifa': ('Borrowed from Skia', 'Direct port of <https://gitlab.freedesktop.org/freetype/freetype',
                       'src/base/ftcalc.c#L800'),
            'kurbo': ('Rust port of cu2qu [calc_cubic_points]',),
            'getrandom': ('vendored from the wasi crate',),
            'icu_collections': ('direct algorithmic port of `umutablecptrie.cpp`',),
            'image-webp': ('direct translation of the encoder given in the vp8 specification',),
            'libm': ('Ported to Rust in 2025 by Trevor Gross', 'vendored directly from the `cfg-if` crate',
                     '/* origin: FreeBSD /usr/src/lib/msun/src/s_erf.c */',
                     '/* origin: FreeBSD /usr/src/lib/msun/src/e_powf.c */'),
            'lock_api': ('Copied and modified from serde',),
            'mio': ('Thanks to https://github.com/Kestrer',),
            'tiny-skia': ('Extracted from SkScan_Antihair.cpp',),
            'tracing-core': ('vendored version of spin 0.5.2',),
            'data-url': ('Copied from https://github.com/hyperium/mime',),
            'fixedbitset': ('Taken from https://github.com/bluss/odds',),
            'read-fonts': ('taken from ttf_parser', 'direct port of the decoding algorithm from:'),
            'zune-jpeg': ('translated from [here](https://newbedev.com/', 'Credits to Sean T. Barrett'),
            'roxmltree': ('ego-tree', 'License: ISC', 'June McEnroe', 'THE AUTHOR DISCLAIMS ALL WARRANTIES'),
            'resvg': ('getreuer.info/home/gaussianiir', 'Simplified BSD License', 'Pascal Getreuer', 'Redistribution and use'),
            'color_quant': ('The Piston Developers', 'Anthony Dekker', 'remain intact.'),
            'cursor-icon': ('BEGINNING OF W3C LICENSE', 'END OF W3C SHORT NOTICE'),
            'winit': ('BEGINNING OF W3C LICENSE', 'END OF W3C SHORT NOTICE',
                      'taken from the `druid` GUI library', 'inspired by the solution in https://github.com/ysc3839'),
            'image': ('Independent JPEG Group', 'assumed by the product vendor.'),
            'i-slint-core': ('Flutter Authors', 'Neither the name of Google Inc.', 'KDAB'),
            'chrono': ('John Nagle', 'forked from the [tz-rs'),
            'clap_builder': ('The Rust Project Developers', 'Fork of `textwrap` crate'),
            'harfrust': ('© 2025 Unicode', '© 2024 Unicode', 'Table data courtesy of Apple.'),
        }
        allow = self.n.policy(SCRIPTS.parent / 'deny.toml')
        for pkg in self.n.packages():
            name = pkg['name']
            if name in expected:
                markers = expected.pop(name)
                with self.subTest(name=name):
                    text = self.n.entry(pkg, allow)
                    for marker in markers:
                        self.assertTrue(marker in text, marker)
        self.assertFalse(expected)

    def test_real_windows_lock_offline(self):
        packages = list(self.n.packages())
        names = {p['name'] for p in packages}
        self.assertTrue({'rumqttc', 'slint', 'accesskit_windows'} <= names)
        self.assertFalse(names & {'syn', 'skia-safe', 'wgpu', 'tempfile', 'slint-macros'})
        self.assertNotIn('ctrlc', names)
        self.assertEqual(len(packages), 226)
        allow = self.n.policy(SCRIPTS.parent / 'deny.toml')
        rendered = self.n.render(packages).decode()
        for text in ('Anthony Dekker', 'BEGINNING OF W3C LICENSE', 'Independent JPEG Group',
                     'Sun Microsystems', 'MadeWithSlint logos', 'Cosmic Icons by System76'):
            self.assertIn(text, rendered)
        accepted = {'LicenseRef-NeuQuant', 'W3C-20150513', 'IJG', 'SunPro', 'CC-BY-ND-4.0', 'CC-BY-SA-4.0'}
        reduced = {key: value - accepted for key, value in allow.items()}
        with patch.object(self.n, 'policy', return_value=reduced), \
                self.assertRaises(ValueError) as refusal:
            self.n.render(packages)
        for key in ('color_quant@1.1.0', 'cursor-icon@1.2.0', 'winit@0.30.13', 'image@0.25.10',
                    'libm@0.2.16', 'LicenseRef-NeuQuant', 'W3C-20150513', 'IJG', 'SunPro',
                    'CC-BY-ND-4.0', 'CC-BY-SA-4.0'):
            self.assertIn(key, str(refusal.exception))
        for excluded in ('crossbeam-channel', 'utf_types', 'CC0-1.0', 'CC-BY-3.0'):
            self.assertNotIn(excluded, str(refusal.exception))
        for pkg in packages:
            if pkg['name'] != 'i-slint-compiler':
                text = self.n.entry(pkg, allow)
                if pkg['name'] == 'utf_types':
                    self.assertNotIn('publicdomain/zero', text)
                    self.assertIn('Mozilla Foundation', text)
                if pkg['name'] == 'crossbeam-channel':
                    self.assertNotIn('matching.go', text)
                if pkg['name'] == 'libm':
                    self.assertIn('Redistributions in binary form', text)
                if pkg['name'] == 'accesskit':
                    self.assertIn('LICENSE.chromium', text)

    def test_notices_are_reproducible_and_private(self):
        (self.root / 'lib.rs').write_text('// Copyright Synthetic Holder')
        packages = [self.pkg, dict(self.pkg, name='another')]
        data = self.n.render(packages)
        self.assertEqual(data, self.n.render(reversed(packages)))
        self.assertEqual(data.count(b'Copyright Synthetic Holder'), 1)
        for text in (b'Made with Slint', b'Rust Standard Library', b'Microsoft', b'14.44.35220.0', b'Copyright Fixture'):
            self.assertIn(text, data)


class Records(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = root = Path(tmp.name)
        shutil.copytree(SCRIPTS, root / 'scripts')
        self.release = root / 'target/x86_64-pc-windows-msvc/release'
        self.release.mkdir(parents=True)
        (root / 'dist').mkdir()
        (root / 'libstd-test.rlib').touch()
        self.tool('rustc', 'if [ "$1" = -V ]; then echo "rustc 1.100.1 (test)"; else echo .; fi')
        self.tool('cargo', """echo '{"packages":[{"name":"display2mqtt","version":"1.2.3"},{"name":"display2mqtt-ui","version":"2.3.4"}]}'""")
        self.tool('git', """
case "$1" in
status) echo "$DIRTY"; if [ -e built ]; then echo "$AFTER"; fi ;;
rev-parse) if [ "$2" = --show-toplevel ]; then echo "${TOP:-$PWD}"; exit; fi
if [ -e built ] && [ "$MOVE" ]; then echo bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb; else echo aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa; fi ;;
esac""")
        self.tool('.tools/bin/cargo-xwin', """
if [ "$1" = --version ]; then echo cargo-xwin 0.25.0; exit; fi
touch built
[ -z "$FAIL" ]""")
        (self.release / 'display2mqtt-ui.exe').write_bytes(stage_ui_image(root))
        for i, name in enumerate(('display2mqtt', 'display2mqtt-launcher')):
            (self.release / (name + '.exe')).write_bytes(image(subsystem=2 if i else 3) + bytes([i]))

    def tool(self, path, body):
        file = self.root / path
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_text('#!/bin/sh\n' + body + '\n')
        file.chmod(0o755)

    def build(self, ui=False, folder=None, **env):
        out = self.release if ui else self.root / (folder or 'dist')
        out.mkdir(exist_ok=True)
        names = ['display2mqtt-ui'] if ui else ['display2mqtt', 'display2mqtt-launcher']
        for name in names:
            (out / (name + '.exe.build')).write_text('obsolete')
        result = subprocess.run(['./scripts/build-windows.sh'] + (['--ui'] if ui else [folder] if folder else []),
                                cwd=self.root, capture_output=True, text=True,
                                env={'PATH': str(self.root) + os.pathsep + os.environ['PATH'],
                                     'DISPLAY2MQTT_ACCEPT_MS_LICENSE': '1', **env})
        return result, out, names

    def native(self, **overrides):
        self.tool('link.exe', 'exit 1')  # Git Bash first on PATH
        self.tool('cygpath', r"""
case "$1:$2" in
    -au:"$VCToolsInstallDir") printf '%s\n' "$PWD/Visual Studio" ;;
    -aw:"$PWD/Visual Studio/bin/Hostx64/x64/link.exe") printf '%s\n' 'C:\Visual Studio\bin\Hostx64\x64\link.exe' ;;
    -aw:"$PWD") printf '%s\n' 'D:\My Project' ;;
    *) exit 1 ;;
esac""")
        self.tool('cargo', """if [ "$1" = build ]; then
    echo "$@" > target/args
    printf '%s\\n' "$CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER" > target/linker
    printf '%s\\n' "$CARGO_ENCODED_RUSTFLAGS" > target/flags
    exit 0
fi
echo '{"packages":[{"name":"display2mqtt","version":"1.2.3"},{"name":"display2mqtt-ui","version":"2.3.4"}]}'""")
        env = dict(PATH=str(self.root) + os.pathsep + os.environ['PATH'],
                   USERPROFILE=r'C:\Users\Test User', GITHUB_SHA='a' * 40,
                   VCToolsInstallDir='C:\\Visual Studio\\',
                   CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER='link.exe',
                   CARGO_ENCODED_RUSTFLAGS='inherited')
        env.update(overrides)
        return subprocess.run(['./scripts/build-windows.sh', '--native'], cwd=self.root,
                              capture_output=True, text=True, env=env)

    def test_native_build_uses_each_package_version(self):
        self.tool('Visual Studio/bin/Hostx64/x64/link.exe', 'exit 0')
        result = self.native()
        self.assertEqual(result.returncode, 0, result.stderr)
        args = (self.root / 'target/args').read_text()
        self.assertIn('--target x86_64-pc-windows-msvc', args)
        self.assertEqual((self.root / 'target/linker').read_text().strip(),
                         r'C:\Visual Studio\bin\Hostx64\x64\link.exe')
        self.assertEqual((self.root / 'target/flags').read_text().strip().split('\x1f'),
                         ['-C', 'target-feature=+crt-static',
                          r'--remap-path-prefix=C:\Users\Test User=build',
                          r'--remap-path-prefix=D:\My Project=source'])
        for exe in self.release.glob('*.exe'):
            self.assertIn('--bin ' + exe.stem, args)
            record = (self.root / 'dist' / (exe.name + '.build')).read_text().split()
            self.assertEqual(record, [exe.name, '2.3.4' if exe.stem.endswith('-ui') else '1.2.3',
                                      'a' * 40, hashlib.sha256(exe.read_bytes()).hexdigest()])

    def test_native_preflight_retires_records_before_refusal(self):
        for env, reason in [({}, 'link.exe'), (dict(VCToolsInstallDir=''), 'VsDevCmd'),
                            (dict(GITHUB_SHA=''), 'GITHUB_SHA'), (dict(GITHUB_SHA='b' * 40), 'GITHUB_SHA'),
                            (dict(DIRTY=' M changed'), 'clean')]:
            with self.subTest(env=env):
                for exe in self.release.glob('*.exe'):
                    (self.root / 'dist' / (exe.name + '.build')).write_text('obsolete')
                result = self.native(**env)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(reason, result.stderr)
                self.assertFalse((self.root / 'target/args').exists())
                self.assertFalse(list((self.root / 'dist').glob('*.build')))

    def test_verified_build_writes_matching_records(self):
        for ui in (False, True):
            result, out, names = self.build(ui)
            self.assertEqual(result.returncode, 0, result.stderr)
            for name in names:
                digest = hashlib.sha256((out / (name + '.exe')).read_bytes()).hexdigest()
                version = '2.3.4' if ui else '1.2.3'
                self.assertEqual((out / (name + '.exe.build')).read_text(),
                                 f"{name}.exe {version} {'a'*40} {digest}\n")

    def test_dirty_or_changed_revision_cannot_issue_records(self):
        for env in [dict(DIRTY=' M file'), dict(DIRTY='M  file'), dict(DIRTY='?? file'),
                    dict(MOVE='1'), dict(AFTER=' M file')]:
            (self.root / 'built').unlink(missing_ok=True)
            result, out, _ = self.build(**env)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertFalse(list(out.glob('*.build')))
            self.assertIn('no build records', result.stderr.lower())

    def test_parent_repository_cannot_supply_commit(self):
        result, out, _ = self.build(TOP=str(self.root.parent))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertFalse(list(out.glob('*.build')))

    def test_dash_output(self):
        result, out, _ = self.build(folder='-stage')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(len(list(out.glob('*.build'))), 2)

    def test_interrupted_publication_cleans_pair(self):
        self.tool('python3', f"""
if [ "$1" = - ]; then
    echo partial > dist/display2mqtt.exe.build
    kill -"$SIGNAL" "$PPID"
    exit 1
fi
exec "{sys.executable}" "$@"
""")
        for signal in ('TERM', 'INT'):
            with self.subTest(signal=signal):
                result, out, _ = self.build(SIGNAL=signal)
                self.assertNotEqual(result.returncode, 0)
                self.assertFalse(list(out.glob('*.build')))

    def test_invalid_images_stay_out_of_dist(self):
        (self.release / 'display2mqtt-launcher.exe').write_bytes(b'bad')
        result, out, _ = self.build()
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(list(out.glob('*.exe')))

    def test_first_run_kit_keeps_existing_contents(self):
        result, out, _ = self.build(DISPLAY2MQTT_FIRST_RUN='1')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertFalse(list(out.glob('*.build')))

    def test_checksum_failure_invalidates_records(self):
        self.tool('shasum', 'exit 1')
        result, out, _ = self.build()
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(list(out.glob('*.build')))

    def test_failed_build_invalidates_old_records(self):
        for ui in (False, True):
            for env in [dict(DISPLAY2MQTT_ACCEPT_MS_LICENSE=''), dict(FAIL='1'), {}]:
                if not env:
                    (self.release / ('display2mqtt-ui.exe' if ui else 'display2mqtt-launcher.exe')).write_bytes(b'bad')
                result, out, _ = self.build(ui, **env)
                self.assertNotEqual(result.returncode, 0)
                self.assertFalse(list(out.glob('*.build')))


if __name__ == '__main__':
    unittest.main()
