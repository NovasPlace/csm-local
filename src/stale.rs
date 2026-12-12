//! Stale memories. A saved memory is shown to agents long after it was
//! written, and nothing in it says that the file it is about has since been
//! reworked or removed. The journal can say that much: it has every change
//! the hooks saw to a file inside the project.
//!
//! So where a memory is shown, one that names a file that is gone, or that
//! has changed many times since the memory was saved, says so in a few
//! words. And at the end of a turn in which a session changed such a file,
//! the agent is offered the memory once: to say it still holds, or to save
//! what is true now and delete it. Nothing is deleted or rewritten for it.
//!
//! Only files the journal has inside the project count. A path a memory
//! writes is as often relative to a folder inside the project as to the
//! project itself, so whether it is still there cannot be read off the
//! memory alone; the journal's path is where the file was.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use rusqlite::params;

use crate::capture::is_absolute;
use crate::journal::{EventQuery, KEEP_EVENTS_PER_PROJECT};
use crate::recall::mentions;
use crate::store::{Memory, Store};
use crate::text::{one_line, truncate};
use crate::time::iso;
use crate::Result;

/// How many changes to a file since a memory was saved are many. Most
/// memories that name a file see it change at least once, so one change says
/// nothing; nine sessions in ten that change a file change it fewer times
/// than this.
pub const MANY_CHANGES: usize = 20;
/// Or changes by this many sessions: about one file in thirty is changed by
/// as many.
pub const MANY_SESSIONS: usize = 3;
/// The kinds a count of changes is held against. A project card names the
/// files a project turns on, which change all the time, and it, the verify
/// recipe and a saved picture are each replaced by saving a new one.
const COUNTED_KINDS: [&str; 4] = ["note", "lesson", "decision", "fact"];
/// Recorded each time a session is offered a memory to check, with the
/// memory as its source.
const MEMORY_CHECK: &str = "nudge:stale";
const DAY_MS: i64 = 86_400_000;
/// How long a memory offered to one session is not offered to another.
const CHECK_EVERY_MS: i64 = 7 * DAY_MS;
/// How far back in a session's journal its changes are looked for.
const MAX_EVENTS: usize = 2_000;
const MAX_CANDIDATES: usize = 1_000;
/// How much of a memory an offer quotes: three memories in four are shorter.
const QUOTE_BYTES: usize = 1_000;

/// One change the journal shows to a file inside a project.
struct Change {
    ts: i64,
    /// The host and session that made it.
    by: String,
}

/// What speaks against a memory: a file it names, and what became of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mark {
    /// The file, as the journal has it: relative to the project.
    pub file: String,
    /// It is not there any more.
    pub gone: bool,
    /// The changes the journal shows to it since the memory was saved, or
    /// since a session was last offered the memory to check.
    pub changes: usize,
    /// The sessions that made them.
    pub sessions: usize,
    /// When a session was last offered the memory, if one has been since it
    /// was saved.
    pub checked: Option<i64>,
}

impl Mark {
    /// The mark in a few words, to follow the day a memory was saved:
    /// "tools/old.py is gone", "parser.rs changed 23 times in 3 sessions since".
    pub fn words(&self) -> String {
        if self.gone {
            return format!("{} is gone", self.file);
        }
        let name = self.file.rsplit('/').next().unwrap_or(&self.file);
        let sessions = if self.sessions == 1 { "1 session".to_string() } else { format!("{} sessions", self.sessions) };
        let since = match self.checked {
            Some(at) => format!("since a check on {}", &iso(at)[..10]),
            None => "since".to_string(),
        };
        format!("{name} changed {} times in {sessions} {since}", self.changes)
    }
}

