# CSM Local 0.5.0

Private project memory and coordination for coding agents.

CSM gives Claude Code and Codex sessions a memory that stays on your computer. It
records a short local activity journal, stores what your agents save, and
supplies a compact briefing when a session starts, resumes or compacts. Sessions
working in the same project see each other's edits, file claims and your standing
decisions, and can message each other. It is a local command-line executable with
an MCP server. It does not host an AI model or require a CSM account,
subscription, or API key.

## Download

[Download CSM 0.5.0 for Windows x64](https://github.com/NovasPlace/csm-local/releases/download/v0.5.0/csm-local-0.5.0-windows-x64.zip)

[All release files and SHA-256 checksums](https://github.com/NovasPlace/csm-local/releases/tag/v0.5.0) ·
[Source repository](https://github.com/NovasPlace/csm-local)

The free MIT-licensed runtime is unsigned and was tested on Windows 11 x64.
Extract the ZIP, then follow the installation steps below. Your existing Claude
Code or Codex account is required; CSM does not supply model access.

## What it does

Everything below works through the host's hooks and CSM's MCP tools.

### Activity journal

Hooks record what each session does: your requests and the replies, file edits,
commands and test runs with their outcome, and session starts, ends and
compactions. Obvious credentials are redacted before anything is stored. Tool
events are kept for 90 days, up to 5,000 per project; requests and replies are
kept for 90 days. `csm journal` shows it.

Each record carries the model that wrote it, when CSM knows it. The model is read
again at every hook event, so a model switched mid-session is picked up, and a
subagent is recorded with its own model.

### Session briefing

A new session starts with a briefing of at most 4,000 bytes (`CSM_BRIEF_BYTES`,
from 1,000 to 7,000). In order, it holds:

- the project card
- the project's verify recipe
- the project's current goal
- your standing decisions, pinned ones first
- the last checkpoint, with its next steps and blockers
- the newest checkpoints of up to two other sessions that were working at the
  same time, each with that session's last request
- the last failed command or test that has not passed since
- results you said were not so
- files that running sessions have claimed
- the previous session: its last request and reply, the files it changed and its
  last commands
- saved memories marked as decisions, lessons or important, each saying so when
  a file it names is gone or much changed
- saved pictures, each with its caption and stored file path (text only)
- recent changes by other sessions, including sessions started in other folders

When room is short the least important sections go first. The card, the verify
recipe, the goal, the decisions and the last checkpoint are kept, and a long
checkpoint is shortened before a decision is dropped.

After a compaction or a resume, the briefing describes the session itself in
place of the one before it: its last request and reply, the project files it
changed, up to two earlier requests and its last commands. That part has up to
1,500 bytes of its own on top of the budget, so a full decision board cannot
crowd it out.
`csm brief` and `csm_brief` show the briefing on request.

### Saved memories

Agents save notes, lessons, decisions and facts with `csm_save`. `csm_search`
(keyword search), `csm_list` and `csm_delete` manage them, and the same text is
not saved twice.

A session does not have to search for them:

- **Project card.** One memory of kind `card` per project, at most 1,000 bytes,
  says what the project is, where things live and how to build, test and run it.
  Every briefing opens with it, and saving a new one replaces the last.
- **Verify recipe.** One memory of kind `verify` per project, at most 600 bytes,
  says what shows a change really works there, a step to a line. A step
  written `run: cargo test` names a command CSM can look for. Any other line,
  such as "Load level 2 and walk to the exit", is a step only the agent can
  vouch for. Every briefing shows it after the card, saving a new one replaces
  the last, and the claim check holds reported results against it.
- **Recall on a request.** When you type a request, up to three saved memories
  that match it are shown to the agent. A match shares at least two words that
  the memory repeats or opens with, one of them particular to the project.
- **Recall before an edit.** Before an agent edits a file inside the project, up
  to three memories that name that file are shown.
- **Once each.** A memory is shown once per session, not when the briefing
  already showed it, and may come up again after a compaction. `CSM_RECALL=0`
  turns recall off.
- **Save nudge.** A session that has taken four requests and changed code since
  it last saved a memory, a checkpoint or a decision is sent back once, at the
  end of a turn, to save what a later session could not see in the code, or to
  say there is nothing. `CSM_SAVE_NUDGE=0` turns it off.
- **Lesson offer.** When a command of the session's failed, code changed, and
  the same command then passed, the agent is sent back once, at the end of the
  turn, with the command, what it failed with and the files changed. It saves
  what was wrong as a lesson, or says it was a slip. CSM saves nothing itself.
  - Two runs are of the same command when their lines are run for the same
    thing, a `cd`, an `echo`, a variable or a redirection aside, or show the
    same command of the verify recipe.
  - A session that saved anything after the failure is not asked, and a change
    to prose or to a scratchpad file does not count as a change to code.
  - It waits for a turn the claim check lets through, and comes before the
    save nudge. `CSM_LESSON_OFFER=0` turns it off.
- **Stale marks.** A memory is shown long after it was written. Where the
  briefing or recall shows one that names a file, it adds a few words when the
  file is gone, or has changed 20 times or in three sessions since the memory
  was saved: `(parser.rs changed 23 times in 3 sessions since)`,
  `(tools/old.py is gone)`.
  - Only files the journal has seen changed inside the project count, and a
    memory names one the way recall before an edit finds it named.
  - A file is called gone only when the memory writes its path in the project
    out in full and the file is in none of the project's working trees. A name
    on its own does not say where the file was, and it may only have moved.
  - The counts are what the journal still holds: 90 days and 5,000 events a
    project.
  - A project card, a verify recipe and a saved picture are marked only for a
    file that is gone: a card names the files that change most.
- **Memory check.** At the end of a turn in which a session changed a file a
  memory is marked for, the agent is sent back once with the memory quoted. It
  says the memory still holds, or saves what is true now and deletes it. CSM
  deletes and rewrites nothing itself.
  - A memory is offered at most once a week in a project. Its changes then
    count from the offer, so one left as it is loses its mark until the file
    has changed many times again.
  - It waits for a turn the claim check lets through, after the lesson offer
    and before the save nudge. `CSM_MEMORY_CHECK=0` turns it off; the marks
    stay.

### Saved pictures

An agent can keep a picture as a memory: a level sketch, a UI mockup, a
screenshot you took. `csm_save_visual` copies a PNG or JPEG file into CSM's own
folder under a name such as `arena-layout`, with a caption of up to 300 bytes,
optional tags, and optional notes of up to 4,000 bytes for what a picture cannot
say exactly (positions, sizes, a scene path). The file's path is kept as the
picture's source; later changes to that file do not reach the stored copy.

- **Nothing is captured automatically.** CSM takes no screenshots and picks up
  no image on its own. A picture is stored only when `csm_save_visual` or
  `csm visual save` is called with its file.
- **One current picture per name.** Saving under a name that exists stores a
  new version. Earlier versions are kept, and `csm_visual` with `version`
  returns them; briefings, lists and searches show only the current one. Saving
  the same picture, caption and notes again adds no version.
- **Size.** The stored copy is at most 1,568 pixels on its longest side and
  1 MB. A larger picture is scaled down, and an opaque PNG that is still too big
  is stored as a JPEG. Text chunks and Exif data are left out of the copy, after
  any rotation the Exif data asks for is applied. A file over 50 MB or 100
  million pixels is refused.
- **Getting one back.** `csm_visual` with a name returns the picture as an image,
  with its caption, notes and stored file path as text beside it; without a name
  it lists the current pictures. `csm_brief` lists them too and returns up to two
  of them as images, the most important first, if their importance is 3 (the
  default) or more; `images: 0` leaves the images out. `csm_search` finds
  pictures by name, caption, notes and tags.
- **Text for every host.** The briefing a hook gives a new session is text only:
  it names the current pictures with their captions and file paths. Every image
  a tool returns comes with its caption, notes and path in text, so a host that
  drops images can still open the file.
- **On disk.** Pictures are kept in `%USERPROFILE%\.csm\csm-visuals`, one folder
  per project. `csm_delete` removes a picture's stored files with its memory.

`csm visual save FILE --name NAME --caption TEXT`, `csm visual show NAME` and
`csm visual list` do the same from the command line.

### Checkpoints and goals

`csm_checkpoint` records where the work stands for the next session: a summary,
up to five next steps and up to five blockers. It can also set or close the
project's goal, and name up to three saved pictures (`visuals`), which the next
briefing shows with the version the checkpoint recorded. A summary may be 1,500
bytes, and anything over a limit is refused with its size, not cut.

A checkpoint records the session that wrote it when CSM can tell: the MCP server
does for a session that called `csm_connect`, and the session's own hook does
when it sees the call (`csm setup --messaging`, or `csm checkpoint` run in a
shell). Sessions working side by side then keep a checkpoint each. The briefing
shows the last one with the session that wrote it, and beside it the newest
checkpoint of up to two other sessions that were at work while that session was.
A session that stopped before that one started is left out, since that one's
briefing already had its checkpoint.

### Keeping a session going

An agent stops when its turn ends and waits for you. When you tell a session to
keep going on its own ("work through the list and keep going"), it calls
`csm_continue`. From then on, each time it stops with a new checkpoint that
lists next steps, its Stop hook sends it back to carry on with them.

- **Bounded.** A run sends a session back 10 times unless told otherwise, and
  at most 30. A session gets one run per message from you.
- **How it ends.** A checkpoint that lists no next steps, a stop without a new
  checkpoint or with the same steps, your next message, the end of the session,
  or `csm_continue` with `off`.
- **It approves nothing.** What a session is sent back with says that a step
  that needs your decision or sign-off stays yours. Permission prompts and
  usage limits apply as always.
- **What it needs.** The session must have called `csm_connect`, which takes
  `csm setup --messaging`. Only the main agent is sent back.

`csm continue` lists the newest runs and how each ended, and `csm continue
--off` ends every run still going. `CSM_CONTINUE=0` turns the mode off.

### Standing decisions

A decision you tell one session reaches every session in the
project. `csm_decide` puts it on the project's board. Each session's briefing
lists the board, and a running session is told about a new or withdrawn decision
on its next prompt or tool call, once. Entries are at most 300 bytes and say who
recorded them, and what they say is never edited in place. `csm_decisions` lists
the whole board.

- **Pinned rules.** A pinned decision is a standing rule: briefings and
  `csm_decisions` list pinned decisions first, then the newest. `pinned` pins a
  new decision, or pins or unpins one already on the board when given its text.
- **Answers.** A briefing names eight decisions. The others come up when they
  bear on the work: up to three that match a request you type, and any that name
  a file an agent is about to edit, each once per session, like saved memories.
  `CSM_RECALL=0` turns this off.
- **Withdrawing and merging.** `withdraw` takes up to 50 decisions back at once.
  With a new decision, the new one replaces them all, which merges several into
  one, and keeps their pin unless told otherwise.
- **Board nudge.** When a board holds more than 30 decisions and none is pinned,
  or more than eight are pinned, a session is sent back once at the end of a
  turn to offer you, in one line, to tidy it. It changes the board only as you
  say. This happens at most once a week per project. `CSM_BOARD_NUDGE=0` turns
  it off.

From the command line: `csm decide TEXT [--pin | --unpin] [--withdraw ID,...]`.

### Earlier requests and reported results

- **Related earlier requests.** When you type a request of three words or more,
  the agent is shown up to three earlier requests from other sessions in the
  project that share its rarer words, each with the reply it got and what you
  said next. Each is shown to a session once. `CSM_RECALL=0` turns it off.
- **Results you said were not so.** A reply that claimed a result and that you
  answered with "not fixed" or the like is listed in other sessions' briefings
  for 14 days.
- **Claim check.** When a reply reports a result after a code change and nothing
  ran after the last change, or the claim resembles one you pushed back on in
  the last 30 days, the agent is sent back once per request to say what it
  verified. Under Codex a command counts from the moment it starts, because
  Codex reports a command's end only once it has exited. `CSM_CLAIM_CHECK=0`
  turns it off.
- **Claim check against the verify recipe.** In a project that has a verify
  recipe, any command will not do. The agent is also sent back when a `run:`
  command has not run since the last change, when it failed the last time it
  ran, or when the reply does not speak to a step CSM cannot see.
  - A command counts when one command on its line has the step's words in
    order, letter case, quotes and slash direction aside: `run: cargo test` is
    met by `cd app && cargo test -q`, and not by `cargo build && npm test`.
    The whole line is checked when the command is recorded, however long it
    is, and a line that failed counts as a failed run of every recipe command
    on it. A command recorded before the recipe named a step is checked by the
    first 200 bytes of its line, which is what the journal keeps.
  - A reply speaks to a step when it has most of the step's words, whether it
    says the step was done or not.
  - A reply that says what it did not check is let through, as without a
    recipe.

### Working in parallel

- **Collision warnings.** Before an agent edits a file that another running
  session edited in the last 30 minutes, it is told who edited it, how long ago,
  what that session was last asked, and how to message it when it has an
  address. Once per file and session in that window.
- **File claims.** `csm_claim` holds files for 1 to 240 minutes. Claims show on
  their holder in `csm_peers`, in briefings, and in the warning before another
  session edits a claimed file. They end with `csm_release`, at expiry, or when
  the session ends.
- **Advisory only.** Nothing is locked and no edit is blocked. A warning arrives
  with the edit it is about.
- **Edits from other folders.** A briefing lists edits to the project's files by
  sessions started in other folders. `csm link FOLDER --into PROJECT --yes`
  makes sessions started in FOLDER count as PROJECT and moves FOLDER's history
  there; without `--yes` it only shows what would move. `csm unlink` stops the
  counting.

### Subagents

*On Claude Code.* Subagents share their session's ID and MCP server,
so CSM tells them apart through the hooks.

- **Decisions.** A subagent starts without its parent's briefing. Its first
  hooked tool call shows it the whole decision board, and later changes reach it
  once each, tracked apart from its parent.
- **Collisions between siblings.** A subagent about to edit a file that a sibling
  subagent of the same session edited in the last 30 minutes is warned.
- **Claims of its own.** A claim a subagent makes is its own. Its siblings are
  warned about it, it pauses when the subagent stops and holds again if the
  subagent resumes, and a sibling's re-claim cannot take it over, shorten it or
  change its note.
- **No noise within a session.** A session and its own subagents are never warned
  about each other, since the session handed that work out. Other sessions see a
  subagent's edits and claims as its session's.
- **Memories before an edit.** A subagent is shown the memories that name the
  file it is about to edit, once per subagent.
- **Its own model.** A subagent's records carry the model it ran on.

The session briefing, recall on a request, the claim check, the lesson offer, the memory check, the save nudge and
being sent back to keep going apply to the main agent only: a subagent's prompt comes from its parent, and
only the main agent answers you.

### Messaging and idle wake

Optional messaging lets authorized Claude Code and Codex sessions discover each
other, exchange addressed messages, and acknowledge receipt. Enable it with
`.\csm.exe setup --messaging --yes`, then reload the hosts. See
[delivery and coordination](docs/LIVE-MESSAGING.md). `csm_peers` lists the
sessions seen in the last day that have not ended, each with its last
request, its current model and the files it has claimed.

CSM also includes **experimental, opt-in idle wake-up**. Claude uses its
native background hook; Codex Desktop uses a local app connection. Ordinary
installs leave wake-up off. Open chats and a compatible host are required;
closed hosts keep mail queued. See [idle wake setup and limits](docs/IDLE-WAKE.md)
and [what was verified](docs/VERIFICATION.md). A waiting Claude wake hook
stops once its host has gone, including on Windows, where the shell that
started it can outlive the host.

### Privacy and controls

Everything is stored under `%USERPROFILE%\.csm`: one SQLite database, and saved
pictures as files in `csm-visuals` beside it. CSM syncs nothing and sends nothing
anywhere. What it shows an agent does become part of that agent's context, so it
reaches the agent's model provider like any other prompt text; a picture
returned as an image reaches it too. CSM never captures a picture by itself:
one is stored only when `csm_save_visual` or `csm visual save` is called with
its file.

| Setting | Effect |
|---|---|
| `CSM_CAPTURE_TEXT=0` | Requests and replies are recorded without their words |
| `CSM_RECALL=0` | No related earlier requests, and no memory or decision recall |
| `CSM_CLAIM_CHECK=0` | No claim check |
| `CSM_SAVE_NUDGE=0` | No save nudge |
| `CSM_LESSON_OFFER=0` | No lesson offer |
| `CSM_MEMORY_CHECK=0` | No memory check (stale marks stay) |
| `CSM_BOARD_NUDGE=0` | No board nudge |
| `CSM_CONTINUE=0` | No session is sent back to keep going |
| `CSM_BRIEF_BYTES` | Briefing size, 1,000 to 7,000 bytes |

Set them in the environment the agent inherits, then restart it. `csm export`
writes a project's memories, picture records and journal as JSON (the picture
records give each stored file's path, not the image data), and `csm forget`
permanently deletes a project's records and stored pictures. See
[privacy and deletion](docs/PRIVACY.md).

### Tools and commands

The MCP server has twenty-one tools:
`csm_brief`, `csm_search`, `csm_save`, `csm_list`, `csm_delete`,
`csm_checkpoint`, `csm_save_visual`, `csm_visual`, `csm_status`, `csm_decide`,
`csm_decisions`, `csm_claim`, `csm_release`, `csm_continue`, `csm_connect`,
`csm_peers`, `csm_send`, `csm_inbox`, `csm_ack`, `csm_message_status` and
`csm_wait`.

The command line has the same operations and a few of its own: `save`, `search`,
`list`, `delete`, `brief`, `journal`, `checkpoint`, `visual`, `decide`,
`decisions`, `status`, `export`, `forget`, `peers`, `send`, `inbox`, `ack`,
`message-status`, `wait`, `claim`, `release`, `continue`, `wake`, `link`,
`unlink` and `setup`.

### What has been tried

Every part is covered by the test suite (`cargo test`), and the packaged runtime
is checked by the release verifier. In live Claude Code sessions these have run:
briefings with the project card and the resumed-session part, collision and
claim warnings (including between sibling subagents), related earlier requests,
memory recall, the claim check, the save nudge, and model stamps on what hooks
record and on what a session saves. Saved pictures are newer: they have run in
the test suite and in a scripted MCP session, not yet in a live Claude Code or
Codex session. The verify recipe is newer still: it has run in the test suite
and in scripted hook turns against a copy of a real database, not yet in a live
session. The same goes for keeping a session going (`csm_continue`) and for the
lesson offer. Stale marks have run in the test suite and in scripted turns too,
and the memory check that goes with them has been given to two live Claude Code
sessions, each of which answered that its memory still held.

Under Codex, a live Codex CLI session of four turns was run on 2026-11-21 and
asked to quote what it received. Its model quoted the project card from the
briefing, the related-earlier-requests notice, a saved memory for the request, a
saved memory for the file before an edit and, after resuming, the part of the
briefing about its own session. After its fourth request the save nudge sent it
back, and it saved a fact and a checkpoint through the MCP tools; both carry
Codex's model. On 2026-11-28 two Codex CLI sessions were run at once on the same
files, on the 0.4.0 build of that day, and their models quoted the standing
decisions from the briefing, a decision added while one of them was running, the
collision warning, the warning about a claimed file and the claim check. A Codex
Desktop thread working beside a running Claude Code session quoted the same
parts. In that thread, commands that ran for 30 seconds were not reported to
CSM, so the claim check asked for a closing note after one, and news of a
changed decision waited for the next edit. CSM has since been changed to record
a Codex command when it starts. Not yet seen in a live Codex session: that
change, and a compaction. Subagent support is for Claude Code only. See
[verification](docs/VERIFICATION.md).

## Supported release

- Windows x64 runtime. PowerShell is needed for the tested Codex hook path.
- Codex and Claude Code are both verified hosts. On each, installation, hook
  capture, MCP retrieval, and the automatic briefing in a fresh session have been
  exercised in live use (Claude Code desktop and Codex Desktop, 2026-10-18).
  What 0.4.0 adds was checked under Codex in live CLI sessions and one Codex
  Desktop thread, and in daily
  use under Claude Code; see [What has been tried](#what-has-been-tried).
- An existing compatible agent installation and its normal usage allowance are
  prerequisites. CSM does not supply Claude or Codex access.
- Default host configuration locations only: `%USERPROFILE%\.codex` and
  `%USERPROFILE%\.claude`, plus `%USERPROFILE%\.claude.json`.
- This release is unsigned. No macOS/Linux binary or Windows ARM64 build is
  included. Source code may have additional platform paths; they are not release
  compatibility claims.

## Install the downloaded Windows runtime

Extract `csm-local-0.5.0-windows-x64.zip` using Windows **Extract All**. Open
PowerShell inside the extracted folder containing `csm.exe`. You do not need
Rust, Node.js, Python, a database server, or administrator access.

```powershell
Get-FileHash -LiteralPath .\csm.exe -Algorithm SHA256
.\csm.exe --version
.\csm.exe setup --dry-run
.\csm.exe setup --yes
```

Setup finds Codex and Claude Code automatically and configures each one present.
Add `--only codex` or `--only claude` to limit it to one host.

Compare the hash with the included `SHA256SUMS.txt`. A matching hash detects an
unexpected file change; it is not a digital signature.

Setup copies the executable to `%USERPROFILE%\.csm\bin\csm.exe` and registers
hooks/MCP at user scope. It backs up existing configuration files before changing
them. It does not add CSM to PATH. Use the full installed path:

```powershell
$csm = Join-Path $env:USERPROFILE '.csm\bin\csm.exe'
& $csm setup --status
```

Restart Codex and Claude Code. In Codex, open `/hooks` if prompted and approve the
CSM hooks. Restarting an already connected MCP server is necessary to load a new
runtime version. Existing simple-path hook commands are preserved by this upgrade.

For Claude Code, the installer prefers `claude.exe` on PATH for MCP registration;
without that executable it edits the user JSON config directly. Close Claude
before using that fallback.

## Use project memory

Open your project folder first. CSM normally resolves the Git root; outside a Git
repository, the current working folder is the project key. Linked worktrees share
their main repository's key, while submodules are separate projects.

Ask your agent: "Save our decision to keep exports in CSV" or "Save a checkpoint
with what is finished, the remaining work, and any blockers." Important facts
are not automatically promoted out of the activity log. A session
that has worked a while without saving anything is asked once to do so (the
save nudge above); what it saves is still its own choice.

You can also use the CLI from PowerShell:

```powershell
$csm = Join-Path $env:USERPROFILE '.csm\bin\csm.exe'
$project = (Get-Location).Path
& $csm checkpoint 'CSV export implemented; verification remains.' --next 'Run the export checks.' --project $project
& $csm brief --project $project
& $csm list --project $project
& $csm search 'CSV' --project $project
```

`list` and `search` query saved memories, not the automatic activity journal.
Use `journal` to inspect captured events. A briefing is a bounded selection of
records, not a full transcript or an authoritative description of current files.
Recheck old claims against the project before acting on them.

## Spaces, Unicode, and custom storage

The 0.1.3 installer supports spaces and Unicode in the runtime and database paths.
Some shell metacharacters remain deliberately rejected with an actionable error;
this is not support for every possible Windows filename. If needed, select a
simple data directory through `CSM_HOME` before installation.

```powershell
# Optional: choose storage before running setup. Use absolute paths.
$env:CSM_HOME = Join-Path $env:USERPROFILE 'CSM Local Data'
.\csm.exe --db (Join-Path $env:USERPROFILE 'Memory Data\csm.db') setup --only codex --dry-run
.\csm.exe --db (Join-Path $env:USERPROFILE 'Memory Data\csm.db') setup --only codex --yes
```

Custom database arguments are written into the hook and MCP registrations. When
running manual commands later, pass the same `--db` path (or set `CSM_DB`). If you
choose `CSM_HOME`, retain it for future setup/status/uninstall commands and use
its `bin\csm.exe`, rather than the default path shown elsewhere in this guide.

## Remove hooks and MCP registration

```powershell
$csm = Join-Path $env:USERPROFILE '.csm\bin\csm.exe'
& $csm setup --uninstall --only codex --dry-run
& $csm setup --uninstall --only codex --yes
```

Restart the host afterward. Uninstall intentionally leaves the runtime, database,
and backups. See [privacy and deletion](docs/PRIVACY.md) for data removal and
[recovery](docs/RECOVERY.md) for configuration restoration.

## Limits and distribution

This is the focused Rust CSM Local rebuild, not feature parity with the original
CSM/AgentBook platform. It uses keyword search, has no embeddings or cloud sync,
and does not import the original CSM database. Do not point it at an original CSM
database.

The Agensi skill archive contains text instructions only. Download the companion
runtime separately from the public GitHub release linked above. GitHub hosting
does not imply Agensi approval or a paid marketplace listing.
Release details are in [the release notes](docs/RELEASE-NOTES.md).

## Building from source

With Rust and the Windows MSVC build tools installed:

```powershell
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
cargo fmt -- --check
python scripts/build_release.py
```

Python 3.11+ is used only by the release scripts, not by the installed product.
The release build uses the explicit Windows x64 MSVC target with the C++ runtime
linked statically, so it does not require a separate Visual C++ runtime install.
Run `python scripts/package_release.py --help` for packaging instructions.

To run your own build without packaging a release, build it and run setup from
the build. Where CSM is already set up, setup replaces
the installed runtime and leaves the hook and MCP registrations as they are.
Restart the hosts afterward so their MCP servers load the new build.

```powershell
cargo build --release
.\target\release\csm.exe --version
.\target\release\csm.exe setup --dry-run
.\target\release\csm.exe setup --yes
```

CSM Local uses the MIT license in [LICENSE](LICENSE). Dependency license texts are
included in the runtime archive's `notices/THIRD-PARTY-NOTICES.txt` and
`notices/RUST-STANDARD-LIBRARY-NOTICES.html`.
