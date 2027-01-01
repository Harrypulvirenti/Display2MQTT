# Building Display2MQTT

## Apple Silicon

Use a native arm64 shell, Apple Command Line Tools, Python 3.9 or newer and
stable Rust with Cargo, rustfmt and Clippy. The workflow tests use Ruby with its
standard YAML and JSON libraries. Use the repository toolchain.
Check that `rustc -Vv` reports `aarch64-apple-darwin` as its host and that
`cargo -V` works. If only rustup is on PATH, an existing installation can
be used in the current shell with `export PATH="$(dirname "$(rustup which rustc)"):$PATH"`.

Run `./scripts/check.sh` from the repository root. It checks the public tree and runs Python tooling
tests, formatting, Clippy with warnings denied, workspace tests with the
simulator, and a default-feature compile check. Without the workspace it
runs only tooling tests. With the Windows target installed it also lints
Windows code without linking. The refusal tests run offline with fake tools.

Use the **overall** job as the required CI check. It checks every job result,
including Home Assistant. A newer branch push cancels the previous run on
that branch. Pull requests cancel older runs of the same PR separately.
Pushes to `develop` and `main`, tags and manual releases have
independent runs and always get full checks.

For other branch pushes and pull requests into `develop`, CI compares the
checkout with its merge base with `develop`. This includes earlier changes
even if their run was cancelled. Only edits to existing prose files listed in
[`ci_changes.py`](../scripts/ci_changes.py) qualify for the shorter run.
It scans the public tree and runs all of `tests/tooling`, including link,
picture and UI label checks. Additions, deletions, renames, unlisted paths
and missing or empty comparisons get full checks. Keep packaged guides,
notices and pages tested outside that suite off the list.

