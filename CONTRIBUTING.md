# Contributing

Thank you for helping. Small, focused changes are the easiest to review.

## Before you start

- For a bug, open an issue with the version, what you did, what you expected and what happened. `display2mqtt.exe doctor` shows
  useful details. Read its output and remove anything private before you post it.
- For a new feature, open an issue first. Display2MQTT switches Windows display outputs. It does not control monitors or KVMs, and it
  is not a remote administration tool.
- For a security problem, follow [SECURITY.md](SECURITY.md) instead.

## Build and check

You can build and test on macOS, Linux or Windows. The tests use a simulated display setup and never change your real displays.
[Building Display2MQTT](docs/development.md) explains the setup.

```bash
./scripts/check.sh        # formatting, lints and tests
./scripts/check.sh --ui   # the window: tests, pictures and lints
```

Both must pass before you open a pull request.

## Rules for a change

- Read the [architecture](docs/architecture.md) first. [CLAUDE.md](CLAUDE.md) holds the project's rules for everyone, people included.
- Never leave the PC without an active display. Every switch goes through the transition engine.
- `unsafe` code stays in `crates/windows`.
- A change to the [MQTT contract](docs/mqtt.md) needs an agreed issue first.
- Add a test that fails without your change.
- Say what you tested and where. Tests in the simulator do not prove that real displays switch.
- A new dependency needs a reason and a licence that `deny.toml` allows.
- Write in English. Keep passwords, addresses, serial numbers and local paths out of commits and issues.

## Pull requests

Use your GitHub noreply address for commits. Open pull requests into `develop`. Say in the commit message what changes for the reader, in the imperative, for example
"Keep the last layout when a display disappears (#n)". Replace n with the GitHub issue number. By contributing you agree that your work is published under the
[MIT licence](LICENSE).
