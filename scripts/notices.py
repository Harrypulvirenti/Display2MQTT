"""Write the Windows release notices from the offline Cargo cache and Rust sysroot."""
import html
import json
import os
from pathlib import Path
import re
import subprocess
import sys

from local_data import check_local_data

ROOT = Path(__file__).resolve().parents[1]
TARGET = "x86_64-pc-windows-msvc"
# Upstream root files omitted from the archives. Each revision is also checked
# against the package's .cargo_vcs_info.json. Identical texts share a copy.
SUPPLEMENTS = {
    "accesskit@0.25.2": ("AccessKit/accesskit", "f3026222559c7f5f46d8f25cb7404de68eb149f0", "LICENSE-APACHE"),
    "accesskit_consumer@0.39.3": ("AccessKit/accesskit", "6d0a5fef47a2b4a4395b8689eb6db9d35874f7f8", "LICENSE-APACHE"),
    "accesskit_windows@0.35.3": ("AccessKit/accesskit", "6d0a5fef47a2b4a4395b8689eb6db9d35874f7f8", "LICENSE-APACHE"),
    "accesskit_winit@0.34.3": ("AccessKit/accesskit", "6d0a5fef47a2b4a4395b8689eb6db9d35874f7f8", "LICENSE-APACHE"),
    "clipboard-win@5.5.0": ("DoumanAsh/clipboard-win", "a71229f8eab05000491982a0e6b4b3e66b3e0c6c", "LICENSE"),
    "lyon_algorithms@1.0.22": ("nical/lyon", "db98d26a1a90076a7a894262dcb51117eef643c8", "LICENSE-MIT"),
    "lyon_geom@1.0.20": ("nical/lyon", "db98d26a1a90076a7a894262dcb51117eef643c8", "LICENSE-MIT"),
    "lyon_extra@1.1.0": ("nical/lyon", "56219c95c658d4f39de7b190d98e57d5773ba241", "LICENSE-MIT"),
    "lyon_path@1.0.19": ("nical/lyon", "56219c95c658d4f39de7b190d98e57d5773ba241", "LICENSE-MIT"),
    "rumqttc@0.25.1": ("bytebeamio/rumqtt", "f1e9e8d558783f942993046679cdf3c8c3a3d36b", "LICENSE"),
    "taffy@0.15.1": ("DioxusLabs/taffy", "0064bd54cbe38bf1d8bcd6ec6ab0704d45fb048a", "LICENSE"),
}
# Reviewed embedded/generated material. libm includes musl and CORE-MATH
# credits in LICENSE.txt. Inter is wasm/QNX only, Tuffy a fontdb test fixture.
# Slint compiler build.rs includes every widget style. Attribution source:
# https://github.com/slint-ui/slint/blob/5d235f5fbf237c74d18c1c6af4dd1821fe46acd0/REUSE.toml
REVIEWED = {
    # CC-BY-3.0 covers examples/matching.rs only, per the crate README.
    # LICENSE-THIRD-PARTY covers that example and tests/golang.rs and tests/mpsc.rs.
    "crossbeam-channel": ("0.5.17",),
    # src/utf8.rs:1724-1728 dedicates only the trailing #[cfg(test)] module to CC0.
    "utf_types": ("1.0.0",),
    "tracing-core": ("0.1.37",),  # bundled spin only without std
    "dpi": ("0.1.2",), "fontdb": ("0.24.0",),
    "miniz_oxide": ("0.8.9", "0.9.1"), "i-slint-common": ("1.19.1",),
    "i-slint-compiler": ("1.19.1",), "windows_x86_64_msvc": ("0.52.6",),
}
ICONS = {
    "MIT": "Fluent icons — Copyright © Microsoft Corporation",
    "Apache-2.0": "Material Icons (material, cupertino, qt) https://github.com/material-icons/material-icons",
    # Attribute, retain notices and link the licence. Share only unadapted logos.
    "CC-BY-ND-4.0": "MadeWithSlint logos — Copyright © SixtyFPS GmbH <info@slint.dev>",
    # Credit System76, retain notices, mark changes and share adaptations alike.
    "CC-BY-SA-4.0": "Cosmic Icons by System76 https://github.com/pop-os/cosmic-icons",
}


