# CSM 0.4.0 verification — 2026-11-28

Automated source tests: 278 passed, zero failed. Clippy with warnings denied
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

**Claude Code, live.** On development builds between 2026-10-25 and 2026-11-21,
CSM recorded giving these notices to live Claude Code sessions:

| Notice | Times given | Since |
|---|---|---|
| Collision warning before an edit | 109, of which 30 between sibling subagents of one session | 2026-10-25 |
| Warning about a claimed file | 15 | 2026-10-25 |
| Related earlier requests | 295 | 2026-11-07 |
| Claim check at the end of a turn | 4 | 2026-11-07 |
| Saved memories on a request or before an edit | 153 | 2026-11-14 |
| Save nudge at the end of a turn | 5 | 2026-11-19 |

A notice recorded as given establishes that CSM produced it for that session at
that moment. It does not establish what the model did with it, with one
exception that the journal shows: each of the five save nudges was followed
within five minutes by a save from the same session. Briefings that open with
the project card, and briefings that describe a resumed session's own work, were
read in live sessions.

**Model stamps.** Of 6,735 events recorded by main Claude Code agents since
stamping was installed, 6,677 carry a model (99.1%); the rest are the first one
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

**Codex, live.** A Codex CLI session of four turns (codex-cli 0.147.0) was run on
2026-11-21 in a scratch project with a project card and three saved memories.
It ran on the development build installed at the time (built 2026-11-16,
reporting 0.4.0-dev), not on the packaged runtime. The model was asked in each
turn to quote, word for word, the notices it had received, so that receipt would
not rest on CSM's own records.

| Part | CSM recorded giving it | The model quoted it |
|---|---|---|
| Briefing that opens with the project card | yes | yes |
| Related earlier requests | yes | yes |
| Saved memory matching the request | yes | yes |
| Saved memory naming the file, before an `apply_patch` | yes | yes |
| Briefing about its own session, after a resume | yes | yes |
| Save nudge after its fourth request | yes | acted on, see below |

After the fourth request's reply the save nudge sent the session back. It then
called `csm_save` and `csm_checkpoint` through the MCP server and ended with a
line saying what it had saved. CSM noted both saves, so Codex's tool names are
recognised. The saved fact, the checkpoint and all the session's journal
records carry Codex's model.

In the first turn the edit itself failed, because the check had passed Codex a
stricter sandbox setting than the account's own and Codex could not start its
Windows sandbox helper. The notice before that edit was still given and quoted.
The edits in the second and third turns were made with the account's normal
settings and went through. An earlier attempt on 2026-11-16 ended at the
account's usage limit before any reply.

**Codex, live, two sessions on the same files.** On 2026-11-28 two Codex CLI
sessions (codex-cli 0.147.0) were run in one scratch project, first on that
development build and then again with the 0.4.0 build of that day installed
(SHA-256 `58570a8f1534f0b089db5079426d4fdfa3704c894a28eb7bccb0bca16226a2e7`).
The packaged runtime is that build plus the one change described at the end of
the Codex Desktop part below. In each run the first session connected and
claimed a file through the MCP server, edited a second file and then waited; the
second session edited both files while the first was still running. A standing
decision was added to the project's board while the first session waited. Both
sessions were asked to quote, word for word, what they received.

| Part | CSM recorded giving it | The model quoted it |
|---|---|---|
| Standing decisions in the briefing | yes | yes, both sessions |
| A decision added while the session was running, with its next tool call | yes | yes |
| Collision warning before an `apply_patch` | yes | yes |
| Warning about a claimed file before an `apply_patch` | yes | yes |
| Claim check at the end of the turn | yes | yes |

Both runs gave the same results. After the claim check the second session added
a closing note saying it had run nothing after its last edit. The first
session's claim was released when that session ended, and both sessions' records
carry Codex's model. Seven hook inputs (a session start, a request, two edits
with the hook before and after each, and the end of a turn) were also given to
both builds on copies of one database, and the two printed the same text.

Two limits showed. CSM names a session by the first eight characters of its id,
and Codex ids begin with the time, so the two sessions of each run were named
alike; the full id is in the same notice. And the first session, editing its
file again after the second had ended, got no warning about the second's edit:
only sessions that are still running are reported.

**Codex Desktop, live.** The same day the script was run in one new thread of
Codex Desktop (its bundled Codex 0.171.0-alpha.13.2) with that same build
installed. The other session was a running Claude Code session that had edited
one of the two files and held a claim on the other. A standing decision was
added to the board while the thread waited.

| Part | CSM recorded giving it | The model quoted it |
|---|---|---|
| Standing decisions in the briefing | yes | yes |
| Collision warning naming the Claude Code session, before an `apply_patch` | yes | yes |
| Warning about the file the Claude Code session had claimed | yes | yes |
| A decision added while the thread was running | yes | yes, with its next edit |
| Claim check at the end of the turn | yes | yes |

The thread connected and claimed a file of its own through the MCP server, which
reported version 0.4.0, and its records carry Codex's model. The transcript
Codex Desktop keeps shows each notice arriving as a message of its own at the
time CSM recorded giving it.

One difference from the CLI showed. In Codex Desktop a command that ran for 30
seconds came back to the model without an exit code, and no hook reached CSM for
it. That happened four times. The added decision therefore reached the thread
108 seconds after it was made, with the next edit, where the CLI session had it
after its first command. And in a later turn, where a 30-second command ran
after the last edit, the claim check still said that nothing had run. A command
that finished at once in the same thread was recorded, and the claim check then
let the reply through.

Codex reports a command's end only once it has exited, and one still running
when it is handed back is reported later only if the model polls it. After that
run CSM was changed to register its Codex pre-tool hook for commands as well as
edits and to record a command when it starts, replacing that record with the
command's end if the end is reported. The test suite covers this, and the same
turn replayed through the packaged runtime on a copy of the database recorded
the 40-second command at its start and let the reply through. It has not been
seen in a live Codex session. The one attempt ended at the account's usage limit
before the command returned, and in it Codex did not run the changed hook at
all: Codex skips a hook whose definition changed until the user trusts it again.

Not seen in a live Codex session: a compaction. The briefing for a real earlier
Codex session, as a compaction, was run through the installed hooks on a copy of
the database and gave the expected output. Subagent hooks are registered for
Claude Code, not for Codex.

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

Runtime SHA-256: `fe9f619511332d0d16ce852966f56cbfcb5dfb5e35e537c83a0619c1f360f00a`.