Full CI repeats the local checks on Linux and macOS. Native Windows CI runs Clippy,
tests and a release build, then inspects all three executables.
See [releasing](releasing.md) for the manual draft workflow. Hardware tests stay
ignored. Only a separate, supervised Windows run can confirm display changes.
CI also runs [cargo-deny](https://embarkstudios.github.io/cargo-deny/) against
the locked dependency graph. With cargo-deny installed, run
`cargo deny --all-features --locked check`. Review new licences and required
notices before changing the allowlist in `deny.toml`. Its graph covers the
Windows x64 product and Apple Silicon development target. Revisit those
targets before shipping to another platform.

The public tree check uses Git’s file list in a checkout and walks a clean export directly.
It screens names, text and PNG chunks. Review any new pictures and attribution notices by hand.
Numbers in test output paths such as `issue-N` and `tray-27` and build IDs in compatibility
fixtures predate the public repository. They do not refer to GitHub Issues or public commits.

## Mosquitto interoperability

On macOS and Linux, `check.sh` runs the otherwise ignored test when it finds
`mosquitto` and prints a skip message when absent. The test also needs
`mosquitto_pub`, `mosquitto_sub` and `mosquitto_passwd`. With all four on
PATH, run it alone from the repository root with

```sh
cargo test --locked -p display2mqtt --features sim --test mosquitto -- --ignored
```

The test starts its own foreground broker on a free IPv4 loopback port.
Credentials, broker configuration and persistence stay in a temporary
test directory. It exercises login, commands, retained state, restart and
availability. TLS is outside this test because the daemon has no test CA
setting. The MQTT library tests cover certificate and hostname checks.

Keep retention off for commands. With MQTT 3.1.1, Mosquitto clears the
retain flag on live delivery to existing subscribers. The daemon can
reject a retained replay on subscription, but a live copy can run.

## Cross-build from the Mac

The [build decision](adr/0003-windows-build.md) involves two separate choices.

1. To add the Windows standard library to your active Rust toolchain, run
   `rustup target add x86_64-pc-windows-msvc`. The script never installs it.
2. Read the [Microsoft licence](https://go.microsoft.com/fwlink/?LinkId=2086102).
   Only if you accept it, run the following from the repository root.

```sh
DISPLAY2MQTT_ACCEPT_MS_LICENSE=1 ./scripts/build-windows.sh
(cd dist && shasum -a 256 -c display2mqtt.exe.sha256 display2mqtt-launcher.exe.sha256)
```

The kit build checks the compiler reported by `rustc -V` (or `RUSTC` if set)
against `rust_version` in `scripts/build-windows.sh` before installing build tools.
A mismatch stops the build. Ordinary Cargo commands and `check.sh` still use stable Rust.
To update the kit compiler, change that one value to the approved release number,
rerun the checks and rebuild both programs with that compiler. Record the new checksums.
The compiler version alone does not guarantee byte-for-byte identical builds.

The first build installs [cargo-xwin 0.25.0](https://github.com/rust-cross/cargo-xwin/tree/v0.25.0)
under `.tools/` and downloads the CRT and SDK into `.xwin-cache/`. Cargo
uses its normal registry cache. The linker can use Rust's bundled rust-lld.
To reuse both directories across worktrees, set `DISPLAY2MQTT_TOOLS_DIR`
to a trusted absolute parent directory you control. Each build still needs
explicit consent. Keep the SDK private and never redistribute the cache.

The locked release build uses a static CRT and leaves the simulator off.
Before copying both executables to `dist/`, the script checks x86-64 PE headers,
console and launcher GUI subsystems and allowed Windows DLL imports. Unknown DLLs, dynamic CRTs
and delay imports fail the check. Both programs must also carry
[`/DEPENDENTLOADFLAG:0x800`](https://learn.microsoft.com/en-us/cpp/build/reference/dependentloadflag),
which limits the search for static DLL imports to System32 on Windows 11. Review unexpected imports before changing
the list. Only use output from a successful run. A checksum detects changes
to the file and cannot identify its publisher.

## Release inputs

Artifacts from pull requests are untrusted. Never use them for hardware tests.
Use the [tested candidate](releasing.md#get-the-tested-installer-for-the-pc-check) from
a successful push to `develop`. CI keeps the intermediate portable artifact for three days.

Use a fresh, isolated checkout of one commit for both cross-build modes. Each
successful clean build writes an ASCII `.exe.build` record beside each verified
program, after checking the checksums. The CLI and launcher default to `dist/`.
The UI stays in `target/x86_64-pc-windows-msvc/release/`. Starting either build
retires its previous records even on preflight failure. A parent Git repository
cannot supply the revision. Dirty development builds and builds without Git
still work and emit no records. The first-run kit keeps
its own manifest. Keep its output directory separate from release staging.

Use a fresh staging directory. Copy just the three executables and their matching
records there. In the same checkout with the same compiler, run
`python3 scripts/notices.py STAGE`, then follow the
[portable build contract](adr/0008-installer.md#portable-build-contract).
Stop on any error. The notices command refuses to overwrite an existing file.
Neither a clean Git check nor a checksum protects against concurrent writers,
ignored inputs or a compromised builder.

Run `cargo fetch --locked` once on a fresh checkout before `./scripts/check.sh`.
The offline notices test and generator need the locked dependency sources for
the Windows builds, Cargo metadata and the toolchain's Rust documentation.
The generator combines both packages' normal Windows dependency trees without
proc macros. This includes crates the linker may discard. Review generated
code, native libraries and embedded assets on upgrades. Update the version
checks in `scripts/notices.py` and the real-lock test together. Recheck each
supplement against the upstream file and revision listed in `SUPPLEMENTS`.
Preserve upstream copyright statements as supplied. Some licences name no
holder. Never fill gaps from Cargo author names.

The Rust section preserves the toolchain's whole `COPYRIGHT-library.html`
inventory, which also credits dependencies for other targets, plus the
library licence and LLVM exception texts. Check the Microsoft runtime version
against `xwin/crt/include/crtversion.h` and the SDK against `xwin/DONE` in the
build cache before using the reviewed entry. Review the
[Build Tools terms](https://visualstudio.microsoft.com/license-terms/vs2022-ga-diagnosticbuildtools/)
and [redistribution requirements](https://learn.microsoft.com/en-us/cpp/windows/redistributing-visual-cpp-files)
for the actual builder before release.

The generator groups identical source and data comments by package. It skips
`examples`, `tests`, `benches` and `fuzz` directories. Exclusions within files
need version-specific evidence beside `REVIEWED`. Pass on each crate's licence,
notices and source attribution comments as supplied, keeping existing supplements.
When a comment credits another project, keep the comment without seeking
additional texts from that project. Review changes to
`SOURCE_TERMS` and the [Slint widget assets](https://github.com/slint-ui/slint/blob/5d235f5fbf237c74d18c1c6af4dd1821fe46acd0/REUSE.toml).
Generation stops on unapproved source or asset terms.
The loader rejects additional licence policy sections such as
`[[licenses.clarify]]` until it understands them.

## Native Windows fallback

Use Windows x64 with Visual Studio Build Tools (Desktop development with C++
and a Windows SDK), stable MSVC Rust and Python 3. In a fresh Developer
Command Prompt at the repository root, run

```bat
cargo test --workspace --all-features --locked
set "RUSTFLAGS=-C target-feature=+crt-static"
cargo build --release --locked --target x86_64-pc-windows-msvc --bin display2mqtt --bin display2mqtt-launcher --bin display2mqtt-ui
python scripts\verify-windows.py target\x86_64-pc-windows-msvc\release\display2mqtt.exe
python scripts\verify-windows.py target\x86_64-pc-windows-msvc\release\display2mqtt-launcher.exe
python scripts\verify-windows.py target\x86_64-pc-windows-msvc\release\display2mqtt-ui.exe crates\ui\src\icon.ico
```

Keep all three verified executables together. No simulator
feature or hardware opt-in is needed for the release build.

## Window and tray

The Windows window job runs six cases in parallel on disposable desktops with
the packaged release and no broker. B clicks **Connect Home Assistant** and C
invokes its accessibility action. D clicks every sidebar page, visits **Manage
profiles** and goes through **Set up again**. E starts without settings and
saves its first profiles. F keeps one layout and undoes another before clicking
the shortcut. G repeats the shortcut immediately and after a refresh interval.
Each must reach the broker page and return to Displays. A missing input desktop
or inaccessible control fails the job. Inspect the last action, process exit and
any panic or Application Error code before attributing a failure to the application.

E and F compile `scripts/ui_sibling.rs` in a temporary directory after downloading
the ZIP. It supplies synthetic displays and confirmation responses. Only settings
reads and writes go through to the packaged CLI in the disposable account folders.
All cases run the packaged UI. None requests a real display change or broker login.

Run `./scripts/check.sh --ui` after changing `crates/ui`. Ordinary `./scripts/check.sh`
checks formatting and the Python build tests but skips compiling the UI. The UI
mode lints and tests the picture build, renders the previews and lints the
Windows program if the MSVC target is present. For pictures alone, run
`cargo run --locked -p display2mqtt-ui --features pictures` from the repository root.
It uses the core simulator and Slint's in-memory software window. No desktop
window or tray icon appears. Inspect these files under `target/`.

- `proof-100.png`, `proof-150.png`, `proof-200.png` show the same strokes, rounded
  rectangles and text at three scale factors.
- Open `target/tray-27/index.html` for paired light and dark pictures of the tray and settings pages.
  The contrast examples inject synthetic system colours. Check real Windows contrast themes and Narrator separately.
  The names start with `panel-`, `window-`, `question-`, `startup-` or `menu-study-`.
  The settings pages include 125%, 150%, 175% and 200% renders, plus short windows at 200%.
- The menu studies show icon contrast and wording. Windows supplies the native menu.
  The panel fits its contents up to five ordinary rows and scrolls longer lists. The full window
  uses three cards per row or one for long names. Output pairs scroll independently of profiles.
  The map shows observed outputs. After a confirmed switch and matching status, a light travels
  along each live cable for 250 ms. The interpreter honours Windows reduced motion. The pulse
  pictures show the midpoint on a simulated clock. Check the system toggle on Windows.
- On macOS and Linux the UI check builds the simulator to exercise the CLI pipes. The fixture uses
  isolated temporary application and state folders.

The Mac preview requests Helvetica Neue for the map. Windows uses Segoe UI.
Native window borders are outside the rendered content.

With the same Microsoft consent and prerequisites as the cross-build above, run

```sh
DISPLAY2MQTT_ACCEPT_MS_LICENSE=1 ./scripts/build-windows.sh --ui
(cd target/x86_64-pc-windows-msvc/release && shasum -a 256 -c display2mqtt-ui.exe.sha256)
cargo tree --locked -p display2mqtt-ui --target x86_64-pc-windows-msvc -e normal,build
```

The UI mode writes the verified executable and checksum to that release directory.
It leaves the first-run kit alone. The GUI verifier rejects files over 20,000,000
bytes. Only the UI can import the extra system libraries for Windows controls,
themes, input methods, DirectWrite, WinRT and UI Automation. Verify that the
tree contains AccessKit and the software renderer and excludes the Skia and
wgpu backends. The picture feature is forbidden in a Windows release.

On Windows, start the UI twice and check for a single icon and window. Minimise
and start again, then close, reopen from the tray, and open About directly from
its menu. Check keyboard navigation, Narrator, both colour schemes and 100–200%
scaling. Check idle memory with the window open and closed. Quit the UI and
separately end its process while a test daemon runs. The daemon should keep
the same process ID throughout. See the [tray controls](tray.md) and [native checks](hardware-validation.md#tray-and-confirmation).

## Installer build and Windows job

Use a trusted clean build of one revision and the [ADR 0008 stage](adr/0008-installer.md#portable-build-contract).
The Windows build machine needs the pinned and verified [Inno Setup 7.1.1 x64](https://jrsoftware.org/inno-setup/downloads)
compiler and the complete unmodified licence text from that distribution.
No compiler is needed on the Mac or the end user's PC. The two output directories
must be new. For each of two compatible release versions, run the following
with the actual stage, filenames and compiler paths.

```text
python scripts/package-release.py STAGE ZIP_OUTPUT
python scripts/build-installer.py ZIP_OUTPUT/Display2MQTT-VERSION-windows-x86_64.zip SETUP_OUTPUT --iscc ISCC_PATH --licence LICENCE_PATH
```

The second command verifies the archive against the adjacent SHA256SUMS, checks
the exact member list and verifies every inner checksum. It then leaves
`example.toml` and the inner `SHA256SUMS` in the ZIP and stages the three programs,
LICENSE and third-party notices. The version marker and Inno licence complete
the seven-file payload for [ISCC](https://jrsoftware.org/ishelp/topic_compilercmdline.htm).
The installer output directory contains the EXE and its own SHA256SUMS.
Checksums assume trusted inputs. Neither command establishes provenance or signs,
uploads or publishes anything.

The [windows-2022 builder](https://github.com/actions/runner-images/blob/main/images/windows/Windows2022-Readme.md)
uses Git Bash and `scripts/build-windows.sh --native` in the VS 2022 Enterprise
x64 developer environment with SDK 10.0.26100.0 at the workflow SHA.

For the same native build locally, open the VS 2022 x64 Native Tools Command Prompt
with SDK 10.0.26100.0 selected. From the clean repository root, start
`"%ProgramFiles%\Git\bin\bash.exe"` and run the following in Git Bash.
Replace the placeholder with the full commit you intend to build.

```sh
export RUSTUP_TOOLCHAIN=1.100.1-x86_64-pc-windows-msvc PYTHONUTF8=1
export GITHUB_SHA='<expected 40-character commit>'
rustup toolchain install "$RUSTUP_TOOLCHAIN" --profile minimal --component rust-docs
cargo fetch --locked
bash scripts/build-windows.sh --native
```

The script selects `bin/Hostx64/x64/link.exe` under `VCToolsInstallDir` for both
host and target builds. If it is missing, check the selected Visual Studio C++ tools.

Run Setup on [windows-2025](https://github.com/actions/runner-images/blob/main/images/windows/Windows2025-VS2026-Readme.md).
The builder's OS build 20348 is below Setup's minimum of 22000.

When an image changes, compare its job log and published inventory with the
VS edition, developer command path and SDK in `ci.yml`. If needed, select a
compatible image and update the workflow and runner tests together. Recheck
`crtversion.h`, the SDK, redistribution terms and notices before updating
`scripts/notices.py` and its fixtures. Confirm the installer image still meets
the minimum OS build and repeat both Windows jobs before releasing.

Keep the workflow's Rust pin and the script in sync. The notices check rejects
changes to the CRT header version or selected SDK. Use Python UTF-8 mode and install Rust documentation on the builder.

For a first upgrade test, repeat the installer build with the same ZIP, a fresh
output folder and `--test-older`. Keep its `test-only.exe` separate from release files.

Only in a **fresh disposable account** with default folders and a short new work
path, run the following. It modifies HKCU, synthetic credentials and installed files.

```text
python scripts/test_installer_windows.py OLD_SETUP NEW_SETUP NEW_ZIP NEW_WORK --disposable-account --hosted
```

This checks silent installation, idle and daemon-only updates, locked-file rollback, repair,
downgrade refusal, settings and credential retention, ZIP sign-in migration and
silent removal. It cannot establish standard-user behaviour, tray or daemon
restart on a live desktop, sign-in after reboot, removal prompts, trust warnings
or physical switching. The [desktop checks](hardware-validation.md#installer--pending-windows-validation)
cover the interactive cases. Neither mode commands a display change.

For WinGet use installer type `inno`, user scope and
`/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /SP-`. For the registered uninstaller
use `/VERYSILENT /SUPPRESSMSGBOXES /NORESTART`. Silent installation skips opening
the setup window. Silent removal keeps discovery, password and data.
[Setup exit codes](https://jrsoftware.org/ishelp/topic_setupexitcodes.htm) include
7 for preparation refusal. This script uses 10 for post-install verification or
launch failure. Treat any nonzero [uninstaller exit](https://jrsoftware.org/ishelp/topic_uninstexitcodes.htm)
as a failure and allow the uninstaller clone to finish before checking files.

The [script events](https://jrsoftware.org/ishelp/topic_scriptevents.htm) use
[temporary extraction](https://jrsoftware.org/ishelp/topic_isxfunc_extracttemporaryfiles.htm)
and [captured output](https://jrsoftware.org/ishelp/topic_isxfunc_execandcaptureoutput.htm).
The temporary CLI runs hidden `maintenance prepare`, `finish` or `undo` with
`--app DIRECTORY --owner-pid PID`. The PID comes from
[GetCurrentProcessId](https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-getcurrentprocessid).
The incoming CLI asks the tray to quit before and after acquiring the
[hold](cli.md#installer-maintenance). It backs up and replaces the payload,
then verifies the copy. A session lock accompanies readiness. Finish verifies and
releases. Undo restores before release. Restarts use the installed folder as the working
directory. After cancelling a ZIP move, the user opens the original copy.
Setup never runs a registry target.

Removal copies the installed CLI and UI into the uninstaller's temporary folder
for `maintenance preview` and `maintenance remove` with the same location arguments
and only the selected flags (`--discovery`, `--password`, `--data`). No JSON parsing in Pascal.

On the Mac, `python3 scripts/test_installer.py` checks the build inputs and script
policy. `cargo test --locked -p display2mqtt --features sim --test daemon installer::`
tests the temporary CLI with synthetic files and processes. Neither compiles Pascal.

## Tray launch and shutdown

| Invocation | Effect |
|---|---|
| `display2mqtt-ui.exe` | Open or raise the window. An active confirmation takes precedence. |
| `display2mqtt-ui.exe --tray` | Start quietly. A running tray stays as it is. |
| `display2mqtt-ui.exe --quit` | Ask the tray to exit and wait up to five seconds for its lifetime lock. No tray is created. |

For installers, capture the GUI program's redirected stdout. The quit result is a single JSON object with
`schema_version` 1, `exit_code` and `was_running`. Exit 0 means the owner left (`true`) or there was no owner
(`false`). Exit 9 means a tray action or confirmation is busy (`true`). Leave the installation alone and retry
after it finishes. Exit 1 means shutdown could not be established (`null`). An unrecognised option exits 2.
These controls apply to the guarded instance. A tray reporting that its private folder is unavailable may need
to be closed through its own menu. The installer must check the daemon separately.

### Tray ownership and requests

Only `ui.lock` establishes ownership. In the table, `g` is the generation addressed by the sender.

| File and state | Meaning and action |
|---|---|
| `ui.lock` missing or free | Before posting, report absent. After posting, a released lock means the owner closed. |
| `ui.lock` held | No second owner. A quiet launch retries briefly. A manual launch requests a window. |
| `ui.pid` leased and readable | Address generation `g`. A different generation after posting means the original owner closed. Leave the successor alone. |
| `ui.pid` unlocked, missing or unreadable while `ui.lock` is held | No decision. Check again until the five-second deadline, then report an error if still unresolved. |
| `ui.show` absent or unchanged | A quiet launch records the stamp once before trying the lock. It may discard only that exact stamp. |
| `ui.show` created or renewed during the wait | Open the window and acknowledge only the stamp handled. An invalid marker is left alone. |
| `ui-g.quit` locked by the sender | Only owner `g` acts. Missing, unlocked or other-generation requests are ignored. |
| `ui-g.busy` returned by the owner | Report busy. Without this reply, keep checking for closure. Other generations cannot answer. |

A failed lock probe or an invalid quit or busy marker reports an error. It cannot confirm shutdown.
A manual launch reads the foreground PID from the private `ui.pid` only while the owner holds a shared lock on it. A file left after a crash
does not suffice. The state directory and other processes running as the same user are trusted.
A writer with that access could substitute a locked file and redirect foreground permission.
The PID is a focus hint. The tray never uses it to send a signal or terminate a process.

### Display refreshes

After an extension finishes the tray requests a full layout read on the next two-second poll,
even if another action is still running. Reads run one at a time.
With the daemon stopped the regular 60-second check reads the current display layout from the CLI.
This uses a full refresh, including startup status and configuration if available.

### Choosing the settings file

The running background program's absolute configuration path wins. When stopped the UI prefers a validated local
file remembered in private `ui.json`, then the path registered for sign-in, then the default.
A missing or invalid hint is ignored. The UI warns if sign-in points to another file.
Resume passes the chosen path explicitly. Starting or stopping the daemon never rewrites sign-in registration.

### Tray changes and recovery

**Turn all displays on** requests extension even with a mismatched sibling version.
During a test this closes the question immediately and disables **Keep layout**. The tray leaves the input pipe open until extension finishes or the
original question expires, whichever comes first. If the desktop is busy, the tray retries
every half second for up to 15 seconds. After ten seconds you can start another attempt, at most
once every ten seconds while an older attempt is still running. The tray never kills these commands.
Installer maintenance blocks all changes, including extension.

**Save changes** uses the revision from **config read**. If the file changed elsewhere,
choose **Reload** and review the new file before entering your changes again.
Capture checks the revision before asking the program to capture a new layout. It has
no revision argument of its own. A separate editor can still race the final file check.

## Home Assistant

With [uv](https://docs.astral.sh/uv/), Cargo and `mosquitto` on PATH, run `./scripts/test_homeassistant.sh`.
It downloads managed Python 3.14 and `pytest-homeassistant[bluetooth]==2026.12.3`
into the ignored `.tools/` directory. Three pytest workers run the simulated MQTT
tests and the setup tests in parallel. Each setup case starts its own loopback Mosquitto
and simulator build of Display2MQTT and uses Home Assistant's MQTT client. Run just
these cases with `./scripts/test_homeassistant.sh -k real_setup`. No accounts or running
services are needed. The version test compares
`custom_components/display2mqtt/manifest.json` with the workspace version in
`Cargo.toml`. Change both together. Linux CI also runs hassfest.

The integration uses [MQTT discovery for setup](https://contributors.home-assistant.io/core/integrations/manifest/),
[options with reload](https://contributors.home-assistant.io/core/integrations/options-flow/)
and [push entities](https://contributors.home-assistant.io/core/quality-scale/entity-event-setup/).
See [ADR 0009](adr/0009-home-assistant-integration.md) for its scope.
