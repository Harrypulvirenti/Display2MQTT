# ADR 0002 · Recovery through a journal, with a watchdog only for interactive tests

2026-12-27 · Accepted

**Decision.** Every transition writes a journal entry with a random id before it touches Windows. Unattended
changes verify and roll back in the same process. Interactive ones also start a separate watchdog process
before the change. A watchdog acts only while the journal still holds its id as `pending`.

**Why.** A timer inside the process dies with it, so a test that can leave a black screen needs a second
process. For an unattended switch that takes about a quarter of a second, a process per switch costs more
than it protects: the next start repairs an interrupted transition from the journal, once.

**Consequences.** After a crash in the middle of an unattended switch, repair waits for the next start. The
daemon's autostart covers the common case, and `restore --extend` works without any file. The id check
makes a late watchdog harmless, and one recorded restore attempt makes a recovery loop impossible.

## Amendment, 2026-12-27: rules added after the first engine review

1. **A start never leaves the desktop dark.** If outputs are connected, the session allows a change and none is active,
   the next start calls `extend_all` whatever the journal says, terminal states included. This is safe to repeat.
2. **The last resort is recorded as `extending` before the call** and closed after it. A start that finds `extending`
   closes it if a display is active, and otherwise follows rule 1.
3. **A replacement inherits the rollback.** A new transition over an unconfirmed one keeps the older entry's `previous`,
   so a failure or crash returns to the last layout someone accepted, never to the unconfirmed one.
4. **Asking permanently for the layout under test confirms it.** It is saved and committed, not reported as no change.
5. **Failed bookkeeping does not shorten recovery.** The restore still gets its full budget, and closing the entry is
   tried again afterwards. If the entry cannot be written, the engine tries to remove it and tells the watchdog to retire.
   When storage stays unwritable and the entry cannot be removed, a later start may restore once more: accepted, and reported.
6. **Every outcome carries the topology that was verified**, not a later unchecked read.
7. **`extend_all` is judged by the engine**, which reads back for up to 5 seconds. The backend only reports the call.
8. **An unreadable desktop is not a reason to stop.** A start polls for up to 5 seconds. If the topology still cannot be
   read and an entry is unfinished, recovery runs as usual, down to `extend_all`. Without an unfinished entry it reports
   the error and changes nothing.
9. **Asking permanently for the layout in place always wins over an unconfirmed entry**, whatever that entry's target was.
10. **Every read-back after an apply is polled**, the one after saving included.

A captured timing is checked strictly. The signal Windows is running now is not: refusing it could block a rollback.
Rotation, scaling and pixel format of an active output come from the plan, never from an older capture.

The unfinished entry is evidence that recovery is needed. It is never removed before `extend_all` has been attempted, even
if it cannot be updated: the watchdog is told to retire, and closing or removing the entry comes after the call. A crash
in between may restore the last accepted layout once more, which is better than a dark desktop.

Unknown display preferences stay unknown. A plan that turns on an output which was off carries no rotation, scaling or
pixel format; the backend then uses the capture, or the driver's default. Known ones are applied, and the read-back
checks rotation. Scaling and pixel format are not compared, because a driver may resolve them to an equivalent value.
The state that is saved and committed is the one that was read back, never the one that was planned.

## Amendment, 2026-12-28: when a guard may leave

A *guard* is a watchdog process, or the foreground process of an interactive test. The first review of the watchdog found moments
at which both left and a test layout stayed on screen. These rules replace "acts only while the journal still holds its id as `pending`".

11. **A guard leaves only when nothing is unfinished.** That is a journal without an unfinished entry, read under the lock, or its own
    liveness object retired by the engine. An entry with another id, `recovering`, `extending` or `committing` is not a reason to leave.
    Several guards may wait at once; the lock lets one act.
12. **An unfinished entry whose owner is gone is recovered by any guard**, under the lock, with the same decisions as a start: a live pending
    owner is left alone, an interrupted restore goes to `extend_all`. Holding the lock proves that no handshake is in progress. The
    foreground process may leave when a newer transition took over, as long as its own watchdog is alive.
