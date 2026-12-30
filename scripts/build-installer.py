"""Compile the trusted ZIP produced by package-release.py on a Windows builder."""
import argparse
import hashlib
import io
from pathlib import Path
import re
import subprocess
import tempfile
import zipfile

from local_data import check_local_data

SCRIPT = Path(__file__).resolve().parents[1] / "packaging/display2mqtt.iss"
FILES = {"display2mqtt.exe", "display2mqtt-launcher.exe", "display2mqtt-ui.exe",
         "LICENSE", "example.toml", "THIRD-PARTY-NOTICES.txt", "MICROSOFT-TERMS.txt"}


def checksum(name, data):
    return f"{hashlib.sha256(data).hexdigest()}  {name}\n".encode("ascii")


def extract(archive, dest):
    match = re.fullmatch(r"Display2MQTT-([0-9]+\.[0-9]+\.[0-9]+)-windows-x86_64\.zip", archive.name)
    if not match:
        raise ValueError("expected a versioned portable release")
    version = match[1]
    # Check and unpack the same snapshot. The build job establishes provenance.
    data = archive.read_bytes()
    if (archive.parent / "SHA256SUMS").read_bytes() != checksum(archive.name, data):
        raise ValueError("portable archive checksum mismatch")
    with zipfile.ZipFile(io.BytesIO(data)) as z:
        if sorted(z.namelist()) != sorted(FILES | {"SHA256SUMS"}):
            raise ValueError("unexpected archive members")
        contents = {name: z.read(name) for name in z.namelist()}
    if contents["SHA256SUMS"] != b"".join(checksum(n, contents[n]) for n in sorted(FILES)):
        raise ValueError("portable payload checksum mismatch")
    dest.mkdir()
    # Verify the full portable release above. Only the programs and notices
    # are shared with Setup. Leave any user files with the ZIP-only names alone.
    for name in FILES - {"example.toml"}:
        (dest / name).write_bytes(contents[name])
    (dest / "Display2MQTT.version").write_bytes(version.encode("ascii"))
    return version


def compile_setup(archive, output, iscc, licence, *, test_older=False):
    if output.exists() or output.is_symlink():
        raise ValueError("choose a new installer output directory")
    with tempfile.TemporaryDirectory(dir=output.parent) as folder:
        work = Path(folder)
        version = extract(archive, work / "payload")
        if test_older:
            if version == "0.0.0":
                raise ValueError("no older version available")
            version = "0.0.0"
            (work / "payload/Display2MQTT.version").write_bytes(version.encode("ascii"))
        notice = licence.read_bytes()
        if not notice.strip():
            raise ValueError("missing Inno Setup licence")
        check_local_data("Inno-LICENSE.txt", notice)
        (work / "payload/Inno-LICENSE.txt").write_bytes(notice)
        script = work / SCRIPT.name
        script.write_bytes(f'#define ReleaseVersion "{version}"\n'.encode() + SCRIPT.read_bytes())
        subprocess.run([iscc.resolve(), script.resolve()], check=True)
        result = work / "output"
        name = f"Display2MQTT-{version}-windows-x86_64-setup.exe"
        binary = (result / name).read_bytes()
        if not binary.startswith(b"MZ"):
            raise ValueError("missing installer executable")
        if test_older:
            (result / name).rename(result / "test-only.exe")
        else:
            (result / "SHA256SUMS").write_bytes(checksum(name, binary))
        result.rename(output)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--iscc", type=Path, required=True)
    parser.add_argument("--licence", type=Path, required=True)
    parser.add_argument("--test-older", action="store_true", help="build a non-release upgrade fixture")
    args = parser.parse_args()
    compile_setup(args.archive, args.output, args.iscc, args.licence, test_older=args.test_older)
