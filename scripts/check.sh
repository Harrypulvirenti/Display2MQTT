#!/bin/sh
# Every check that runs without Windows. CI and the pre-push hook run the same script.
set -eu
cd "$(dirname "$0")/.."

case "${1:-}" in
  --ui)
    cargo fmt -p display2mqtt-ui -- --check
    cargo clippy --locked -p display2mqtt-ui --all-targets --features pictures -- -D warnings
    # Exercise the actual CLI pipes against an isolated simulated desktop.
    case "$(uname -s)" in
      Darwin|Linux) cargo build --locked -p display2mqtt --bin display2mqtt --features sim ;;
    esac
    cargo test --locked -p display2mqtt-ui --features pictures
    cargo run --locked -p display2mqtt-ui --features pictures
    if rustc --print target-libdir --target x86_64-pc-windows-msvc | xargs test -d; then
      cargo clippy --locked -p display2mqtt-ui --all-targets --target x86_64-pc-windows-msvc -- -D warnings
      cargo clippy --locked -p display2mqtt-ui --all-targets --features pictures --target x86_64-pc-windows-msvc -- -D warnings
    else
      echo "check.sh: Windows UI lint SKIPPED (missing target)"
    fi
    exit 0 ;;
  "") echo "check.sh: UI SKIPPED (run ./scripts/check.sh --ui for crates/ui)" ;;
  *) echo "usage: ./scripts/check.sh [--ui]" >&2; exit 2 ;;
esac

python3 scripts/public_tree.py
python3 -m unittest discover -s tests/tooling
python3 scripts/test_first_run.py
python3 scripts/test_release.py
python3 scripts/test_installer.py
python3 scripts/test_notices.py
[ -f Cargo.toml ] || { echo "check.sh: no Cargo workspace yet, tooling tests only"; exit 0; }

cargo fmt --all -- --check
cargo clippy --workspace --exclude display2mqtt-ui --all-targets --all-features --locked -- -D warnings
cargo test --workspace --exclude display2mqtt-ui --all-features --locked

# Homebrew does not normally put its broker in the shell's search path.
(
  PATH="$PATH:/opt/homebrew/opt/mosquitto/sbin:/opt/homebrew/opt/mosquitto/bin"
  if command -v mosquitto >/dev/null 2>&1; then
    cargo test --offline --locked -p display2mqtt --features sim --test mosquitto -- --ignored
  else
    echo "check.sh: Mosquitto interoperability SKIPPED (mosquitto not found)"
  fi
)

# The product's default build has no simulator: it must compile too.
cargo check --workspace --exclude display2mqtt-ui --locked

# Lints the Win32 code without linking, so it needs no Windows SDK.
if rustc --print target-libdir --target x86_64-pc-windows-msvc 2>/dev/null | xargs test -d; then
  cargo clippy --workspace --exclude display2mqtt-ui --all-targets --locked --target x86_64-pc-windows-msvc -- -D warnings
else
  echo "check.sh: Windows lint SKIPPED (rustup target add x86_64-pc-windows-msvc)"
fi