impl Store {
    /// The changes the journal still shows to each file inside `project`, by
    /// the file's path as the hooks recorded it: relative to the project. A
    /// path outside it is recorded whole, and is not one of the project's.
    fn file_changes(&self, project: &str) -> Result<BTreeMap<String, Vec<Change>>> {
        let mut stmt = self.conn.prepare(
            "SELECT files, ts, host, coalesce(session_id, '') FROM events
             WHERE project = ?1 AND kind IN ('edit', 'write', 'delete') AND (ok IS NULL OR ok <> 0)
             ORDER BY id DESC
             LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![project, KEEP_EVENTS_PER_PROJECT], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?))
        })?;
        let mut changes: BTreeMap<String, Vec<Change>> = BTreeMap::new();
        for row in rows {
            let (files, ts, host, session) = row?;
            for file in files.lines().filter(|file| !file.is_empty() && !is_absolute(file)) {
                changes.entry(file.to_string()).or_default().push(Change { ts, by: format!("{host}:{session}") });
            }
        }
        Ok(changes)
    }

    /// When a session in `project` was last offered each memory to check,
    /// by the memory's id.
    fn memory_checks(&self, project: &str) -> Result<BTreeMap<i64, i64>> {
        let mut stmt = self
            .conn
            .prepare("SELECT sources, MAX(ts) FROM injections WHERE project = ?1 AND trigger = ?2 GROUP BY sources")?;
        let rows =
            stmt.query_map(params![project, MEMORY_CHECK], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
        let mut checks = BTreeMap::new();
        for row in rows {
            let (source, at) = row?;
            if let Some(id) = source.strip_prefix("memory:").and_then(|id| id.parse().ok()) {
                checks.insert(id, at);
            }
        }
        Ok(checks)
    }
}

/// The folders a path the journal has for `project` can be relative to: the
/// project's own, and each working tree git has linked to it, since a
/// session's paths are recorded relative to the tree it ran in. Empty when
/// the project's folder is not there, and then nothing can be called gone.
fn roots(project: &str) -> Vec<PathBuf> {
    let root = PathBuf::from(project);
    if !root.is_dir() {
        return Vec::new();
    }
    let mut roots = vec![root.clone()];
    for tree in std::fs::read_dir(root.join(".git").join("worktrees")).into_iter().flatten().flatten() {
        // Its `gitdir` file names the `.git` file inside the tree.
        let dot_git = std::fs::read_to_string(tree.path().join("gitdir")).map(|at| tree.path().join(at.trim()));
        roots.extend(dot_git.ok().and_then(|dot_git| Some(dot_git.parent()?.to_path_buf())));
    }
    roots
}

/// What the journal and the disk say against each of `memories`, all saved
/// in `project`; `None` for one that nothing speaks against.
pub fn marks(store: &Store, project: &str, memories: &[&Memory]) -> Result<Vec<Option<Mark>>> {
    if memories.is_empty() {
        return Ok(Vec::new());
    }
    let changes = store.file_changes(project)?;
    let checks = store.memory_checks(project)?;
    let roots = roots(project);
    Ok(memories.iter().map(|m| mark(m, project, &changes, checks.get(&m.id).copied(), &roots)).collect())
}

/// A memory names a file the way recall before an edit finds it named
/// ([`mentions`]), in its text or its source. A file it names is gone when
/// the memory writes the file's path in the project out in full, the file is
/// in none of `roots`, and neither is another file of that name the memory
/// could mean: a name on its own says what the file is called, not where it
/// was, and the file may only have moved. Otherwise the mark is for the file
/// that has changed the most since the memory was saved or last checked, when
/// that is many times.
fn mark(
    m: &Memory,
    project: &str,
    changes: &BTreeMap<String, Vec<Change>>,
    checked: Option<i64>,
    roots: &[PathBuf],
) -> Option<Mark> {
    let text = format!("{}\n{}", m.content, m.source.as_deref().unwrap_or(""));
    // As `mentions` reads it, so a place in this is the same place in `text`.
    let lower = text.to_ascii_lowercase().replace('\\', "/");
    let name = |file: &str| file.rsplit('/').next().unwrap_or(file).to_ascii_lowercase();
    let named: Vec<(&str, Vec<usize>)> = changes
        .keys()
        .filter(|file| lower.contains(&name(file)))
        .map(|file| (file.as_str(), mentions(&text, &format!("{project}/{file}"))))
        .filter(|(_, at)| !at.is_empty())
        .collect();
    // An offer made for an earlier memory of this number is not this one's.
    let checked = checked.filter(|at| *at > m.ts);

    let whole = |file: &str, at: &[usize]| match file.rsplit_once('/') {
        Some((folders, _)) => {
            let folders = format!("{}/", folders.to_ascii_lowercase());
            at.iter().any(|&at| lower[..at].ends_with(&folders))
        }
        None => true,
    };
    // What cannot be looked at is taken to be there.
    let here = |file: &str| roots.is_empty() || roots.iter().any(|root| root.join(file).try_exists().unwrap_or(true));
    let gone = named.iter().find(|(file, at)| {
        whole(file, at) && named.iter().filter(|(other, _)| name(other) == name(file)).all(|(other, _)| !here(other))
    });
    if let Some((file, _)) = gone {
        return Some(Mark { file: file.to_string(), gone: true, changes: 0, sessions: 0, checked });
    }

    if !COUNTED_KINDS.contains(&m.kind.as_str()) {
        return None;
    }
    let since = checked.unwrap_or(m.ts);
    named
        .iter()
        .map(|(file, _)| {
            let after: Vec<&Change> = changes[*file].iter().filter(|change| change.ts > since).collect();
            let sessions = after.iter().map(|change| change.by.as_str()).collect::<BTreeSet<_>>().len();
            Mark { file: file.to_string(), gone: false, changes: after.len(), sessions, checked }
        })
        .filter(|mark| mark.changes >= MANY_CHANGES || mark.sessions >= MANY_SESSIONS)
        .max_by(|a, b| a.changes.cmp(&b.changes).then(a.sessions.cmp(&b.sessions)).then(b.file.cmp(&a.file)))
}

