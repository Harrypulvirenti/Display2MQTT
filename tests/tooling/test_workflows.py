"""Parse the actual workflows with Ruby's standard YAML library on macOS and Linux."""
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]


def workflow(name):
    path = ROOT / ".github/workflows" / (name + ".yml")
    return json.loads(subprocess.check_output(
        ["ruby", "-ryaml", "-rjson", "-e", "puts JSON.generate(YAML.safe_load(File.read(ARGV[0])))", path]))


class Workflows(unittest.TestCase):
    def test_window_uses_release_in_disposable_job(self):
        jobs = workflow("ci")["jobs"]
        job = jobs["window"]
        self.assertEqual(job["needs"], "windows")
        self.assertIs(job["strategy"]["fail-fast"], False)
        self.assertCountEqual(job["strategy"]["matrix"]["scenario"], ["B", "C", "D", "E", "F", "G"])
        self.assertIn("${{ needs.windows.outputs.portable }}", str(job))
        self.assertIn("test_ui_windows.py", str(job))
        self.assertNotIn("upload-artifact", str(job))
        for producer in ("windows", "installer"):
            self.assertNotIn("test_ui_windows", str(jobs[producer]))
            self.assertNotIn("ui_sibling", str(jobs[producer]))

    def test_change_checks(self):
        ci = workflow("ci")
        self.assertEqual(set(ci["on"]), {"push", "pull_request", "workflow_call"})
        jobs = ci["jobs"]
        self.assertEqual(jobs["windows"]["runs-on"], "windows-2022")
        self.assertEqual(jobs["installer"]["runs-on"], "windows-2025")
        strategy = jobs["checks"]["strategy"]
        self.assertIs(strategy.get("fail-fast"), False)
        self.assertCountEqual(strategy["matrix"]["os"], ["ubuntu-latest", "macos-latest"])
        commands = [s.get("run") for s in jobs["checks"]["steps"]]
        for cmd in ("./scripts/check.sh", "./scripts/check.sh --ui"):
            self.assertIn(cmd, commands)
        self.assertIn("cargo-deny-action@", str(jobs["dependencies"]))
        self.assertIn("build-windows.sh --native", str(jobs["windows"]))
        self.assertEqual(jobs["installer"]["needs"], "windows")
        for job in ("windows", "installer"):
            self.assertEqual(jobs[job]["env"]["PYTHONUTF8"], "1")
        self.assertIn("--hosted", str(jobs["installer"]))
        self.assertNotIn("--desktop", str(jobs["installer"]))

    def test_linux_fontconfig_before_checks(self):
        steps = workflow("ci")["jobs"]["checks"]["steps"]
        commands = [s.get("run") for s in steps]
        install = "sudo apt-get install -y --no-install-recommends libfontconfig1-dev"
        matches = [s for s in steps if install in s.get("run", "")]
        self.assertEqual(len(matches), 1)
        setup = matches[0]
        self.assertEqual(setup["if"], "runner.os == 'Linux'")
        self.assertEqual(setup["run"].splitlines(), ["sudo apt-get update", install])
        for check in ("./scripts/check.sh", "./scripts/check.sh --ui"):
            self.assertLess(steps.index(setup), commands.index(check))

    def test_windows_checks_report_independently_before_build(self):
        jobs = workflow("ci")["jobs"]
        build = jobs["windows"]
        self.assertEqual(build.get("needs"), "windows-checks")
        self.assertEqual(jobs["installer"]["needs"], "windows")
        checks = jobs["windows-checks"]
        for job in (checks, build, jobs["installer"]):
            self.assertNotIn("if", job)
            self.assertNotIn("continue-on-error", job)
        self.assertEqual(checks["runs-on"], "windows-2022")
        self.assertIs(checks["strategy"]["fail-fast"], False)
        self.assertCountEqual(checks["strategy"]["matrix"]["command"], [
            "cargo clippy --workspace --all-targets --all-features --locked -- -D warnings",
            "cargo test --workspace --all-features --locked --no-fail-fast",
        ])
        self.assertIn({"run": "${{ matrix.command }}"}, checks["steps"])

    def test_verified_compiler_before_install(self):
        steps = workflow("ci")["jobs"]["installer"]["steps"]
        command, = [s["run"] for s in steps if "Start-Process" in s.get("run", "")]
        self.assertIn("is-7_1_1/innosetup-7.1.1-x64.exe", command)
        before, _ = command.split("Start-Process")
        self.assertRegex(before, r"Get-FileHash compiler.exe -Algorithm SHA256.*-ne '[a-f0-9]{64}'.*throw")

    def test_permissions_and_pins(self):
        for name in ("ci", "release"):
            doc = workflow(name)
            self.assertEqual(doc["permissions"], {"contents": "read"})
            for key, job in doc["jobs"].items():
                expected = {"contents": "read"}
                if name == "release" and key == "attest":
                    expected = {"id-token": "write", "attestations": "write", "contents": "read"}
                if name == "release" and key == "draft":
                    expected = {"contents": "write"}
                self.assertEqual(job.get("permissions", doc["permissions"]), expected)
                self.assertNotIn("self-hosted", str(job))
                if "uses" in job:
                    self.assertEqual(job["uses"], "./.github/workflows/ci.yml")
                for step in job.get("steps", []):
                    if "uses" in step:
                        allowed = {"actions/checkout", "actions/download-artifact"}
                        if name == "ci":
                            allowed.update({"actions/upload-artifact", "EmbarkStudios/cargo-deny-action"})
                        elif key == "attest":
                            allowed.add("actions/attest")
                        self.assertIn(step["uses"].split("@")[0], allowed)
                        self.assertRegex(step["uses"], r"^[\w-]+/[\w-]+@[0-9a-f]{40}$")

    def test_manual_draft_only(self):
        doc = workflow("release")
        self.assertEqual(set(doc["on"]), {"workflow_dispatch"})
        jobs = doc["jobs"]
        self.assertEqual(set(jobs), {"ci", "attest", "draft"})
        self.assertEqual(jobs["attest"]["needs"], "ci")
        self.assertIn("attest", jobs["draft"]["needs"])
        self.assertIn("actions/attest@", str(jobs["attest"]))
        commands = [s["run"] for job in jobs.values() for s in job.get("steps", []) if "run" in s]
        releases = [line.strip() for cmd in commands for line in cmd.splitlines()
                    if re.search(r"gh\s+release|gh\s+api(?! --method GET )|/releases", line)]
        self.assertEqual(len(releases), 1)
        self.assertTrue(releases[0].startswith("gh release create --draft --target "))
        self.assertNotIn("--draft=false", str(doc))

    def test_draft_rejects_bad_transfers_and_existing_tags(self):
        cmd = workflow("release")["jobs"]["draft"]["steps"][-1]["run"]
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            gh = root / "gh"
            gh.write_text("""#!/bin/sh
if [ "$1" = api ]; then echo "$TAGS"; exit "$API_STATUS"; fi
printf '%s\\n' "$@" > attached
""")
            gh.chmod(0o755)
            grep = root / "grep"
            grep.write_text('#!/bin/sh\nif [ "$FAULT" = grep ]; then exit 2; fi\nexec /usr/bin/grep "$@"\n')
            grep.chmod(0o755)
            archive = "Display2MQTT-1.2.3-windows-x86_64.zip"
            exe = archive[:-4] + "-setup.exe"
            names = [archive, exe]
            for name in names + ["test-only.exe"]:
                (root / name).write_bytes(name.encode())
            sums = "".join(hashlib.sha256(n.encode()).hexdigest() + "  " + n + "\n" for n in names)
            for tags, status, fault in [("refs/tags/v1.2.3", "0", ""), ("", "1", ""),
                                        ("", "0", "grep"), ("", "0", "corrupt"), ("", "0", "missing"), ("", "0", "")]:
                (root / exe).write_bytes(b"corrupt" if fault == "corrupt" else exe.encode())
                (root / "SHA256SUMS").write_text(sums.splitlines(True)[0] if fault == "missing" else sums)
                result = subprocess.run(["bash", "-eo", "pipefail", "-c", cmd], cwd=root,
                                        capture_output=True, text=True,
                                        env=dict(PATH=tmp + os.pathsep + os.environ["PATH"],
                                                 TAGS=tags, API_STATUS=status, FAULT=fault, GITHUB_SHA="a" * 40,
                                                 GITHUB_REPOSITORY="fixture/example"))
                if tags or status == "1" or fault:
                    self.assertNotEqual(result.returncode, 0)
                    self.assertFalse((root / "attached").exists())
                else:
                    self.assertEqual(result.returncode, 0, result.stderr)
                    self.assertEqual((root / "attached").read_text().splitlines(),
                                     ["release", "create", "--draft", "--target", "a" * 40, "v1.2.3",
                                      archive, exe, "SHA256SUMS", "--notes-file", "../.github/release-notes.md"])

    def test_portable_retention(self):
        steps = workflow("ci")["jobs"]["windows"]["steps"]
        upload, = [s["with"] for s in steps if "upload-artifact@" in s.get("uses", "")]
        self.assertEqual(upload["path"], "portable")
        self.assertEqual(upload.get("retention-days"), 3)

    def test_candidate_upload_for_manual_release_or_develop_push(self):
        ci = workflow("ci")
        installer = ci["jobs"]["installer"]
        upload, = [s for s in installer["steps"] if "upload-artifact@" in s.get("uses", "")]
        self.assertEqual(upload["if"], "github.event_name == 'workflow_dispatch' || "
                         "(github.event_name == 'push' && steps.test.outputs.develop == 'true')")
        build, = [s for s in installer["steps"] if s.get("id") == "test"]
        _, check, gate = build["run"].partition("(cd candidate && sha256sum -c SHA256SUMS)")
        self.assertTrue(check)
        with tempfile.TemporaryDirectory() as tmp:
            output = Path(tmp) / "output"
            for ref in ("refs/heads/develop", "refs/heads/Develop", "refs/heads/topic",
                        "refs/tags/develop", "refs/pull/42/merge"):
                output.write_text("")
                subprocess.run(["bash", "-ec", gate], check=True,
                               env={"GITHUB_REF": ref, "GITHUB_OUTPUT": str(output)})
                self.assertEqual(output.read_text(), "develop=true\n" if ref == "refs/heads/develop" else "")
        self.assertEqual(upload["with"]["retention-days"], 14)
        self.assertEqual(upload["with"]["name"], "candidate-${{ github.run_attempt }}")
        self.assertEqual(installer["outputs"]["candidate"], "${{ steps.upload.outputs.artifact-id }}")
        self.assertEqual(ci["on"]["workflow_call"]["outputs"]["candidate"]["value"],
                         "${{ jobs.installer.outputs.candidate }}")

    def test_only_candidates_cross_release_boundary(self):
        ci = workflow("ci")
        installer = ci["jobs"]["installer"]
        uploads = [s["with"]["path"] for s in installer["steps"] if "upload-artifact@" in s.get("uses", "")]
        self.assertEqual(uploads, ["candidate"])
        self.assertIn("--test-older", str(installer))
        for job in ("draft", "attest"):
            steps = workflow("release")["jobs"][job]["steps"]
            downloads = [s["with"]["artifact-ids"] for s in steps if "download-artifact@" in s.get("uses", "")]
            self.assertEqual(downloads, ["${{ needs.ci.outputs.candidate }}"])
            self.assertNotIn("test-only", str(steps))
            self.assertIn("sha256sum", str(steps))


if __name__ == "__main__":
    unittest.main()
