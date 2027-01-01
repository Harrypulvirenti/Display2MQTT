"""Pack a trusted release build offline. See docs/adr/0008-installer.md for inputs."""
import argparse
import hashlib
from pathlib import Path
import re
import stat
import subprocess
import sys
import tempfile
import zipfile

from local_data import check_local_data

ROOT = Path(__file__).resolve().parents[1]
PROGRAMS = ("display2mqtt.exe", "display2mqtt-launcher.exe", "display2mqtt-ui.exe")
NOTICES = "THIRD-PARTY-NOTICES.txt"
TERMS = "MICROSOFT-TERMS.txt"
NUMBER = rb"(?:0|[1-9][0-9]{0,19})"
RECORD = re.compile(rb"([a-z0-9.-]+) (" + rb"\.".join([NUMBER] * 3)
                    + rb") ([0-9a-f]{40}) ([0-9a-f]{64})\r?\n")


def check_path(path, directory=False):
    info = path.lstat()
    regular = stat.S_ISDIR(info.st_mode) if directory else (
        stat.S_ISREG(info.st_mode) and info.st_nlink == 1)
    if not regular or getattr(info, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT:
        raise ValueError("linked or unexpected file type")


def build(stage):
    check_path(stage, directory=True)
    expected = {*PROGRAMS, NOTICES} | {name + ".build" for name in PROGRAMS}
    if {p.name for p in stage.iterdir()} != expected:
        raise ValueError("unexpected or missing staging files")
    for name in expected:
        check_path(stage / name)

    builds = set()
    digests = set()
    files = {NOTICES: (stage / NOTICES).read_bytes()}
    if not files[NOTICES].strip():
        raise ValueError(f"empty {NOTICES}")
    for name in PROGRAMS:
        with (stage / (name + ".build")).open("rb") as record:
            match = RECORD.fullmatch(record.read(256))
        if not match:
            raise ValueError(f"{name}: invalid build record")
        program, version, commit, digest = match.groups()
        if program != name.encode("ascii"):
            raise ValueError(f"{name}: wrong program in build record")
        builds.add((version, commit))
        data = (stage / name).read_bytes()
        if hashlib.sha256(data).hexdigest().encode() != digest:
            raise ValueError(f"{name}: checksum mismatch")
        if digest in digests:
            raise ValueError(f"{name}: duplicate program")
        digests.add(digest)
        files[name] = data
    if len(builds) != 1:
        raise ValueError("programs come from different builds")
    for name, path in [("LICENSE", ROOT / "LICENSE"), ("example.toml", ROOT / "config/example.toml"),
                       (TERMS, ROOT / "packaging" / TERMS)]:
        check_path(path)
        files[name] = path.read_bytes()
    if not files[TERMS].strip():
        raise ValueError(f"empty {TERMS}")
    return version.decode("ascii"), files


def sums(files):
    return "".join(f"{hashlib.sha256(files[name]).hexdigest()}  {name}\n"
                   for name in sorted(files)).encode("ascii")


def package(stage, output):
    if output.exists() or output.is_symlink():
        raise ValueError("output already exists, choose a new directory")
    if output.parent.samefile(stage):
        raise ValueError("choose an output directory outside staging")
    version, files = build(stage)
    files["SHA256SUMS"] = sums(files)
    for name, data in files.items():
        check_local_data(name, data)
    with tempfile.TemporaryDirectory(dir=output.parent) as tmp:
        work = Path(tmp)
        # Verify the same bytes we will archive, even if staging changes later.
        for name in PROGRAMS:
            exe = work / name
            exe.write_bytes(files[name])
            command = [sys.executable, ROOT / "scripts/verify-windows.py", exe]
            if name == "display2mqtt-ui.exe":
                command.append(ROOT / "crates/ui/src/icon.ico")
            subprocess.run(command, check=True)

        release = work / "release"
        release.mkdir()
        archive = release / f"Display2MQTT-{version}-windows-x86_64.zip"
        with zipfile.ZipFile(archive, "x") as z:
            for name in sorted(files):
                # Fixed timestamp, host and permissions. Stored bytes avoid zlib version drift.
                entry = zipfile.ZipInfo(name, (1980, 1, 1, 0, 0, 0))
                entry.create_system = 3
                entry.external_attr = 0o100644 << 16
                z.writestr(entry, files[name], compress_type=zipfile.ZIP_STORED)
        (release / "SHA256SUMS").write_bytes(sums({archive.name: archive.read_bytes()}))
        release.rename(output)
    print(output / archive.name)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("stage", type=Path, help="three programs and their .build records")
    parser.add_argument("output", type=Path, help="new directory for the ZIP and SHA256SUMS")
    args = parser.parse_args()
    try:
        package(args.stage, args.output)
    except subprocess.CalledProcessError:
        sys.exit("Windows image verification failed")
    except (OSError, ValueError, zipfile.LargeZipFile) as error:
        sys.exit(f"Cannot package release: {error}")
