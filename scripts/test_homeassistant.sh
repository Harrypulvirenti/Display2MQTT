#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
command -v mosquitto >/dev/null || { echo "Add mosquitto to PATH for setup tests" >&2; exit 1; }
cargo build --locked -p display2mqtt --bin display2mqtt --features sim
export UV_CACHE_DIR="$PWD/.tools/uv-cache"
export UV_PYTHON_INSTALL_DIR="$PWD/.tools/python"
export UV_PYTHON_BIN_DIR="$PWD/.tools/bin"
export UV_MANAGED_PYTHON=1
exec uv run --no-project --python 3.14 --with 'pytest-homeassistant[bluetooth]==2026.12.3' \
  python -m pytest -n 3 -o asyncio_mode=auto -o asyncio_default_fixture_loop_scope=function \
    -p no:cacheprovider --basetemp="$PWD/.tools/ha-tests" tests/homeassistant "$@"
