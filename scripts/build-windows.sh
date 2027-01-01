#!/bin/sh
set -eu
unset CDPATH
cd "$(dirname "$0")/.."

target=x86_64-pc-windows-msvc
release="./target/$target/release"
out=${1:-./dist}
programs="display2mqtt.exe display2mqtt-launcher.exe"
python=python3
if [ "$out" = --native ]; then
    out=./dist
    programs="$programs display2mqtt-ui.exe"
    if [ "${OS:-}" = Windows_NT ]; then python=python; fi
elif [ "$out" = --ui ]; then
    out=$release
    programs=display2mqtt-ui.exe
fi
case "$out" in -*) out="./$out" ;; esac

retire_records() {
    for exe in $programs; do
        if [ -e "$out/$exe.build" ] || [ -L "$out/$exe.build" ]; then
            rm -f -- "$out/$exe.build"
        fi
    done
}
trap retire_records EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
retire_records

clean_head() {
    top=$(git rev-parse --show-toplevel) || return 1
    [ "$top" -ef . ] || return 1
    changes=$(git status --porcelain --untracked-files=all) || return 1
    [ -z "$changes" ] && git rev-parse --verify HEAD
}
commit=$(clean_head 2>/dev/null || :)
version=0.25.0
rust_version=1.100.1
if [ "${1:-}" != --native ] && [ "${DISPLAY2MQTT_ACCEPT_MS_LICENSE:-}" != 1 ]; then
    echo "Review https://go.microsoft.com/fwlink/?LinkId=2086102 and set DISPLAY2MQTT_ACCEPT_MS_LICENSE=1 only if you accept the Microsoft SDK and CRT licence." >&2
    exit 1
fi

# A rustup proxy must not bootstrap a missing toolchain during preflight.
export RUSTUP_AUTO_INSTALL=0
export RUSTC=${RUSTC:-rustc}
libdir=$("$RUSTC" --print target-libdir --target "$target" 2>/dev/null || :)
has_std=false
if [ -d "$libdir" ]; then
    for lib in "$libdir"/libstd-*.rlib; do
        if [ -f "$lib" ]; then
            has_std=true
            break
        fi
    done
fi
if [ "$has_std" = false ]; then
    echo "Missing Rust target. Install with: rustup target add $target" >&2
    exit 1
fi

compiler=$("$RUSTC" -V)
case "$compiler" in
    "rustc $rust_version "*) ;;
    *) echo "Windows builds require rustc $rust_version. Found $compiler." >&2; exit 1 ;;
esac

static="-C target-feature=+crt-static"
if [ "${1:-}" = --native ]; then
    if [ -z "$commit" ] || [ "$commit" != "${GITHUB_SHA:-}" ]; then
        echo "Native builds require a clean checkout at GITHUB_SHA. For a local build set GITHUB_SHA to the full expected commit." >&2
        exit 1
    fi
    if [ -z "${VCToolsInstallDir:-}" ]; then
        echo "Missing VCToolsInstallDir. Start Git Bash from the VS 2022 x64 developer prompt (VsDevCmd.bat -arch=x64)." >&2
        exit 1
    fi
    # Git Bash puts its own link.exe on PATH. The host build scripts and
    # target programs share the x64 MSVC triple, so select its linker in Cargo.
    vc=$(cygpath -au "$VCToolsInstallDir")
    linker="${vc%/}/bin/Hostx64/x64/link.exe"
    if [ ! -f "$linker" ] || [ ! -x "$linker" ]; then
        echo "Missing MSVC x64 linker at $linker. Check the selected Visual Studio C++ tools." >&2
        exit 1
    fi
    CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER=$(cygpath -aw "$linker")
    export CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER
    workspace=$(cygpath -aw "${GITHUB_WORKSPACE:-$PWD}")
    # Cargo splits ordinary RUSTFLAGS at spaces, including spaces in paths.
    unset RUSTFLAGS
    sep=$(printf '\037')
    export CARGO_ENCODED_RUSTFLAGS="-C${sep}target-feature=+crt-static${sep}--remap-path-prefix=$USERPROFILE=build${sep}--remap-path-prefix=$workspace=source"
    cargo build --target "$target" --release --locked --target-dir target \
        --bin display2mqtt --bin display2mqtt-launcher --bin display2mqtt-ui