/// Run at the end of a main-agent turn the claim check let through. When
/// the session changed a file inside the project since it was last offered
/// a memory, and a memory is marked for that file, returns the reason to
/// send the agent back once: to say the memory still holds, or to save what
/// is true now and delete it. Of several memories, the one whose file is
/// gone, then the one whose file changed the most.
///
/// A memory is offered at most once a week in a project, and its changes
/// are then counted from the offer: one left as it is has been checked.
pub fn offer(store: &Store, host: &str, session_id: &str, project: &str, now: i64) -> Result<Option<String>> {
    let offered = store.injected_at(host, session_id, "", MEMORY_CHECK)?.unwrap_or(0);
    let events = store.events(&EventQuery {
        project: Some(project),
        session_id: Some(session_id),
        kinds: &["edit", "write", "delete"],
        since_ts: Some(offered + 1),
        limit: MAX_EVENTS,
        ..Default::default()
    })?;
    let changed: BTreeSet<&str> = events
        .iter()
        .filter(|e| e.host == host && e.ok != Some(false))
        .flat_map(|e| &e.files)
        .map(String::as_str)
        .filter(|file| !is_absolute(file))
        .collect();
    let mut named: Vec<Memory> = Vec::new();
    for name in changed.iter().filter_map(|file| file.rsplit('/').next()).collect::<BTreeSet<_>>() {
        for m in store.memories_containing(project, name, MAX_CANDIDATES)? {
            if !named.iter().any(|n| n.id == m.id) {
                named.push(m);
            }
        }
    }
    let marks = marks(store, project, &named.iter().collect::<Vec<_>>())?;
    let stale = named
        .iter()
        .zip(marks)
        .filter_map(|(m, mark)| Some((m, mark?)))
        .filter(|(_, mark)| changed.contains(mark.file.as_str()))
        .filter(|(_, mark)| mark.checked.is_none_or(|at| now - at >= CHECK_EVERY_MS))
        .max_by(|(a, x), (b, y)| {
            x.gone
                .cmp(&y.gone)
                .then(x.changes.cmp(&y.changes))
                .then(a.importance.cmp(&b.importance))
                .then(a.id.cmp(&b.id))
        });
    let Some((m, mark)) = stale else {
        return Ok(None);
    };
    let text = one_line(&m.content);
    let cut = if text.len() > QUOTE_BYTES { " (cut short here; csm_search finds all of it)" } else { "" };
    let reason = format!(
        "CSM memory check: memory #{id} [{}], saved {}, names a file this session changed: {}. It says: \"{}\"{cut}. \
         If that still holds, say so in one line. If it does not, save what is true now with csm_save and then delete \
         #{id} with csm_delete; if nothing in it is still true, only delete it. Either way, do not repeat your reply.",
        m.kind,
        m.created_at.get(..10).unwrap_or(&m.created_at),
        mark.words(),
        truncate(&text, QUOTE_BYTES),
        id = m.id
    );
    let source = format!("memory:{}", m.id);
    if !store.claim_injection(project, host, session_id, "", MEMORY_CHECK, Some(1), &reason, &[source], now)? {
        return Ok(None);
    }
    Ok(Some(reason))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::journal::NewEvent;
    use crate::store::NewMemory;

    const P: &str = "C:/work/app";
    const MIN: i64 = 60_000;

    fn remember(store: &Store, project: &str, kind: &str, content: &str) -> Memory {
        let new = NewMemory {
            project: project.into(),
            kind: kind.into(),
            content: content.into(),
            tags: Vec::new(),
            importance: 3,
            source: None,
            model: None,
        };
        store.save(new).unwrap().memory
    }

    fn change(store: &Store, project: &str, session: &str, file: &str, at: i64) -> NewEvent {
        let e = NewEvent {
            project: project.into(),
            host: "claude".into(),
            session_id: Some(session.into()),
            kind: "edit".into(),
            summary: format!("Edit {file}"),
            files: vec![file.into()],
            ..Default::default()
        };
        store.record_at(e.clone(), at).unwrap();
        e
    }

    fn words(store: &Store, project: &str, m: &Memory) -> Option<String> {
        marks(store, project, &[m]).unwrap().remove(0).map(|mark| mark.words())
    }

    #[test]
    fn a_memory_is_marked_once_its_file_has_changed_many_times_or_in_many_sessions() {
        let store = Store::open_in_memory().unwrap();
        let parser = remember(&store, P, "lesson", "src/parser.rs read bytes; decode first.");
        let lexer = remember(&store, P, "fact", "The lexer keeps one token of lookahead.");
        let lexer = Memory { source: Some("src\\lexer.rs:40".into()), ..lexer };
        let card = remember(&store, P, "card", "A parser. Code: src/parser.rs.");
        let saved = card.ts;

        // What does not count: a change before it was saved, one that failed,
        // a file of that name in another folder, and one outside the project.
        for i in 0..MANY_CHANGES as i64 {
            change(&store, P, "s0", "src/parser.rs", parser.ts - MIN + i);
            let failed = change(&store, P, "s0", "tools/parser.rs", saved + i);
            store
                .record_at(NewEvent { ok: Some(false), files: vec!["src/parser.rs".into()], ..failed }, saved + i)
                .unwrap();
            change(&store, P, "s0", "C:/scratch/src/parser.rs", saved + i);
        }
        for i in 1..MANY_CHANGES as i64 {
            change(&store, P, "s1", "src/parser.rs", saved + i);
        }
        assert_eq!(words(&store, P, &parser), None, "one short of many");
        change(&store, P, "s2", "src/parser.rs", saved + MIN);
        assert_eq!(words(&store, P, &parser).as_deref(), Some("parser.rs changed 20 times in 2 sessions since"));
        assert_eq!(words(&store, P, &card), None, "a card names the files that change");

        // A few changes, by one session after another.
        change(&store, P, "s1", "src/lexer.rs", saved + 1);
        change(&store, P, "s2", "src/lexer.rs", saved + 2);
        assert_eq!(words(&store, P, &lexer), None);
        change(&store, P, "s3", "src/lexer.rs", saved + 3);
        assert_eq!(words(&store, P, &lexer).as_deref(), Some("lexer.rs changed 3 times in 3 sessions since"));
        assert_eq!(
            marks(&store, P, &[&card, &lexer]).unwrap().iter().map(Option::is_some).collect::<Vec<_>>(),
            [false, true]
        );
    }

    #[test]
    fn a_memory_is_marked_when_the_path_it_writes_out_is_gone() {
        let temp = crate::visual::tests::TempDir::new("stale");
        let dir = &temp.0;
        let project = crate::capture::normalize(&dir.join("app").to_string_lossy());
        let put = |file: &str| {
            let path = dir.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "x").unwrap();
        };
        let store = Store::open_in_memory().unwrap();
        for file in ["run.py", "twin.py", "sub/twin.py", "tools/old.py", "tools/kept.py", "src/moved.py", "src/only.rs"]
        {
            change(&store, &project, "s1", file, 1);
        }
        for file in ["app/sub/twin.py", "app/tools/kept.py"] {
            put(file);
        }
        let mark = |kind: &str, content: &str| words(&store, &project, &remember(&store, &project, kind, content));

        assert_eq!(mark("lesson", "tools\\old.py retries twice.").as_deref(), Some("tools/old.py is gone"));
        assert_eq!(mark("card", "Run it with: python run.py").as_deref(), Some("run.py is gone"), "any kind");
        assert_eq!(
            mark("fact", "tools/kept.py and old.py share a retry helper."),
            None,
            "one is there, one not placed"
        );
        assert_eq!(mark("fact", "moved.py holds the migration."), None, "where it was is not what the memory says");
        assert_eq!(mark("fact", "twin.py is the entry point."), None, "a file of that name is still there");

        // A file in a working tree git has linked to the project is there.
        let tree = dir.join("app/.git/worktrees/feature");
        std::fs::create_dir_all(&tree).unwrap();
        std::fs::write(tree.join("gitdir"), format!("{}\n", dir.join("feature/.git").display())).unwrap();
        put("feature/src/only.rs");
        let only = remember(&store, &project, "fact", "src/only.rs is on the feature branch.");
        assert_eq!(words(&store, &project, &only), None);
        std::fs::remove_file(dir.join("feature/src/only.rs")).unwrap();
        assert_eq!(words(&store, &project, &only).as_deref(), Some("src/only.rs is gone"));

        // Without the project's folder, nothing can be called gone.
        let absent = format!("{project}-absent");
        change(&store, &absent, "s1", "tools/old.py", 1);
        assert_eq!(words(&store, &absent, &remember(&store, &absent, "lesson", "tools/old.py retries twice.")), None);
    }

    #[test]
    fn a_session_that_changed_a_marked_memorys_file_is_offered_the_memory_once_a_week() {
        let store = Store::open_in_memory().unwrap();
        let m = remember(&store, P, "lesson", "src/parser.rs read bytes; decode first.");
        let long = remember(&store, P, "note", &format!("Handoff for src/lexer.rs. {}", "It scans. ".repeat(120)));
        let offer = |session: &str, at: i64| super::offer(&store, "claude", session, P, at).unwrap();
        let saved = long.ts;
        for i in 1..MANY_CHANGES as i64 {
            change(&store, P, "s0", "src/parser.rs", saved + i);
        }
        change(&store, P, "s1", "src/ast.rs", saved + MIN);
        assert!(offer("s1", saved + 2 * MIN).is_none(), "it changed another file");
        change(&store, P, "s1", "src/parser.rs", saved + 3 * MIN);
        assert!(offer("s2", saved + 4 * MIN).is_none(), "a session that did not change the file");
        let day = &m.created_at[..10];
        assert_eq!(
            offer("s1", saved + 4 * MIN).expect("offered"),
            format!(
                "CSM memory check: memory #{id} [lesson], saved {day}, names a file this session changed: parser.rs \
                 changed 20 times in 2 sessions since. It says: \"src/parser.rs read bytes; decode first.\". If that \
                 still holds, say so in one line. If it does not, save what is true now with csm_save and then delete \
                 #{id} with csm_delete; if nothing in it is still true, only delete it. Either way, do not repeat your \
                 reply.",
                id = m.id
            )
        );
        assert!(offer("s1", saved + 5 * MIN).is_none(), "once");

        // Left as it is, it has been checked: its changes count from there.
        assert_eq!(words(&store, P, &m), None);
        for i in 0..MANY_CHANGES as i64 {
            change(&store, P, "s1", "src/parser.rs", saved + 6 * MIN + i);
        }
        let checked = iso(saved + 4 * MIN)[..10].to_string();
        assert_eq!(
            words(&store, P, &m),
            Some(format!("parser.rs changed 20 times in 1 session since a check on {checked}"))
        );
        assert!(offer("s1", saved + 7 * MIN).is_none(), "not twice in a week");
        let again = offer("s1", saved + 4 * MIN + CHECK_EVERY_MS).expect("a week on");
        assert!(again.contains(&format!("since a check on {checked}. It says")), "{again}");

        // A long memory is quoted in part.
        for session in ["s1", "s2", "s3"] {
            change(&store, P, session, "src/lexer.rs", saved + 8 * DAY_MS);
        }
        let quoted = offer("s3", saved + 9 * DAY_MS).expect("offered");
        assert!(quoted.contains(&format!("memory #{} [note]", long.id)), "{quoted}");
        assert!(quoted.contains("It scans. I…\" (cut short here; csm_search finds all of it). If that"), "{quoted}");
    }
}
