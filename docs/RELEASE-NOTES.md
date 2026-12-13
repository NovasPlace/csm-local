# CSM Local 0.5.0 — 2026-12-12

Agents can keep pictures as memories, sessions working side by side keep a
checkpoint each, and the decision board separates standing rules from answers.
A project can say what shows a change really works there, and a reported
result is held against that recipe. A session is offered a failure it fixed as
a lesson, is asked about a saved memory once the file it names is gone or much
changed, and can be told to keep going while its checkpoints list next steps.
The runtime exposes twenty-one MCP tools. Messaging and idle wake remain
separate opt-ins; keeping a session going needs `setup --messaging`.

- **Saved pictures.** `csm_save_visual` keeps a PNG or JPEG file as a project
  memory under a name, with a caption and optional notes and tags. `csm_visual`
  returns it as an image, with its caption, notes and stored file path in text
  for hosts that drop images. Saving under the same name stores a new version and
  keeps the earlier ones. `csm_brief` lists the current pictures and returns up to
  two as images (`images`, 0 to 2); briefings delivered by hooks name them in
  text only. `csm_search` finds them and `csm_checkpoint` can name up to three
  (`visuals`). On the command line: `csm visual save`, `show` and `list`.
- **Nothing is captured automatically.** A picture is stored only when
  `csm_save_visual` or `csm visual save` is called with its file.
- **Storage.** The copy is at most 1,568 pixels on its longest side and 1 MB,
  without Exif, XMP or IPTC metadata, in a `csm-visuals` folder beside the
  database. `delete` and `forget` remove the files; `export` lists the picture
  records, not the image data.

- **A checkpoint per session.** A checkpoint records the session that wrote it:
  the MCP server stamps a connected session's, and the session's hook stamps one
  it sees made through `csm_checkpoint` or `csm checkpoint`. The briefing shows
  the last checkpoint with its session, and beside it the newest checkpoint of up
  to two other sessions that were working at the same time, each with that
  session's last request. Before, sessions working side by side overwrote each
  other's handoff. Decisions recorded through the MCP server or the command line
  name the session that recorded them too.
- **A pinned board.** `csm_decide` takes `pinned`: a pinned decision is a
  standing rule, listed first in briefings and `csm_decisions`, and one already
  on the board is pinned or unpinned by giving its text. `withdraw` takes a list
  of up to 50 ids, so several decisions can be merged into one; a replacement
  keeps their pin. On the command line: `csm decide --pin`, `--unpin` and a
  repeatable `--withdraw`.
- **Decisions come up with the work.** A briefing names eight decisions, pinned
  first and then the newest. The rest come up like saved memories: up to three
  that match a request the user types, and those that name a file an agent is
  about to edit, once per session. `CSM_RECALL=0` turns this off with the rest
  of recall.
- **Board nudge.** When a board holds more than 30 decisions and none is pinned,
  or more than eight are pinned, a session is sent back once at the end of a
  turn to offer the user to tidy it, at most once a week per project.
  `CSM_BOARD_NUDGE=0` turns it off.
- **Keeping a session going.** A session the user tells to keep going calls
  `csm_continue` (after `csm_connect`). Each time it then stops with a new
  checkpoint that lists next steps, its Stop hook sends it back to carry on, 10
  times unless told otherwise and at most 30. The run ends when a checkpoint
  lists none, at a stop without a new checkpoint or with the same steps, at the
  user's next message or the end of the session, or with `off`; a session gets
  one run per message from the user. `csm continue` lists runs and
  `csm continue --off` ends them. `CSM_CONTINUE=0` turns it off.

- **Verify recipe.** `csm_save` with kind `verify` keeps one recipe per
  project, at most 600 bytes: what shows a change really works there, a step
  to a line. A step written `run: cargo test` names a command CSM can look for
  in the journal; any other line, such as "Load level 2 and walk to the exit",
  is a step only the agent can vouch for. Saving a new recipe replaces the
  last, and one with a `run:` step that names no command, or several, is
  refused. Every briefing shows the recipe after the project card and keeps it
  when room is short. On the command line: `csm save --kind verify`.
- **Claim check against the recipe.** Where a project has a recipe, the claim
  check no longer takes any command for an answer. A reply that reports a
  result after a code change is sent back when a `run:` command has not run
  since the last change, when it failed the last time it ran, or when the
  reply does not speak to a step CSM cannot see. A command counts when one
  command on its line has the step's words in order, letter case, quotes and
  slash direction aside: `run: cargo test` is met by `cd app && cargo test -q`,
  and not by `cargo build && npm test`. A reply speaks to a step when it has
  most of the step's words, whether it says the step was done or not. A reply
  that says what it did not check is let through, and a project without a
  recipe is checked, as before.