# Additional source terms, never an allowlist.
W3C = ("W3C-20150513", "Show full notice, prior terms, short notice and changes. No promotional use of names.")
SOURCE_TERMS = {
    "color_quant": ("1.1.0", "LicenseRef-NeuQuant", "Keep Anthony Dekker's copyright notice intact."),
    "winit": ("0.30.13", *W3C),
    "cursor-icon": ("1.2.0", *W3C),
    "image": ("0.25.10", "IJG", "Acknowledge IJG in documentation, assume liability and avoid author promotion."),
    "libm": ("0.2.16", "SunPro", "Preserve the Sun Microsystems permission and copyright notices."),
    "roxmltree": ("0.21.3", "ISC", "Retain the ego-tree copyright and permission notice."),
    "resvg": ("0.49.0", "BSD-2-Clause", "Include the Gaussian IIR copyright, conditions and disclaimer."),
    "harfrust": ("0.12.0", "Unicode-3.0", "Preserve the Unicode data notices."),
    # REUSE.toml above covers the velocity tracker and both scroll simulations.
    "i-slint-core": ("1.19.1", "BSD-3-Clause", "Preserve Flutter's notice, conditions and disclaimer. No endorsement."),
}


def check_terms(graph, allow):
    errors = []
    for pkg in graph:
        name, version = pkg["name"], pkg["version"]
        key = f"{name}@{version}"
        required = set()
        if name in SOURCE_TERMS:
            reviewed, licence, _ = SOURCE_TERMS[name]
            if version != reviewed:
                raise ValueError(f"{key}: review source terms again")
            required.add(licence)
        if name == "i-slint-compiler":
            required.update(ICONS)
        missing = required - allow["*"] - allow.get(key, set())
        if missing:
            errors.append(key + " " + ", ".join(sorted(missing)))
    if errors:
        raise ValueError("unapproved source or widget licences: " + "; ".join(sorted(errors)))


def packages():
    def cargo(*args):
        try:
            return subprocess.check_output(["cargo", *args, "--locked", "--offline"], cwd=ROOT, text=True)
        except subprocess.CalledProcessError as error:
            raise ValueError("Offline Cargo failed. Populate the cache with cargo fetch --locked.") from error

    metadata = json.loads(cargo("metadata", "--format-version", "1", "--filter-platform", TARGET))
    wanted = set()
    for owner in ("display2mqtt", "display2mqtt-ui"):
        tree = cargo("tree", "--target", TARGET, "-p", owner, "-e", "normal,no-proc-macro",
                     "--prefix", "none", "--format", "{p}")
        wanted.update(" ".join(line.split()[:2]) for line in tree.splitlines())
    for key in sorted(wanted):
        matches = [p for p in metadata["packages"] if f"{p['name']} v{p['version']}" == key]
        if len(matches) != 1:
            raise ValueError(f"{key}: ambiguous or missing Cargo package")
        if matches[0]["id"] not in metadata["workspace_members"]:
            yield matches[0]


