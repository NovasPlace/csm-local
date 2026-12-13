# Recall, save, and hand off

Use an explicit absolute project path when working through an MCP server that might have started in another directory. Git subdirectories share their repository's project key; linked worktrees normally share the main repository key. Separate directories outside Git have separate keys.

## MCP tools

| Purpose | Tool and arguments |
| --- | --- |
| Selected continuity context | `csm_brief(project, images)` |
| Keyword search of saved memories | `csm_search(query, project, limit, kind)`; keep `all_projects` false |
| Recent saved memories | `csm_list(project, limit, kind)` |
| Version, database, counts | `csm_status(project)` |
| One durable memory | `csm_save(content, project, kind, tags, importance, source)` |
| One picture, copied from a file | `csm_save_visual(file, name, caption, notes, tags, importance, project)` |
| A saved picture, or the list of them | `csm_visual(name, version, project)` |
| Current handoff | `csm_checkpoint(summary, project, next, blockers, goal, goal_done, visuals)` |
| Authorized removal of a saved memory | `csm_delete(id, project)` |

These are argument summaries, not positional call syntax. `kind` is `note`, `lesson`, `decision`, `fact`, `card` (the one project card every briefing opens with, at most 1,000 bytes), or `verify` (the one verify recipe, at most 600 bytes: what shows a change really works in the project, a step to a line, a command CSM can look for written as `run: cargo test`); `tags`, `next`, `blockers`, and `visuals` are arrays of strings; importance ranges from 1 to 5. Save requires `content`; checkpoint requires `summary`. Goal fields are optional and should be omitted unless authorized. There is no journal MCP tool; use the CLI for raw journal inspection.

Pictures are memories of kind `visual`, which `csm_search` and `csm_list` accept and `csm_save` does not. `csm_save_visual` requires an absolute path to a PNG or JPEG `file`, a `name` (lowercase letters, digits, `.`, `_`, and `-`, up to 64 bytes), and a `caption` of up to 300 bytes; `notes` hold up to 4,000 bytes of exact detail such as positions, sizes, or a scene path. CSM copies the file, scaled to at most 1,568 pixels on its longest side and 1 MB; it never captures a screen. Saving the same name again stores a new version and keeps the earlier ones. `csm_visual` with a name returns the current picture as an image, plus its caption, notes, and stored file path in text for hosts that drop images; `version` selects an earlier one, and no name lists them. `csm_brief` returns up to `images` pictures (0 to 2, default 2) of importance 3 or more as images; checkpoint `visuals` names up to three saved pictures.

Save a stable principle with its reason and evidence. For example, an authorized decision record can explain the chosen database and the constraint that led to it. Avoid duplicating entire prompts or a changing task checklist. Search for an existing relevant record before adding a near-duplicate. A checkpoint instead describes current state: completed work, what was actually tested, what remains unverified, blockers, and the next useful step. Recording a checkpoint does not authorize executing its proposed next step.

CSM does not automatically promote journal activity into durable lessons. A large event count can coexist with zero saved memories. Briefings select an active goal, latest checkpoint, session evidence, relevant failures, and saved memories within a size budget; they do not summarize every record. Use a meaningful checkpoint when the user wants a reliable handoff.

## CLI fallback

For default installation paths, replace the example project with the intended existing directory:

CSM prints UTF-8. Windows PowerShell 5.1 decodes program output with the console code page, which garbles non-ASCII paths and text, so set UTF-8 first in each PowerShell session:

```powershell
[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
$csmExe = Join-Path $env:USERPROFILE '.csm\bin\csm.exe'
$csmProject = 'C:\work\example-project'
& $csmExe status --project $csmProject
& $csmExe brief --project $csmProject --explain
& $csmExe search 'database decision' --project $csmProject --limit 5
& $csmExe journal --project $csmProject --limit 10
& $csmExe visual list --project $csmProject
```

Only run the following writes when the user has authorized the corresponding memory or checkpoint; replace the example text with verified, relevant content:

```powershell
& $csmExe save 'Use SQLite for local persistence because this tool must run offline.' --kind decision --tags 'storage,offline' --project $csmProject
& $csmExe checkpoint 'Local persistence is implemented; unit tests passed. Fresh-session recall remains unverified.' --next 'Verify recall in a fresh project session.' --project $csmProject
```

A picture the user asked to keep is saved from its file with `visual save FILE --name NAME --caption TEXT`, plus optional `--notes`, `--tags`, and `--importance`; `visual show NAME` prints its record and stored path. CLI checkpoint accepts repeatable `--next`, `--blocker`, and `--visual`. `--goal` and `--goal-done` are explicit goal changes. CLI search is keyword-based; failure to find a phrase is not proof that nothing was recorded. Inspect a bounded recent list or journal when needed. Avoid `--all` unless cross-project inspection is requested.

## Isolated smoke test

Run this only when the user requests a functional test. It creates a unique temporary project and database, and does not configure host hooks or use the production memory database. `$csmExe` must already point to the intended executable.

```powershell
[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
$csmTestRoot = Join-Path $env:TEMP ('csm-smoke-' + [guid]::NewGuid().ToString('N'))
$csmTestProject = Join-Path $csmTestRoot 'project'
$csmTestDb = Join-Path $csmTestRoot 'smoke.db'
New-Item -ItemType Directory -Path $csmTestProject -Force | Out-Null
& $csmExe --db $csmTestDb save 'Smoke marker: violet-otter.' --kind fact --project $csmTestProject
if ($LASTEXITCODE -ne 0) { throw 'CSM smoke save failed.' }
& $csmExe --db $csmTestDb checkpoint 'The isolated smoke marker was saved.' --next 'Recall the marker.' --project $csmTestProject
if ($LASTEXITCODE -ne 0) { throw 'CSM smoke checkpoint failed.' }
& $csmExe --db $csmTestDb search 'violet-otter' --project $csmTestProject
if ($LASTEXITCODE -ne 0) { throw 'CSM smoke search failed.' }
& $csmExe --db $csmTestDb brief --project $csmTestProject --explain
if ($LASTEXITCODE -ne 0) { throw 'CSM smoke briefing failed.' }
Write-Output ('Isolated test files: ' + $csmTestRoot)
```

Verify the search returns the marker and the briefing includes the checkpoint and next step. Each command starts a new process, so this checks persistence and explicit recall. It does not test a real host session, MCP registration, automatic hook firing, or model consumption. Report those boundaries and the exact temporary directory. Do not silently erase unrelated temporary files or seed production memory to extend this test.
