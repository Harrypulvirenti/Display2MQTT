# ADR 0006 · Keep the transition mutex alive during timed tests

Accepted. Keep the existing per-user global names, owner checks and
access lists for the transition mutex, watchdog slot and daemon stop event.

**Why keep the names?** A [private namespace](https://learn.microsoft.com/en-us/windows/win32/sync/object-namespaces)
with a user SID boundary restricts creation. It also needs access controls on the
namespace itself. An older executable would still acquire the global mutex while
a new one owned a separate private mutex. Requiring both would keep the global
name as a point of refusal. Never switch to a different lock on error.

**During a timed test**, the parent and watchdog each keep a verified handle to the
same [named mutex](https://learn.microsoft.com/en-us/windows/win32/api/synchapi/nf-synchapi-createmutexexw)
alongside their slot event. Both handles are in place before the readiness handshake
finishes. Neither handle requests ownership. Only the normal transition guard waits
on the mutex, so emergency extension can still take it and retire the test under
[ADR 0002](0002-recovery.md). Closing the slot drops its handles, including on
early returns. Windows closes a terminated process's handles. Either survivor keeps
the name reserved between transitions until it leaves the test.

**Remaining limit.** Another Windows account can still create a global name first
and cause a refusal before a start. An unexpected owner or access list remains a
reason to refuse. Once both processes have exited, the next start has the same
exposure. Older copies alone do not keep the mutex alive during the countdown.
