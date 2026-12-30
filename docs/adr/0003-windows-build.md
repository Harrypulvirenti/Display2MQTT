# ADR 0003 · Cross-build with cargo-xwin, decide compatibility on Windows CI

2026-12-27 · Accepted. The maintainer approved both items below on 2026-12-27.

**Decision.** `scripts/build-windows.sh` builds `x86_64-pc-windows-msvc` from the Mac with `cargo-xwin`,
installed in the repository's `.tools/`, with its SDK cache in `.xwin-cache/`. Releases are built by a
native Windows GitHub Actions runner. The fallback is `cargo build --release` on a Windows PC with the
Visual Studio Build Tools.

**Why.** The Rust target alone has no Windows import libraries or C runtime. `cargo-xwin` downloads them
from Microsoft, so nothing is installed system-wide. The MinGW target would avoid the Microsoft licence but
would ship a different ABI and runtime from the one CI and most users build.

**Approved.** (1) `rustup target add x86_64-pc-windows-msvc`, in the user's toolchain. (2) The
Microsoft licence for the CRT and Windows SDK (<https://go.microsoft.com/fwlink/?LinkId=2086102>), which
using `cargo-xwin` accepts. The script never accepts it silently: it stops until
`DISPLAY2MQTT_ACCEPT_MS_LICENSE=1` is set. The SDK files are never redistributed.

**Consequences.** A build that links on the Mac proves nothing about behaviour on Windows. Dependencies that
compile C or assembly are avoided, because they would need clang and more of the SDK.