def policy(path):
    # Only the repository's [licenses] syntax. Reject unconsumed input.
    text = re.sub(r"(?m)^[ \t]*#.*$", "", path.read_text())
    for line in text.splitlines():
        if re.match(r"""[ \t\[\"']*licenses\b""", line) and line != "[licenses]":
            raise ValueError("Unsupported deny.toml licence setting")
    sections = re.split(r"(?m)^\[([^\n]+)\]\s*$", text)
    if sections[1::2].count("licenses") != 1:
        raise ValueError("Expected one [licenses] section")
    body = sections[2::2][sections[1::2].index("licenses")]
    token = r'"([a-zA-Z0-9.@ _-]+)"'
    match = re.fullmatch(r'\s*allow\s*=\s*\[((?:\s*' + token + r'\s*,)*)\s*\]\s*'
                         r'exceptions\s*=\s*\[(.*?)\]\s*', body, re.S)
    if not match:
        raise ValueError("Unsupported deny.toml licence policy")
    result = {"*": set(re.findall(token, match[1]))}
    for line in match[3].strip().splitlines():
        item = re.fullmatch(r'\s*\{ crate = ' + token + r', allow = (\[' + token + r'(?:, ' + token + r')*\]) \},', line)
        if not item or item[1] in result:
            raise ValueError("Unsupported deny.toml exception")
        result[item[1]] = set(json.loads(item[2]))
    return result


def choose(key, expr, policy):
    allowed = policy["*"] | policy.get(key, set())
    if expr == "Apache-2.0 WITH LLVM-exception" and expr in allowed:
        return [expr]
    if expr == "Apache-2.0 AND MIT" and {"Apache-2.0", "MIT"} <= allowed:
        return ["Apache-2.0", "MIT"]
    if expr in ("MIT/Apache-2.0", "Apache-2.0/MIT"):
        expr = expr.replace("/", " OR ")
    if re.fullmatch(r"[A-Za-z0-9.-]+(?: OR [A-Za-z0-9.-]+){0,2}", expr or ""):
        choices = expr.split(" OR ")
        preferred = "Apache-2.0" if key.startswith("accesskit") else "MIT"
        for choice in sorted(choices, key=lambda x: x != preferred):
            if choice in allowed:
                return [choice]
    raise ValueError(f"{key}: missing, unsupported or unapproved licence {expr!r}")


def read(path):
    text = path.read_text(encoding="utf-8")
    if not text.strip():
        raise ValueError(f"empty {path.name}")
    return text


# Scan entire packaged sources, including generated tables and data headers.
TERMS = (
    "copyright", "©", "(c)", "permission", "redistribut", "acknowledg", "freely granted",
    "license", "licence", "origin:", "based on", "inspired by", "credit to", "credits to",
    "ported from", "derived from", "adapted from", "copied from", "taken from", "translated from",
    "port of", "ported to", "translation of", "vendored", "extracted from", "forked from",
    "fork of", "modified from", "adaptation of", "borrowed", "stolen from", "courtesy of", "thanks to",
)
PREFILTER = tuple(term.encode() for term in TERMS)
SUFFIX = {"(c)": r"\s*\d{4}", "permission": r"\b"}
CLAUSE = re.compile("|".join(re.escape(term) + SUFFIX.get(term, "") for term in TERMS), re.I)
COMMENT = re.compile(r"/\*|(?:(?:^[ \t]*(?://|#(?![!]?\[))|(?<!:)//)[^\n]*(?:\n|$))+", re.M)
DELIMITER = re.compile(r"/\*|\*/")


def comments(text, rust):
    pos = 0
    while match := COMMENT.search(text, pos):
        pos = match.end()
        if match[0] == "/*":
            depth = 1
            for delimiter in DELIMITER.finditer(text, pos):
                if delimiter[0] == "*/":
                    depth -= 1
                elif rust:
                    depth += 1
                if not depth:
                    pos = delimiter.end()
                    break
            if depth:  # An unmatched delimiter in e.g. a string literal.
                continue
        block = text[match.start():pos].strip()
        if CLAUSE.search(block):
            yield block


def source_notices(root, key):
    blocks = set()
    for path in root.rglob("*"):
        if {"examples", "tests", "benches", "fuzz"} & set(path.relative_to(root).parts[:-1]):
            continue
        if not path.is_file() or path.parent.name == "LICENSES":
            continue
        data = path.read_bytes()
        if b"\0" in data:
            continue
        lower = data.lower()
        if not any(term in lower for term in PREFILTER):
            continue
        text = data.decode("utf-8", errors="replace").replace("\r\n", "\n")
        if key == "utf_types@1.0.0" and path == root / "src/utf8.rs":
            text, marker, tail = text.partition("// Any copyright to the test code below")
            if not marker or "#[cfg(test)]\nmod tests {" not in tail:
                raise ValueError("review utf8.rs test boundary")
        blocks.update(comments(text, path.suffix == ".rs"))
    return sorted(blocks)


