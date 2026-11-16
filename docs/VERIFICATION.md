# CSM 0.4.0 verification — 2026-11-16

Automated source tests: 277 passed, zero failed. Clippy with warnings denied
and formatting checks passed. The Windows x64 MSVC runtime uses a static CRT;
PE imports are checked for standalone deployment.

The package verifier exercises the extracted executable with isolated Unicode
and space-containing Windows paths: dry-run, install, backups, status,
idempotence, eighteen MCP tools, separate-process messaging, retries,
acknowledgment, native background-hook signaling, worker lifecycle, disable,
and uninstall preserving unrelated settings and saved data. The extracted-package
checks pass. See the external VERIFICATION.json shipped beside the archives for
the exact assertion count and hashes; lifecycle polling can vary that count.

## What 0.4.0 adds

**Claude Code, live.** On development builds between 2026-10-25 and 2026-11-16,
CSM recorded giving these notices to live Claude Code sessions:

| Notice | Times given | Since |
|---|---|---|
| Collision warning before an edit | 83, of which 30 between sibling subagents of one session | 2026-10-25 |
| Warning about a claimed file | 9 | 2026-10-25 |
| Related earlier requests | 210 | 2026-11-07 |
| Claim check at the end of a turn | 2 | 2026-11-07 |
| Saved memories on a request or before an edit | 46 | 2026-11-14 |

A notice recorded as given establishes that CSM produced it for that session at
that moment. It does not establish what the model did with it. Briefings that
open with the project card, and briefings that describe a resumed session's own
work, were read in live sessions. The save nudge has not fired in a live
session; it has run in tests and through the installed hooks with replayed
input.

**Model stamps.** Of 5,429 events recorded by main Claude Code agents since
stamping was installed, 5,387 carry a model (99.2%); the rest are the first one
or two events of a session, before a reply exists to read the model from. A
model switched mid-session was recorded from the switch on. A subagent run on a
different model from its session was recorded with its own. A checkpoint saved
through the MCP tool by a session that had not connected was recorded with that
session's model. Short-lived helper agents the host starts on its own leave no
transcript, and their records carry no model.

**Memory recall, replayed.** Against a copy of a real project's database, the
first version of recall matched 118 of 557 typed requests, many of them wrongly.
The released matching rules match 37, most of them relevant on reading; that
judgement is one reader's, not a measured rate. 16 of the 78 project files
edited in that journal have memories that name them.

**Idle wake hooks left behind.** On 2026-11-14 four Claude wake hooks were found
waiting behind sessions that had closed, each holding its watcher lease, because
on Windows the shell that starts a hook outlives the host. The fix is covered by
a test that reproduces the two-shell arrangement and fails without it. A host
restart after installing it left none, but that restart also ended the hooks
from the older build, so the test is the evidence here.

**Codex.** One live Codex CLI session (codex-cli 0.147.0) was run on 2026-11-16
in a scratch project with a project card and two saved memories. The hooks ran
at session start, on the request and at session end; all three records carry
Codex's model; and CSM produced the briefing with the project card and a
memory-recall notice for the request. The session's model turn then failed at
the account's usage limit, before any reply. So it is not established that the
model received either notice, and nothing that follows a model turn ran: the
pre-edit warnings and memories, the claim check and the save nudge. A resumed
or compacted Codex session was not tried on this build.

These were instead run through the installed hooks with Codex-shaped input, on a
copy of the database: the briefing for a real earlier Codex session as a
compaction, the project card in a new session, memory recall on a request and
before an `apply_patch`, the save nudge, and no nudge after a save made from
the shell. All gave the expected output. That exercises CSM's side only. Subagent
hooks are registered for Claude Code, not for Codex.

## Carried over from 0.3.0

The live checks below were made on 0.3 builds and were not repeated for 0.4.0.
The named-pipe contract suite was run again against the 0.4.0 runtime, and its
five cases passed.

The Codex named-pipe contract suite covers idle acceptance, busy deferral,
missing tools, oversized frames, and lost send receipts. The fake host never
invokes a model. A real read-only Codex Desktop probe deferred this active
chat without submitting a message.

Core capture, automatic briefings, and MCP retrieval have been observed on
Codex Desktop and Claude Code desktop. This does not establish every host
version. A Claude desktop chat was confirmed idle with an armed watcher on the
development 0.3 build.
A real message triggered its native background hook; the recipient read it,
explicitly acknowledged it, and replied that no new human prompt was involved.
The earlier isolated CLI fixture failed authentication; that failure is retained
separately. A later real Claude-to-Codex test also passed: a message to this idle
Codex chat triggered the native app wake, and this same chat read and explicitly
acknowledged it without a new human prompt. An earlier synthetic self-test timed
out with an uncertain receipt and is retained as unsuccessful. It was not
replayed automatically. One successful wake does not establish reliability
across host versions or recovery from every app delay.

Idle wake is experimental, off by default, and version-dependent. Windows 11
x64 is the tested operating system. Other Windows setups, ARM64, macOS,
Linux and marketplace acceptance are not covered. The package verifier does not
publish or contact GitHub; the separate upload check verifies hosted asset
hashes and public downloads. No private database or user settings are included
in the archives.

Runtime SHA-256: `58570a8f1534f0b089db5079426d4fdfa3704c894a28eb7bccb0bca16226a2e7`.