13. **A read error proves nothing.** A guard keeps the last entry it read. It retries, and if the journal stays unreadable for 5 seconds after
    the deadline or the loss of its parent, it restores from that copy under the lock, unless it was retired.
14. **A guard that could not try has not failed.** While the session does not allow a change or the lock is busy it keeps waiting, once a
    second at most when it waits for the session.
15. **`keep` counts when it arrives before the deadline.** Its verification may end later, for up to 5 seconds, and then commits or restores.
16. **`restore --extend` works without a usable state folder.** It keeps the session check and the lock, and reports the storage problem.

## Amendment, 2026-12-28, second: acceptance has its own signal

The second review found that a guard could undo an accepted layout when only that guard could not read the journal, and that moving a
damaged journal away made every guard leave. Where these rules differ from 11 to 15, these win.

17. **A guard leaves for two reasons only**: its own liveness object was retired, or it read a finished entry under the lock. A missing journal
    is not a finished one: it counts as unreadable (rule 13).
18. **The engine retires a guard when its layout is settled**, under the lock and independently of the journal: its own guard right after the
    commit or the verified rollback is recorded, and the guard it replaced once the replacement is in place, with a ready guard or committed.
    A replacement that fails retires nobody. A retired guard never acts, whatever it remembers.
19. **An on-time `keep` is known to both processes.** The foreground passes it on with its arrival time, and either may complete it, for as long as
    the session or the lock delays it. The short allowance at the deadline only covers the time to pass it on. A `keep` that arrived in time
    but ends in a restore is reported as a failure (exit 6), never as success.
    An empty input check can trigger expiry only if it began at least 100 ms after the deadline.
    If both processes stall at the deadline and delivery takes over 100 ms, the test rolls back and reports failure. Waiting indefinitely would delay recovery.
20. **`committing` is accepted.** Nothing undoes it and it does not block a new transition. Publishing the last known good copy is retried for up to
    5 seconds, then the command ends with success and a storage warning; the next start tries again.
21. **A damaged journal is kept as evidence** beside the new one. If a guard is alive for the lost entry, it still restores (rule 17).

## Amendment, 2026-12-28, third: one test at a time

Three reviews in a row found a new way to lose the last accepted layout, and most of them needed a second transition over an unconfirmed one:
inherited rollbacks, several guards, and retirement in chains. That feature is worth less than what it costs, so it is removed.

22. **While a test runs, no other transition starts.** Apply, temporary, confirm and restore are refused as busy (exit 9, `busy` over MQTT) before
    anything is written. The message says how to end the test: answer it, wait for its deadline, or use `restore --extend`.
    Rules 3, 4 and 9 no longer apply to a running test, and the parts of 11, 12 and 18 about replaced guards are void.
23. **A running test is known without the journal.** There is one guard slot per user, with a fixed name, not one per transition. A slot in use
    means a test is running, even if the journal is missing or damaged. The slot carries liveness and retirement.
24. **`restore --extend` works during a test, and ends it only once it succeeded.** Under the lock it extends and verifies first. Then it closes the
    entry and retires the slot, the slot even if the entry cannot be written. Until then it changes neither: if the call is refused or
    the process dies, the test goes on and its guard restores as usual. The same holds without a running test: an unfinished entry
    stays as it was until the extension is verified, so the next start can still repair it.
    A start that finds `extending` closes it only if every connected output is active; otherwise it calls `extend_all` once more
    and closes the entry with the result. This replaces the second sentence of rule 2.
25. **A dead guard leaves an ordinary unfinished entry**, which the next start repairs as before, before any new transition.

**Accepted limit.** If the process dies in the instant between recording an acceptance and signalling it, and the watchdog also cannot read the
journal for more than 5 seconds, the watchdog restores the previous accepted layout. That takes two independent faults, one of them timed to the
millisecond, and ends with a layout the user had accepted before.

