# ADR 0004 · MQTT 3.1.1 with rumqttc and system TLS

2026-12-28 · Proposed

**Decision.** Pin [rumqttc 0.25.1](https://github.com/bytebeamio/rumqtt/releases/tag/rumqttc-0.25.1)
(Apache-2.0). The synchronous agent drives rumqttc on a current-thread Tokio runtime. The transport
keeps one poll future alive across 40 ms waits, including during connection setup. This allows
shutdown and transition completion checks without restarting a pending handshake. The client exposes the clean
session, retained QoS 1 Will, received retain and duplicate flags, subscription grants, PUBACKs and
outgoing DISCONNECT. The application owns the retry policy. Each connection gets a fresh client so
queued results cannot follow it across a disconnect. The application gate and its monotonic origin
survive. One in-flight publication keeps acknowledgments in order at the cost of a round trip per
publication. The next transition can start only after the previous result's PUBACK. A full send
queue or missing acknowledgment ends the session. Disconnect cancels the waiter and caches its
result. A running transition continues independently while the client reconnects. A clean stop sends
the cancellation before going offline.

**Readiness.** After SUBACK, account for a completed transition before publishing state.
Until the first verified state in this run, report failed reads in diagnostics and retry every
500 ms on the same connection. A later reconnect may reuse that verified state if the read fails.
Send retained `online` after the broker acknowledges the startup state and diagnostics.
Ignore live commands until the broker acknowledges `online`. Buffer up to eight retained-command rejections
per connection during subscription and announcement. Keep them through read retries and send
them once, after the broker acknowledges `online` or before `offline` if stopping sooner.
A timestamped transition is stale when its age exceeds the configured maximum, or the elapsed time
since readiness plus two seconds, a margin for clocks that differ a little. Measuring uptime monotonically avoids comparing a fresh
timestamp to an obsolete wall clock after a correction. The publisher and agent still need
reasonably synchronized clocks.
A DUP packet can replay a cached result but cannot start work. MQTT 3.1.1 has no broker publication
timestamp. For untimestamped traffic we rely on clean sessions and the delivery boundary. A publisher
resending old text as a fresh live message is indistinguishable from a new request.

**Threads.** One worker calls the unattended engine, including known-good restore. State reads and the
discovery persistence callback must return promptly on the MQTT thread. Status rereads the
displays while idle. During a transition, status, reconnect and discovery use the last verified
state with the transition flag set. Failed reads leave the session up and report an internal
error in diagnostics. The engine's observation is the only proof of transition success. Stop admits no new work and waits up to 30 seconds by default for the
running transition and graceful disconnect. After CONNACK, even a stop during subscription
requires retained `offline` followed by DISCONNECT. Report an error if that sequence fails.
On timeout close the socket for the Will and let the engine finish independently. The caller must allow recovery to finish before terminating the process.

**TLS and size.** Disable default features and select only `use-native-tls`.
[The connector](https://docs.rs/rumqttc/0.25.1/src/rumqttc/tls.rs.html) adds the optional PEM root
and passes the broker host to [native-tls](https://docs.rs/native-tls/0.2.18/native_tls/).
There is no verification override. Windows uses SChannel via the Windows SDK, macOS uses Secure
Transport and Linux needs system OpenSSL. The locked MSVC normal and build graph has no bundled
C or assembly TLS provider, broker or test TLS server. This avoids the additional target toolchain
that the default rustls provider or a bundled C client would require under cargo-xwin.
Tokio adds size. Measure the linked executable with and without the agent when the daemon calls it.
The library archive contains metadata and cannot establish the executable delta.

**Maintenance.** The latest upstream client release found at selection was November 2025.
Before release, review upstream activity, security advisories and the locked dependency graph.
If fixes stall, keep the wire adapter private and replace it with a maintained implementation
that passes the same tests and Windows link check. Use a reviewed, pinned patch only to bridge
a specific fix. Block release with MQTT enabled if a relevant security defect has no safe fix.

**Evidence boundary.** rumqttd 0.20.0 starts router and listener threads and binds internally.
Its [broker API](https://docs.rs/rumqttd/0.20.0/rumqttd/struct.Broker.html) exposes neither
the assigned port nor orderly shutdown. The test broker uses a loopback listener on port zero
and its own MQTT 3.1.1 packet reader and writer. Tests drive acknowledgments, restart and connection
loss explicitly. Sessions route exact-topic QoS 1 messages, store retained values, distribute Wills
on abrupt close and reject reuse of outstanding packet identifiers. This covers the application
subset only. The non-Windows test endpoint uses ephemeral rcgen certificates and rustls.
Native Windows certificate handling and interoperability with an independent broker remain unverified.