def entry(pkg, allow, seen=None):
    name, version = pkg["name"], pkg["version"]
    key = f"{name}@{version}"
    root = Path(pkg["manifest_path"]).parent
    if version not in REVIEWED.get(name, (version,)):
        raise ValueError(f"{key}: review embedded material again")
    selected = choose(key, pkg["license"], allow)
    parts = [key + " — " + " AND ".join(selected)]
    if name in SOURCE_TERMS:
        parts.append("Additional source terms — " + SOURCE_TERMS[name][1])
    try:
        for block in source_notices(root, key):
            if seen is None:
                parts.append(block)
            else:
                seen.setdefault(block, []).append(key)
        if name == "i-slint-core":
            parts.extend(["https://github.com/flutter/flutter/blob/d6bed8ff6135cdd414f14edc3063f761d47ca846/LICENSE",
                          read(ROOT / "scripts/notices/flutter.txt")])
        if name == "image":
            parts.append("This software is based in part on the work of the Independent JPEG Group.")
        if name == "roxmltree":
            parts.extend(["https://github.com/rust-scraper/ego-tree/blob/v0.10.0/LICENSE",
                          read(ROOT / "scripts/notices/ego-tree.txt")])
        if name == "resvg":
            parts.extend(["https://www.ipol.im/pub/art/2013/87/gaussian_20131215.tgz",
                          "gaussian_conv_am.c and BSD_simplified.txt",
                          read(ROOT / "scripts/notices/gaussian.txt")])
        if key in SUPPLEMENTS:
            repo, rev, filename = SUPPLEMENTS[key]
            if json.loads(read(root / ".cargo_vcs_info.json"))["git"]["sha1"] != rev:
                raise ValueError("unexpected upstream revision")
            expected = {"LICENSE-MIT": "MIT", "LICENSE-APACHE": "Apache-2.0"}.get(filename, pkg["license"])
            if selected != [expected]:
                raise ValueError("licence differs from reviewed supplement")
            source = f"https://github.com/{repo}/blob/{rev}/"
            parts.extend([source + filename, read(ROOT / "scripts/notices" / (repo.split("/")[1] + ".txt"))])
            if repo == "AccessKit/accesskit" and name != "accesskit_winit":
                parts.extend(choose(key, "BSD-3-Clause", allow))
                parts.extend([source + "LICENSE.chromium", read(ROOT / "scripts/notices/chromium.txt")])
        else:
            for licence in selected:
                suffix = {"Apache-2.0": "apache", "BSD-3-Clause": "bsd"}.get(licence, licence.lower())
                if name == "dpi" and licence == "MIT":
                    suffix = "libm-mit"
                candidates = [p for p in root.iterdir() if re.fullmatch(
                    r"licen[cs]e-(" + re.escape(suffix) + "|" + re.escape(licence.lower()) + r")(\.md|\.txt)?", p.name.lower())]
                candidates.extend((root / "LICENSES").glob(licence + ".*"))
                if not candidates:
                    candidates = [p for p in root.iterdir() if p.name.lower() in ("license", "license.txt", "license.md")]
                if len(candidates) != 1:
                    raise ValueError(f"missing or ambiguous {licence} text")
                text = read(candidates[0])
                if candidates[0].name.lower() in ("license", "license.md", "license.txt"):
                    marker = {"MIT": "permission is hereby granted", "Apache-2.0": "apache license",
                              "BSL-1.0": "boost software license", "Unicode-3.0": "unicode license v3",
                              "Zlib": "origin of this software", "BSD-2-Clause": "redistribution and use",
                              "BSD-3-Clause": "neither the name"}.get(licence)
                    if not marker or marker not in " ".join(text.lower().split()):
                        raise ValueError(f"unrecognised {licence} text")
                parts.append(text)
        if name == "libm":
            parts.extend(choose(key, "BSD-2-Clause", allow))
        for path in sorted(root.iterdir()):
            if re.fullmatch(r"(copyright|notice)([.-].*)?", path.name, re.I):
                parts.append(read(path))
        if name == "i-slint-compiler":
            missing = ICONS.keys() - allow["*"] - allow.get(key, set())
            if missing:
                raise ValueError("unapproved widget icons: " + ", ".join(sorted(missing)))
            for licence, credit in ICONS.items():
                path = root / "LICENSES" / (licence + ".txt")
                if licence == "CC-BY-SA-4.0":
                    path = rust_docs() / "licenses" / path.name
                parts.extend([licence, credit, read(path)])
    except (OSError, KeyError, ValueError) as error:
        raise ValueError(f"{key}: {error}") from error
    return "\n".join(parts)