- **Whole command lines.** The journal keeps the first 200 bytes of a command
  line, which a line that runs every check at once outgrows. So the hooks hold
  the whole line against the recipe when they record a command, at its end or,
  under Codex, at its start, and the journal keeps the recipe commands the
  line showed in a new `events` column, `shows`: the recipe's own words, never
  more of the line. A line that failed counts as a failed run of every recipe
  command on it. A command recorded before the recipe named a step is checked
  by the first 200 bytes of its line.
- **Lesson offer.** When a command of the session's failed, code changed, and
  the same command then passed, the agent is sent back once, at the end of the
  turn, with the command, the end of what it failed with and the files
  changed. It saves what was wrong as a lesson, or says it was a slip; CSM
  saves nothing itself. Two runs are of the same command when their lines are
  run for the same thing, a `cd`, an `echo`, a variable or a redirection
  aside, or show the same command of the verify recipe. Only the main agent's
  runs count, and only the main agent is asked. A session that saved anything
  after the failure is not asked, an episode is offered once, and a change to
  prose or to a scratchpad file is not a change to code. The offer waits for a
  turn the claim check lets through and comes before the save nudge.
  `CSM_LESSON_OFFER=0` turns it off.
- **Stale marks.** Where a briefing or recall shows a saved memory that names
  a file, it adds a few words when the file is gone, or has changed 20 times
  or in three sessions since the memory was saved: `(parser.rs changed 23
  times in 3 sessions since)`, `(tools/old.py is gone)`. Only files the
  journal has seen changed inside the project count, and the counts are what
  the journal still holds: 90 days and 5,000 events a project. A file is
  called gone only when the memory writes its path in the project out in full
  and the file is in none of the project's working trees. A project card, a
  verify recipe and a saved picture are marked only for a file that is gone.
- **Memory check.** At the end of a turn in which a session changed a file a
  memory is marked for, the main agent is sent back once with the memory
  quoted. It says the memory still holds, or saves what is true now and
  deletes it; CSM deletes and rewrites nothing itself. A memory is offered at
  most once a week in a project, and its changes then count from the offer, so
  one left as it is loses its mark until the file has changed many times
  again. The check comes after the lesson offer and before the save nudge.
  `CSM_MEMORY_CHECK=0` turns it off; the marks stay.
- **Setup compares hooks files by value.** `csm setup` compared the hooks file
  it would write with the one on disk as text. Where a host had saved
  `settings.json` its own way, with another key order or spacing, every dry
  run reported hooks to add and a real run rewrote a file whose value was
  already right. Setup now plans an edit to Claude Code's `settings.json` or
  Codex's `hooks.json` only when the parsed value differs; the order of a list
  still counts.
- **Codex commands at their start.** Codex reports a command's end only once
  it has exited, so one still running when Codex handed it back to its model
  went unrecorded, and the claim check then said that nothing had run. The
  pre-edit hook for Codex now runs before a command as well and records it
  when it starts; the command's end takes that record's place if it is
  reported.

The pictures' table, the runs' table, the decisions' `pinned` column and the
journal's `shows` column are added when a database is opened and the schema
version stays at 3, so a 0.4.0 process still running keeps working: it sees a
picture as a memory of kind `visual`, a verify recipe as a memory of kind
`verify`, and a pinned decision as an ordinary one. Its hooks send no session
back to keep going, hold no result against a recipe and make no lesson offer or
memory check, and a command it records shows only what the first 200 bytes of
its line do. A picture it deletes leaves its files on disk until `csm forget`
from a newer build. Restart hosts to load the three new tools, the new
`csm_decide` options and the `verify` kind of `csm_save`. Setup registers the
same hooks as 0.4.0 with one change: under Codex the pre-edit hook now also
runs before a command. Codex skips a hook whose definition changed until you
trust it again. Run `setup --dry-run` to see the change first.

See [verification](VERIFICATION.md) for what has been checked and what has not
been seen live. **Idle wake remains experimental.** No public release or
marketplace submission is performed by packaging.

# CSM Local 0.4.0 — 2026-11-28

Sessions now learn what they need without being asked to search for it, and
sessions and subagents working in the same project are told about each other's
edits, claims and the user's standing decisions. The runtime exposes eighteen MCP
tools. Nothing here needs messaging; messaging and idle wake remain separate
opt-ins.

- **Working in parallel.** A warning before an agent edits a file that another
  running session edited in the last 30 minutes. Advisory file claims
  (`csm_claim`, `csm_release`) for 1 to 240 minutes. Briefings list edits to a
  project's files made by sessions started in other folders, and `csm link` /
  `csm unlink` count a folder's sessions as another project's.
