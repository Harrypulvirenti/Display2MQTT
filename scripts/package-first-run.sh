#!/bin/sh
# After accepting the SDK licence (docs/development.md), run from a clean checkout:
# DISPLAY2MQTT_ACCEPT_MS_LICENSE=1 ./scripts/package-first-run.sh
set -eu
unset CDPATH DISPLAY2MQTT_TOOLS_DIR
cd "$(dirname "$0")/.."

clean_head() {
    changes=$(git status --porcelain --untracked-files=all)
    if [ -n "$changes" ]; then
        echo "Refusing a dirty worktree." >&2
        exit 1
    fi
    git rev-parse --verify HEAD
}

check_dist() {
    python3 - "$1" "$2" <<'PY'
from pathlib import Path
import sys
from scripts.local_data import check_local_data

dist = Path(sys.argv[2])
expected = {"display2mqtt.exe", "display2mqtt.exe.sha256", "first-run.txt",
            "display2mqtt-launcher.exe", "display2mqtt-launcher.exe.sha256",
            "hardware-validation.txt", "startup-test.txt", "example.toml", "build.txt"}
if dist.is_symlink():
    sys.exit("Refusing a linked dist directory.")
files = list(dist.iterdir()) if dist.exists() else []
for path in files:
    if (path.name not in expected or path.is_symlink() or not path.is_file()
            or path.stat().st_nlink != 1):
        sys.exit("Unexpected or linked file in dist. Move the folder aside.")
if sys.argv[1] == "final":
    if len(files) != len(expected):
        sys.exit("Incomplete kit.")
    try:
        for path in files:
            check_local_data(path.name, path.read_bytes())
    except ValueError as error:
        sys.exit(str(error))
PY
}

# Retire the last kit even if preflight fails. Keep rejected files out of dist.
if [ -L target ] || [ -L dist ]; then
    echo "Refusing linked build directories." >&2
    exit 1
fi
mkdir -p target
work=$(mktemp -d target/first-run.XXXXXX)
if [ -e dist ]; then
    mv dist "$work/obsolete"
    echo "Previous output moved to $work/obsolete. Do not copy it." >&2
    rm -f "$work/obsolete/display2mqtt.exe.build" "$work/obsolete/display2mqtt-launcher.exe.build"
    check_dist before "$work/obsolete"
fi
stage="$work/unverified"
mkdir "$stage"
commit=$(clean_head)
version=$(cargo metadata --offline --locked --no-deps --format-version 1 |
    python3 -c 'import json, sys
print(next(p["version"] for p in json.load(sys.stdin)["packages"] if p["name"] == "display2mqtt"))')

DISPLAY2MQTT_FIRST_RUN=1 ./scripts/build-windows.sh "$stage"
(cd "$stage" && shasum -a 256 -c display2mqtt.exe.sha256 display2mqtt-launcher.exe.sha256)
cp docs/startup-test.md "$stage/startup-test.txt"
cp docs/first-run.md "$stage/first-run.txt"
cp docs/hardware-validation.md "$stage/hardware-validation.txt"
cp config/example.toml "$stage/example.toml"
printf 'display2mqtt %s\nCommit %s\n' "$version" "$commit" > "$stage/build.txt"
check_dist final "$stage"
after=$(clean_head)
if [ "$after" != "$commit" ]; then
    echo "HEAD changed during build. Do not copy this kit." >&2
    exit 1
fi
# A single rename publishes the checked directory or fails (including across volumes).
python3 -c 'import os, sys; os.rename(sys.argv[1], "dist")' "$stage"
echo "Ready to copy dist/ at $commit"
