# ADR 0001 · Four crates, one executable, no async code of our own

2026-12-27 · Accepted

**Decision.** Four crates (`core`, `windows`, `mqtt`, `app`) as described in [architecture.md](../architecture.md).
The display backend is a trait with two users: Win32 and a simulator behind the `sim` feature. Our code is
synchronous, with three threads in the daemon. Bindings come from `windows-sys` (MIT/Apache-2.0).

**Why.** The logic that can lose a user's picture (matching, planning, rollback) must be testable on a Mac
and in CI, so it cannot live next to Win32 calls. A daemon that waits for a broker, a window message or a
command has nothing to gain from async code. `windows-sys` is raw bindings only: it compiles fast and adds
no code, and the unsafe surface here is about a dozen functions.

**Consequences.** `windows-sys` returns plain error codes and structs with unions: the backend wraps them
once and tests their sizes (72, 20, 48 and 64 bytes, verified on the reference PC). An MQTT library may
still bring Tokio. See [ADR 0004](0004-mqtt-client.md).

## Launcher amendment

[ADR 0005](0005-startup.md) adds a windowless launcher beside the console executable.
The launcher starts the daemon and can also start the [tray](0007-window-and-tray.md).
The launcher and console executable belong to the app crate.
