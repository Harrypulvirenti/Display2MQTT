# AGENTS.md: brief for an agent that builds or reviews

You are working on **one issue** of Display2MQTT in your own git worktree. A coordinating session usually
started you, answers your questions, reviews your work and merges it.

**Every rule is in [`CLAUDE.md`](CLAUDE.md), and it binds you**, despite its name. Read it in full, then
[`docs/architecture.md`](docs/architecture.md), then [`docs/mqtt.md`](docs/mqtt.md) if your issue touches
MQTT, then your GitHub issue. Read any additional local rules too.

## Tools

- Crate and tool docs: `npx ctx7@latest library <name> "<question>"`, then
  `npx ctx7@latest docs <id> "<question>"`. Win32: Microsoft Learn (raw Markdown at
  `https://raw.githubusercontent.com/MicrosoftDocs/sdk-api/docs/sdk-api-src/content/...`). Never memory.
- Rust may be missing from the sandbox's PATH. If `cargo` is not found, look for rustup's own folder (with
  Homebrew: `export PATH="$(brew --prefix rustup)/bin:$PATH"`) instead of asking to leave the sandbox.
- Ask before installing anything outside the worktree (rustup, Homebrew, `cargo install`).

## Your part

1. **Plan first** unless the brief says "No plan this time: start straight away." Open with _Open
   questions_: what the issue leaves open or you would otherwise assume. "No questions" needs one line
   saying what you checked. Then the files you will touch, each new dependency with its reason, and the
   evidence for each acceptance criterion. Wait for approval.
2. **Stay in your worktree and on your branch.** Write only the paths the issue authorises.
3. **When something is unclear, stop and ask**: the question, the options, the one you would pick. Never
   change the architecture, a public type described in `docs/architecture.md` or the MQTT contract silently.
4. **Tests that fail without your change**: watch them fail, and say how.
5. **Self-review before reporting**: reread the whole diff, rerun `./scripts/check.sh` on the final state,
   and report:
   1. each acceptance criterion → its evidence (command and output, test name)
   2. technical claims, each verified, documented (with source) or assumed
   3. layers respected, dependencies justified
   4. what you tried to break, and what happened
   5. each new test, and how you saw it fail first
   6. what only Windows or real hardware can confirm, and what you are least sure of

   "All green" is not a self-review.

## Committing

Commit as you go. Never push, merge or rebase.

## Resources

Report every process, container and temporary folder you create, with its id or path, and say when it is no
longer needed. End your own foreground commands. Do not delete temporary folders outside your worktree: the
coordinating session does.

## Reviewing

If you are asked to review, you did not plan or build the change. Read the whole diff before running
anything, then rerun the checks. Look first for: a way to end with no active display, a rollback that
restores something obsolete, a value taken from the wrong adapter or index, an unsound `unsafe` block, a
command executed twice or late, a secret in output. Report each finding with file, line, a concrete failure
scenario and its severity. Do not edit.

## Not yours

Picking or editing issues, merging, pushing, the main checkout,
`CLAUDE.md` and `AGENTS.md`.

**New crates:** prefer established ones. A crate that is weeks old or has few downloads needs the coordinating session's explicit
approval before cargo downloads it, test-only crates included, because its build script and tests run on this machine. Read crate
documentation in the Cargo registry source cache for the locked version; do not ask to leave the sandbox for it. Lock versions that have been out for at least two weeks, unless a newer one fixes a security problem that affects us.