- **Standing decisions.** `csm_decide` and `csm_decisions` keep a project board.
  Every briefing lists it, and running sessions hear of a new or withdrawn
  decision once.
- **Subagents (Claude Code).** A subagent is shown the decision board on its first
  hooked tool call, is warned about a sibling subagent's recent edit, holds file
  claims of its own that pause when it stops, and is recorded with its own model.
  `csm setup` registers the SubagentStart and SubagentStop hooks.
- **Earlier requests and reported results.** A typed request brings up to three
  related earlier requests from other sessions, with the reply each got and what
  the user said next. Briefings list results the user said were not so. A reply
  that reports a result after an unrun code change is sent back once to say what
  was verified.
- **Saved memories without a search.** Memories that match a typed request, and
  memories that name a file about to be edited, are shown to the agent, each once
  per session and again after a compaction. A project card, one memory of kind
  `card`, opens every briefing. A session that has taken four requests and
  changed code without saving anything is sent back once to save.
- **Briefings.** After a compaction or a resume a session is briefed on its own
  work in place of the previous session's. A checkpoint summary may be 1,500
  bytes and a goal 500; longer input is refused, not cut.
- **Model stamps.** Journal events, memories, decisions, file claims and peers
  carry the model that wrote them, read again at each hook event.
- **Idle wake.** A waiting Claude wake hook stops once its host has gone,
  including on Windows where the shell that started it outlives the host. Before
  this, one hook per closed session kept its watcher lease.

`CSM_RECALL=0`, `CSM_CLAIM_CHECK=0` and `CSM_SAVE_NUDGE=0` turn off recall, the
claim check and the save nudge. Requests and replies are kept for 90 days and no
longer count toward the 5,000-event cap.

New tables and columns are added when an existing database is opened. The core
memory and journal schema stays at version 3, so a 0.3.0 process still running
keeps working on the same database; it records no model and ignores what it does
not know. Restart hosts to load the new tools. Setup adds a pre-edit hook for
each host and, for Claude Code, the SubagentStart and SubagentStop hooks. Run
`setup --dry-run` to see them first; a host may ask you to approve them.

See [verification](VERIFICATION.md) for what ran live and what did not.
**Idle wake remains experimental.** No public release or marketplace submission
is performed by packaging.

# CSM Local 0.3.0 — 2026-10-18

Adds opt-in idle inbox wake adapters and packages the 0.2 messaging work together
with the packaging corrections from commit 2412114. The runtime now exposes
fourteen MCP tools. Messaging and idle wake are separate opt-ins; default
installation continues to provide project memory and automatic briefings.

- Durable addressed inboxes, explicit acknowledgments, reply references, sender
  retry IDs, expiry, project routing, redaction, and bounded waiting.
- Claude background `asyncRewake` Stop hook and a local Codex Desktop worker.
  Active, ended, acknowledged, expired, or already accepted notifications are
  suppressed. Ambiguous sends are not automatically repeated.
- Configuration backups, preservation of unrelated settings, Unicode paths,
  UTF-8 PowerShell instructions, text-only skill ZIP, source ZIP, standalone
  Windows x64 runtime ZIP, dependency notices, and checksums.

**Idle wake remains experimental.** Automated adapter tests are distinct from
live model acceptance. See [verification](VERIFICATION.md),
[messaging](LIVE-MESSAGING.md), and [idle wake](IDLE-WAKE.md).
Memory/journal schema version 3 and mailbox schema version 1 remain compatible
with already running 0.1.3 and 0.2 processes. Restart hosts to load new tools.
No public release or marketplace submission is performed by packaging.

# CSM Local 0.2.0 — 2026-10-18

Introduced local session messaging, installed and tested in the development
workspace. This work is included in the 0.3.0 package.

# CSM Local 0.1.3 — 2026-10-14

This Windows x64 release adds installation and hook command support for paths
containing spaces, including custom database locations. Existing simple-path
commands remain stable. Shell metacharacters not safely handled by the command
formats are still rejected.

The release adds a text-only Agensi skill package, an offline Windows runtime
archive, installation/privacy/recovery documentation, MIT license text,
third-party notices, and SHA-256 manifests. The runtime is unsigned.

The preceding 0.1.2 release fixed Claude configuration backups before CLI MCP
registration/removal, preserved colliding snapshots and surfaced recovery paths
on failure. The 0.1.1 release filtered app-generated suggestion sessions from
briefings while keeping raw journal data.

Validation of the final archives is recorded in the separately supplied
`VERIFICATION.md`. Live use on 2026-10-18 confirmed hook capture, MCP retrieval
and the fresh-session briefing on both Codex Desktop and Claude Code desktop. Marketplace review,
runtime distribution approval, publication and sales have not occurred.