26. **A partly successful emergency extension is kept.** `restore --extend` is what someone types when they cannot see the desktop. If no test is
    running, no entry is unfinished, and only some outputs come on, it says so (exit 7) and changes nothing back: the layout before it may be
    the dark one. Every active output it reached is an improvement, and the command can be repeated.

## Amendment, 2026-12-28, fourth: late displays and entries that cannot be closed

27. **An empty read cannot judge a change.** Before submission, report absence immediately. After submission, wait inside
    the current step for up to 5 consecutive seconds without a connected output, excluding that time from verification and
    retry budgets but limiting the whole step to 30 seconds, including repeated absences. These limits cannot interrupt a
    blocked driver call. Only a longer absence or the absolute limit pauses the step in its current journal phase.
    Rule 8 still governs read errors. A start with unfinished recovery or a pending close reports missing (exit 4), as does a
    command interrupted by prolonged absence. An idle start needs no display. A paused guard releases the lock and checks
    once a second. A finished entry ends the guard immediately with the recorded result, even if the desktop has changed.
    An on-time keep remains valid when outputs return. Each process remembers submission in its guard state and saves the
    confirmed target at most once, verifying it on resumption to accept or roll back, so only an absence longer than 5 seconds
    can lead to a second save by the other process.
    The rollback budget starts with the first connected output, even if others are missing. An interrupted rollback retains
    `recovering`. When outputs return, close if the previous layout is already there, otherwise extend. Never start a second
    rollback. An interrupted extension retains `extending` and follows rule 24.
28. **What a process has settled, it never restores again.** If a recovered entry can be neither closed nor removed, the process remembers its id
    and the intended result across commands and only retries closing it. Forget the decision when the entry is closed, removed or
    replaced or advances to a different phase. A failed recovery marker also survives in process memory for that id and disk phase,
    so a disconnect cannot start a second rollback. Rule 1 still lights a connected but dark desktop independently of that entry.
    This narrows rule 5 to a new process, which may restore once more.

**Accepted limits**

- If a marker write fails, a peer writes that phase and dark-desktop recovery then cannot write, the first process may retain the older phase and repeat extension over a manual layout.
- A synthetic guard for `applying` can retry indefinitely if acceptance stays unwritable. Normal interactive guards start in `pending`.
- If a complete storage outage hides the journal id throughout an emergency extension, the same process may restore once more when storage returns.

## Amendment, 2026-12-28, fifth: verified test layout

After verifying a test, fill in only missing output preferences, including rotation, in the pending target under the lock.
Keep the original identities, requested layout, deadline and rollback snapshot. Both guards check this same target before
and after saving. A refresh rate within tolerance of the request is accepted even if it differs from the submitted reading
by more than that tolerance. Commit the actual read-back.

If the write fails, roll back immediately and report the storage failure.
If rollback and extension also fail, the recovery error takes precedence as usual.

## Amendment: identity first reported on activation

For a confirmation test only, the fifth amendment has one exception. An output that was off and had
neither a hardware ID nor a device path may first report its model when activated. At initial verification
only, require the original adapter and target key and agreement with every known matching field. Fill in
the hardware ID and any missing technology or adapter path in the pending target. A connector instance
was already required to identify this output. A newly reported device path remains optional.

Fill in preferences and learn identities on a copy. If a model is learned, the copy must have a valid
layout even with outputs that have since disappeared, resolve uniquely and match the verified layout.
Otherwise fail verification and start rollback immediately with the original journal target. Never offer
Keep with the incomplete identity, because an inactive twin could take its place. Without a newly learned
model, the existing preference update is unchanged.

Both guards still require a strict match for Keep, even if keys change. A different reported
model on the same connection fails that check. The journal format, rollback snapshot and restart rules
are unchanged. No key is stored. A start never learns from or accepts an abandoned pending test.

A replacement before the first model reading cannot be detected from fields that were unknown.
A same-model replacement that agrees on all required fields is also indistinguishable.
