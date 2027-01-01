"""Screen the working tree or a source export. Never echo a suspect name or value."""
import hashlib
import os
from pathlib import Path
import re
import subprocess
import sys
import unicodedata
import zlib


def fingerprint(word):
    return hashlib.sha256(word.encode()).hexdigest()[:20]


# Fingerprints of known tool names and local file stems. These are regression checks,
# not a safe way to store or detect secrets.
BLOCKED = {
    "57de4cf40144bdf7d000",
    "78193ef266c1e3c2ce4e",
    "85b42e1702877c851eb7",
    "7fb519583f31cd3769c5",
    "e06d9350e7353f6f6541",
    "76e3c7bfe641ea125c0c",
    "2a744c4c78f476cf11b1",
    "a96212c7c46cb6ca1c89",
    "014c777fd4684e199413",
    "4dd942bed89cc9820e7b",
    "bf299f37279221e16c0b",
    "ab1317e87db5b9a74372",
    "c857d09db23e6822e360",
    "6ed5e3ecbcd8a5bc598f",
    "1d3fdcc8de59ab432467",
    "f7b9030aa6ca04ac6c0d",
    "645533c04b119ca9d187",
    "8a2eea687a77a1148bc2",
    "b2a88f6b31c3f99b0887",
}

RULES = {
    "local path": (r"(?<![\w.])/(?:home|private|var/folders|tmp)/(?!synthetic\b)[\w.-]+|[~]/"
                   r"|(?<![\w.])(?:users|profiles|documents and settings)/"
                   r"(?!synthetic\b|test user\b)[\w.-]+"
                   r"""|[a-z]:/(?:[^/"']+/)*[^/"']+/appdata/"""),
    "private host": (r"(?<![\w.-])(?!homeassistant\.local(?![\w.-]))"
                     r"[\w.-]+\.(?:local|lan|internal|home\.arpa)(?![\w-])"),
    "private material": (r"(?<!\*)\.local\.md\b|(?<!\w)\.(?:agents|config)[/]"
                         r"|\b(?:issues|references)[/]|\.github[/]board\b"),
    "hardware ID": r"""hardware_id["']?\s*[:=]\s*["'](?!abc123[45]|xyz(?:0000|1234|9999))[a-z]{3}[a-f0-9]{4}""",
    "device": (r"(?:display|monitor)#(?!abc1234#synthetic|def1234#synthetic)"
               r"|pci[#/]ven_|(?<!\w)serial(?:[ _-]?number)?[\"']?\s*[:=]\s*(?!std::)[\"']?[\w-]+"
               r"|\b(?:[0-9a-f]{2}:){5}[0-9a-f]{2}\b"),
    "address": (r"[\w.+-]+@[\w-]+(?:\.[a-z][\w-]*)+"
                r"|\b(?:192\.168|10\.\d{1,3}|172\.(?:1[6-9]|2\d|3[01]))(?:\.\d{1,3}){2}\b"),
}
PATTERNS = {kind: re.compile(rule) for kind, rule in RULES.items()}


def files(root):
    if (root / ".git").exists():
        names = subprocess.check_output(
            ["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard"], cwd=root)
        for name in names.split(b"\0"):
            if name:
                path = root / os.fsdecode(name)
                if path.is_symlink() or path.exists():
                    yield path
        return

    def fail(error):
        raise error

    for folder, dirs, names in os.walk(root, onerror=fail):
        for name in dirs.copy():
            path = Path(folder) / name
            if path.is_symlink():
                yield path
            elif name == "__pycache__" or (Path(folder) == root and name == "target"):
                dirs.remove(name)
        for name in names:
            yield Path(folder) / name


def clean_png(data):
    if not data.startswith(b"\x89PNG\r\n\x1a\n"):
        return False
    offset = 8
    while offset + 12 <= len(data):
        size = int.from_bytes(data[offset:offset+4], "big")
        kind = data[offset+4:offset+8]
        end = offset + size + 8
        if end + 4 > len(data) or zlib.crc32(data[offset+4:end]) != int.from_bytes(data[end:end+4], "big"):
            return False
        offset = end + 4
        if kind == b"IEND":
            return size == 0 and offset == len(data)
        if kind not in (b"IHDR", b"IDAT", b"sRGB") or (kind == b"sRGB" and size != 1):
            return False
    return False


# In source code a bare value can be an expression or a type.
ASSIGNMENT = re.compile(
    r"""(?<![\w-])(?!(?:id-token|label-password)\b)(?:\w+[_-])?(?:password|token|key)["']?\s*[:=]\s*"""
    r"""(?:(["'])(.*?)\1|([^\s,;}"']+))"""
)
PLACEHOLDER = re.compile(
    r"[$<{%].*|[*.]+|redacted|placeholder|example|your[-_ ].*|null|none|secret-fixture|synthetic-marker"
)