def rust_docs():
    rustc = os.environ.get("RUSTC", "rustc")
    return Path(subprocess.check_output([rustc, "--print", "sysroot"], text=True).strip()) / "share/doc/rust"


CRT = "14.44.35220.0"
SDK = "10.0.26100"


def check_native(header, sdk):
    versions = dict(re.findall(r"#\s*define\s+_VC_CRT_(\w+)_VERSION\s+(\d+)", read(header)))
    crt = ".".join(versions.get(k, "") for k in ("MAJOR", "MINOR", "BUILD", "RBUILD"))
    sdk = sdk.rstrip("\\")
    if crt != CRT or sdk != SDK + ".0":
        raise ValueError("review Microsoft runtime and SDK notices for this toolchain. "
                         f"Found CRT {crt} and SDK {sdk}. Expected CRT {CRT} and SDK {SDK}.0.")


def render(graph):
    allow = policy(ROOT / "deny.toml")
    parts = ["Made with Slint — https://slint.dev/ (see AboutSlint in the About window)"]
    graph = sorted(graph, key=lambda p: (p["name"], p["version"]))
    check_terms(graph, allow)
    seen = {}
    parts.extend(entry(pkg, allow, seen) for pkg in graph)
    for block, keys in seen.items():
        parts.append(", ".join(keys) + "\n" + block)
    docs = rust_docs()
    library = read(docs / "COPYRIGHT-library.html")
    if "Rust Standard Library" not in library:
        raise ValueError("Missing Rust Standard Library notices")
    parts.append(html.unescape(re.sub(r"<[^>]*>", "", library)))
    for licence in ("MIT", "Apache-2.0", "LLVM-exception", "Unicode-3.0"):
        parts.append(read(docs / "licenses" / (licence + ".txt")))
    parts.append(f"""Microsoft Visual C++ static runtime {CRT} (x64), UCRT (Windows SDK {SDK})
Copyright (c) Microsoft Corporation. All rights reserved.
https://visualstudio.microsoft.com/license-terms/vs2022-ga-diagnosticbuildtools/
https://learn.microsoft.com/en-us/cpp/windows/redistributing-visual-cpp-files""")
    data = ("\n\n".join(parts) + "\n").encode()
    check_local_data("THIRD-PARTY-NOTICES.txt", data)
    return data


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit("usage: python3 scripts/notices.py STAGE")
    try:
        if sys.platform == "win32":
            check_native(Path(os.environ["VCToolsInstallDir"]) / "include/crtversion.h",
                         os.environ["WindowsSDKVersion"])
        data = render(packages())
        with (Path(sys.argv[1]) / "THIRD-PARTY-NOTICES.txt").open("xb") as file:
            file.write(data)
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        sys.exit(f"Cannot generate notices: {error}")