else
    base=${DISPLAY2MQTT_TOOLS_DIR:-$PWD}
    mkdir -p "$base"
    base=$(cd "$base" && pwd)
    tools=$base/.tools
    xwin=$tools/bin/cargo-xwin
    if [ ! -x "$xwin" ] || [ "$("$xwin" --version)" != "cargo-xwin $version" ]; then
        cargo install --locked --root "$tools" --version "=$version" cargo-xwin
    fi

    export XWIN_CACHE_DIR="$base/.xwin-cache" XWIN_ARCH=x86_64
    unset CARGO_ENCODED_RUSTFLAGS
    export RUSTFLAGS="$static"
    # Rust embeds dependency source locations in panic messages.
    if [ -n "${HOME:-}" ]; then
        export RUSTFLAGS="$RUSTFLAGS --remap-path-prefix=$HOME=build"
    fi
    if [ "${1:-}" = --ui ]; then
        "$xwin" xwin build --target "$target" --release --locked --bin display2mqtt-ui --target-dir target
    else
        "$xwin" xwin build --target "$target" --release --locked --bin display2mqtt --bin display2mqtt-launcher --target-dir target
    fi
fi
for exe in $programs; do
    if [ "$exe" = display2mqtt-ui.exe ]; then
        "$python" ./scripts/verify-windows.py "$release/$exe" crates/ui/src/icon.ico
    else
        "$python" ./scripts/verify-windows.py "$release/$exe"
    fi
done
if [ "$out" != "$release" ]; then
    mkdir -p "$out"
    for exe in $programs; do cp "$release/$exe" "$out/"; done
fi
for exe in $programs; do
    if [ "${1:-}" = --native ]; then
        (cd "$out" && sha256sum "$exe" > "$exe.sha256")
        continue
    fi
    (cd "$out" && shasum -a 256 "$exe" > "$exe.sha256" && cat "$exe.sha256")
done

# The first-run kit has its own manifest and a fixed set of files.
if [ "${DISPLAY2MQTT_FIRST_RUN:-}" = 1 ]; then exit 0; fi
if [ -z "$commit" ] || [ "$(clean_head 2>/dev/null || :)" != "$commit" ]; then
    echo "Dirty tree, changed revision or Git unavailable: no build records written." >&2
    exit 0
fi
"$python" - "$out" "$commit" $programs <<'PYTHON'
import hashlib, json, re, subprocess, sys, tempfile
from pathlib import Path

out, commit, *names = sys.argv[1:]
packages = json.loads(subprocess.check_output(
    ["cargo", "metadata", "--offline", "--locked", "--no-deps", "--format-version", "1"]))["packages"]
if not re.fullmatch(r"[0-9a-f]{40}", commit):
    sys.exit("Invalid build revision")
records = {}
for name in names:
    owner = "display2mqtt-ui" if name == "display2mqtt-ui.exe" else "display2mqtt"
    version, = [p["version"] for p in packages if p["name"] == owner]
    if not re.fullmatch(r"(?:0|[1-9][0-9]{0,19})(?:[.](?:0|[1-9][0-9]{0,19})){2}", version):
        sys.exit("Invalid build version")
    digest = hashlib.sha256((Path(out) / name).read_bytes()).hexdigest()
    if (Path(out) / (name + ".sha256")).read_text().split()[0] != digest:
        sys.exit(f"{name}: checksum changed")
    records[Path(out) / (name + ".build")] = f"{name} {version} {commit} {digest}\n"
if (Path(subprocess.check_output(["git", "rev-parse", "--show-toplevel"], text=True).rstrip("\n")) != Path.cwd()
        or subprocess.check_output(["git", "status", "--porcelain", "--untracked-files=all"]).strip()
        or subprocess.check_output(["git", "rev-parse", "--verify", "HEAD"], text=True).strip() != commit):
    print("Working tree or HEAD changed: no build records written.", file=sys.stderr)
    sys.exit(0)
with tempfile.TemporaryDirectory(dir=out) as tmp:
    for path, line in records.items():
        (Path(tmp) / path.name).write_bytes(line.encode("ascii"))
    for path in records:
        (Path(tmp) / path.name).replace(path)
PYTHON
trap - EXIT INT TERM