def inspect(text, names, suffix=""):
    text = unicodedata.normalize("NFKC", text).casefold()
    if suffix == ".py":
        text = text.replace("self.local", "").replace(r'users\n"', 'users"')
    text = re.sub(r"[\\/]+", "/", text)
    if any(name in text for name in names):
        return "identity"
    if suffix == ".rs":
        # JSON pointers into the profile settings, not filesystem paths.
        text = re.sub(r'"/profiles/(?:a|zoo)/', '"/', text)
    text = text.replace("mqtt password: not needed", "")
    source = suffix in {".rs", ".py", ".ps1", ".slint", ".iss"}
    for match in ASSIGNMENT.finditer(text):
        value = match[2] if match[1] else match[3]
        if suffix == ".sh" and value.startswith("`"):
            continue
        if suffix == ".ps1" and value.startswith("hkcu:/"):
            continue
        if value and (match[2] or not source) and not PLACEHOLDER.fullmatch(value):
            return "literal credential"
    text = re.sub(r"\bclaude\.md\b", "", text)
    tokens = re.findall(r"[a-z0-9]+", text) + re.findall(r"[a-z0-9]+(?:[._-][a-z0-9]+)+", text)
    tokens.extend(re.findall(r"[a-z0-9]+(?:[_-][a-z0-9]+)+|/[a-z]+", text))
    tokens.extend(re.findall(r"\b[a-z0-9]+-", text))
    if any(fingerprint(token) in BLOCKED for token in set(tokens)):
        return "internal name"
    for kind, pattern in PATTERNS.items():
        if pattern.search(text):
            return kind


# Only these exact upstream licence lines and the DLL import contain
# reviewed addresses or symbols resembling them.
REVIEWED = {
    "scripts/notices/ego-tree.txt": "d9e0a0ee928ceeac2fe7",
    "scripts/notices/gaussian.txt": "b40de9e979052c78f21c",
    "scripts/notices.py": "85bfc660cbd4143a12da",
    "packaging/display2mqtt.iss": "4d408db8195992d0dc48",
    "LICENSE": "7d3e6439a624c15d148c",
}


# Only these exact public repository links and owner.
PUBLIC_LINKS = {
    ("custom_components/display2mqtt/manifest.json", "0a7f1e078757da41454d"),
    ("custom_components/display2mqtt/manifest.json", "6ef91c3f60168cd747c5"),
    ("custom_components/display2mqtt/manifest.json", "436d366839af22640244"),
    ("docs/home-assistant.md", "969f4467d27b596c4fca"),
}


def problems(root):
    licence = root / "LICENSE"
    names = []
    if licence.is_file() and not licence.is_symlink():
        lines = licence.read_text(encoding="utf-8").splitlines()
        if len(lines) < 3 or fingerprint(lines[2]) != REVIEWED["LICENSE"]:
            yield "Review the licence credit"
            return
        credit = lines[2]
        names = re.findall(r"[a-z]+", credit.casefold())[2:]
    for path in files(root):
        name = path.relative_to(root).as_posix()
        if path.is_symlink() or not path.is_file() or inspect(name, names):
            yield "Review a file name or link"
            continue
        data = path.read_bytes()
        # Only the reviewed ICO regenerated from icon.svg by product_ico_matches_svg.
        if name == "crates/ui/src/icon.ico" and hashlib.sha256(data).hexdigest() == (
                "67d425f31a8c0e236407dc3f634d039ab926ca981ff49af2436b7cfcd8a919c2"):
            continue
        if path.suffix.lower() == ".png":
            if not clean_png(data):
                yield f"{name}: unexpected picture metadata or invalid PNG"
            continue
        if b"\0" in data:
            yield f"{name}: unknown binary"
            continue
        try:
            body = data.decode("utf-8")
        except UnicodeDecodeError:
            yield f"{name}: unknown binary"
            continue
        for number, line in enumerate(body.splitlines(), 1):
            if name in REVIEWED and (path != licence or number == 3) and fingerprint(line) == REVIEWED[name]:
                continue
            if (name, fingerprint(line)) in PUBLIC_LINKS:
                continue
            if name.startswith("custom_components/display2mqtt/") and path.suffix == ".py":
                # These are Home Assistant translation identifiers.
                line = re.sub(r'\b(?:_attr_)?translation_key\s*=\s*"([a-z_]+)"', r'translation_id="\1"', line)
            kind = inspect(line, names, path.suffix)
            if kind:
                yield f"{name}:{number}: possible {kind}"


if __name__ == "__main__":
    errors = list(problems(Path(__file__).resolve().parents[1]))
    for error in errors:
        print(error, file=sys.stderr)
    sys.exit(bool(errors))
