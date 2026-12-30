# CLAUDE.md: Display2MQTT

The rulebook for **every agent** in this repository: the session that plans and coordinates and the agents that
build and review. [`AGENTS.md`](AGENTS.md) is the brief for an agent that builds or reviews one issue; it points
back here. Each rule lives here once.

Read [the architecture](docs/architecture.md), [the MQTT contract](docs/mqtt.md) and the relevant
GitHub Issues and pull requests before planning. Follow any additional local rules, which may
only strengthen these rules. Never commit machine-specific instructions.

## What Display2MQTT is

A small Windows 11 agent, `display2mqtt.exe`, that switches named display profiles and exposes them over
MQTT with Home Assistant discovery. Native Rust, no runtime to install. The background program works alone; a
tray icon and settings window (ADR 0007) make it usable without a terminal or a text file. It is **not** a
monitoring tool, a remote administration tool or a KVM controller.

## Who does what

- **The maintainer** decides product questions, runs everything on the real Windows PC, and approves
  third-party licences, publishing and releases.
- **The coordinating session** plans issues, owns the architecture and the MQTT contract, approves plans,
  reviews and merges into `develop`. It writes no product code or tests.
- **A builder** plans, implements, tests and verifies one issue.
- **A fresh reviewer** checks each change. It must not have planned or built that change.

## Rules specific to this project

- **Never zero displays.** No code path may ask Windows for a configuration without an active display.
  Every apply goes through the transition engine: resolve, validate, snapshot, apply, read back, commit
  or roll back. Nothing calls `SetDisplayConfig` around it.
- **Refuse rather than guess.** An ambiguous or missing display, an unexpected active monitor or an
  unsupported session is an error with a clear message, never a best effort.
- **Never hardcode** source ids, target ids, adapter LUIDs, `DISPLAYn` numbers or the reference
  hardware's identifiers in product code. They belong to fixtures.
- **Documented Win32 APIs only.** No DDC/CI, registry display hacks, device disabling, EDID changes,
  custom timings, virtual displays or undocumented driver calls.
- **`unsafe` lives in `crates/windows` only.** Every other crate has `#![forbid(unsafe_code)]`. Each
  `unsafe` block is as small as possible and carries a `// SAFETY:` comment.
- **The simulator never ships.** It is behind the `sim` cargo feature, off by default, and the release
  build refuses it.
- **The MQTT contract changes only through its document.** A builder that needs a change stops and asks.
  Code, `docs/mqtt.md` and the fixtures change together, and `schema_version` when it breaks a consumer.
- **MQTT can only name a configured profile.** No commands, paths, scripts or raw display structures.
- **No telemetry, no inbound listener, no self-update, no administrator rights, no shell execution.**
- **Secrets** never appear in logs, errors, `doctor`, `Debug` output, command-line arguments or the repo.
- **Dependencies are a cost.** A new crate needs a reason, a licence in `deny.toml` and default features
  off where possible. `Cargo.lock` is committed.
- **Only claim what was observed.** A cross-build proves that it links. A simulator test proves the
  logic. Only the maintainer's run on the PC proves that displays switch. Say which one you have.
- **Tests never touch the maintainer's services**: no real broker, no real Home Assistant.
- **Keep the public repository safe.** No secrets, local paths, serial numbers, device paths, network
  details or personal data in commits, issues, pull requests or tracked files.
- **English everywhere.**

## Engineering standard

Checked at plan time, by the builder before it reports, and by the coordinating session in its review.

- **Current documentation, never memory**: Microsoft Learn for Win32, Home Assistant's MQTT page for
  discovery, Context7 for crates. Classify each technical claim as **verified** (observed), **documented**
  (with a source) or **assumed**.
- **Layers**: `core` knows neither Windows nor MQTT; `windows` and `mqtt` know `core` but not each
  other; `app` wires them. No abstraction before its second user, except the display backend.
- **Done means proven.** A test must fail without the change, and the report shows that it did.
- **Try to break it**: two outputs of one monitor, identical serials, ids that change between calls, a
  target that vanishes between validate and apply, a crash between apply and commit, two processes at
  once, rational refresh rates, malformed and oversized input, a broker that drops mid-command.
- **Corrections become checks.** A caught mistake adds a test or lint where possible.
- Significant decisions get an ADR in `docs/adr/`.
- **One-way doors need the maintainer**: publishing, pushing, releasing, deleting work, anything on
  `main`, accepting a licence, installing tools outside the repository.

## Checks

```bash
./scripts/check.sh           # public tree, fmt, clippy -D warnings, tests, tooling tests; Windows clippy if the target is installed
./scripts/build-windows.sh   # display2mqtt.exe from the Mac (docs/development.md)
```

Tests that change real display settings are `#[ignore]`d **and** need `DISPLAY2MQTT_HARDWARE_TESTS=1`.
They never run in CI.

## How we work

**Default to doing, not asking.** Make routine calls and state what you assumed. Ask only when the answer
changes the work, once, with a recommendation. Finish everything a blocker does not block.

**Every report opens with `Before merging`**, three lists, each stated even when empty: **Check by hand**
(what only the maintainer or real hardware can check, and why), **To decide**, **Deferred** (each already
an issue). All empty: `Nothing to check, checks green locally`.

**Report in the same shape every time:** what shipped · what is green · what needs the maintainer · what is next.

## Issues

GitHub Issues tracks open work. Only the coordinating session edits project issues.
Link each pull request to its issue and keep the status current.

Status goes `planning` → `ready` → `in-progress` → `review` → `done`. A ready issue has verifiable
acceptance criteria, authorised paths and one conflict domain (`area`).

## Working an issue

One issue, one branch, one git worktree. Builders read the issue, then **plan first**, opening with _Open
questions_. The coordinating session checks that the plan builds what the issue asks and nothing extra, that
every criterion has planned evidence, and that nothing is guessed.

**Review before merging**:
1. The builder writes a _Self-review_ (AGENTS.md).
2. A fresh reviewer reads the whole diff, issue and tests, and reruns the checks.
3. The coordinating session reads both reports, opens the flagged parts of the diff itself, sends fixes back
   in one batch and requires fresh evidence on the final commit.

**Always opened by the coordinating session itself**, whatever the reports say: `unsafe` code, everything that
builds or applies a display configuration, recovery and the watchdog, and MQTT command handling.

## Branches

`develop` is the integration branch; `main` moves only by a release the maintainer approves. Issue branches
start from `develop`. With maintainer approval, push once at the end and open a pull request
into `develop`. Never force-push. Merge only after review, with a merge commit, checks green
on the final commit and `To decide` empty. Work that only hardware can confirm may merge with
its check listed in [hardware validation](docs/hardware-validation.md).

Use your account’s GitHub noreply address for commits.
Commit messages say what changes for the reader, in the imperative, ending with `(#n)`.

## Where things live

| Path | What |
|---|---|
| `crates/core` | domain: identity, topology, profiles, planning, transitions, simulator |
| `crates/windows` | the Win32 backend, the only `unsafe` code |
| `crates/mqtt` | contract types, discovery, client |
| `crates/app` | `display2mqtt.exe`: CLI and daemon |
| `docs/` | architecture, MQTT contract, user and developer guides, `adr/` |
