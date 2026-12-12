//! Fix episodes: a command failed, code changed, and the same command then
//! passed. The journal shows that much. Why it failed is something only the
//! agent that fixed it knows, and a new session cannot see it in the code.
//!
//! So at the end of a turn with a new episode the agent is offered it once:
//! to save what was wrong as a lesson, or to say it was a slip. Nothing is
//! saved for it, and a session that saved anything after the failure is not
//! asked.

use crate::capture::COMMAND_SEPARATOR;
use crate::journal::{Event, EventQuery};
use crate::recall::is_code;
use crate::store::Store;
use crate::text::{one_line, tail, truncate};
use crate::time::ago;
use crate::verify::{plain, RAN};
use crate::Result;

/// Recorded each time a session is offered an episode.
const LESSON_OFFER: &str = "nudge:lesson";
/// How far back in a session's journal an episode is looked for.
const MAX_EVENTS: usize = 2_000;
/// What sets the scene for a command without being what its line is run for.
const SCENE: [&str; 9] = ["cd", "pushd", "popd", "chdir", "set-location", "sl", "export", "echo", "write-host"];

/// One episode in a session's journal.
#[derive(Debug)]
pub struct Episode<'a> {
    /// The first of the runs that failed.
    pub failed: &'a Event,
    /// The run that passed.
    pub passed: &'a Event,
    /// How many runs failed before it, code changing after each.
    pub tries: usize,
    /// The code files changed from the first failure to the pass, oldest first.
    pub files: Vec<&'a str>,
}

/// `name=value`, as a shell takes in front of a command.
fn is_setting(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty()
            && !name.starts_with(|c: char| c.is_ascii_digit())
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

/// What a command line is run for: its first command that does more than
/// set the scene, letter case, quotes and slash direction aside. A `cd`, an
/// `echo` or a variable set on the way is not it, `NAME=value` in front of a
/// command is that command's environment, and where its output goes is no
/// part of it. So `cd app && cargo test -q 2>&1 | tail -3` and
/// `cargo test -q` are run for the same thing.
fn subject(summary: &str) -> Option<String> {
    let line = summary.strip_prefix(RAN).unwrap_or(summary);
    COMMAND_SEPARATOR.split(line).map(plain).find_map(|command| {
        let words: Vec<&str> =
            command.split(' ').skip_while(|word| is_setting(word)).take_while(|word| !word.contains('>')).collect();
        let first = *words.first()?;
        // PowerShell: `$name = value`.
        let set = first.starts_with('$') && (first.contains('=') || words.get(1).is_some_and(|w| w.starts_with('=')));
        (!first.is_empty() && !set && !SCENE.contains(&first)).then(|| words.join(" "))
    })
}

/// The episode in `events`, a session's commands and changes newest first,
/// whose passing run is among the first `fresh` of them. Only the main
/// agent's runs count, and a change by anyone in the session. Two runs are of
/// the same command when their lines are run for the same thing, or show the
/// same command of the project's verify recipe. Of several episodes, the one
/// that took the most tries.
pub fn find(events: &[Event], fresh: usize) -> Option<Episode<'_>> {
    let runs: Vec<usize> = events
        .iter()
        .enumerate()
        .filter(|(_, e)| e.agent_id.is_empty() && matches!(e.kind.as_str(), "command" | "test"))
        .map(|(i, _)| i)
        .collect();
    // The code files changed after the run at `older` and before the one at `newer`.
    let changed = |older: usize, newer: usize| -> Vec<&str> {
        events[newer + 1..older]
            .iter()
            .rev()
            .filter(|e| matches!(e.kind.as_str(), "edit" | "write") && e.ok != Some(false))
            .flat_map(|e| &e.files)
            .map(String::as_str)
            .filter(|file| is_code(file))
            .collect()
    };
    let mut best: Option<Episode> = None;
    for (n, &at) in runs.iter().enumerate().take_while(|(_, &at)| at < fresh) {
        let passed = &events[at];
        if passed.ok != Some(true) {
            continue;
        }
        let wanted = subject(&passed.summary);
        let same = |e: &Event| {
            e.shows.iter().any(|command| passed.shows.contains(command))
                || (wanted.is_some() && subject(&e.summary) == wanted)
        };
        // Back from the pass: each earlier run of the command has to have
        // failed, with a change before the next.
        let (mut tries, mut first, mut files) = (0, at, Vec::new());
        for &i in runs[n + 1..].iter().filter(|&&i| same(&events[i])) {
            let between = changed(i, first);
            if events[i].ok != Some(false) || between.is_empty() {
                break;
            }
            files.splice(0..0, between);
            (tries, first) = (tries + 1, i);
        }
        if tries > 0 && best.as_ref().is_none_or(|b| tries > b.tries) {
            let mut named = Vec::new();
            for file in files {
                if !named.contains(&file) {
                    named.push(file);
                }
            }
            best = Some(Episode { failed: &events[first], passed, tries, files: named });
        }
    }
    best
}

/// "a.rs", "a.rs and b.rs", "a.rs, b.rs and 2 more".
fn names(files: &[&str]) -> String {
    let short: Vec<&str> = files.iter().map(|f| f.rsplit(['/', '\\']).next().unwrap_or(f)).collect();
    match short.as_slice() {
        [] => String::new(),
        [one] => one.to_string(),
        [a, b] => format!("{a} and {b}"),
        [a, b, rest @ ..] => format!("{a}, {b} and {} more", rest.len()),
    }
}

/// Run at the end of a main-agent turn the claim check let through. When a
/// command of the session's passed since it was last offered an episode,
/// after failing and a change to code, and the session has saved nothing
/// since that failure, returns the reason to send it back once: to save what
/// was wrong as a lesson, or to say it was a slip.
///
/// `sees_saves` is whether the hooks see the session's own saves. Without it
/// a save by anyone in the project counts, as for the save nudge.
pub fn offer(
    store: &Store,
    host: &str,
    session_id: &str,
    project: &str,
    sees_saves: bool,
    now: i64,
) -> Result<Option<String>> {
    let offered = store.injected_at(host, session_id, "", LESSON_OFFER)?.unwrap_or(0);
    let saved = if sees_saves { 0 } else { store.last_saved(project)?.unwrap_or(0) };
    let events: Vec<Event> = store
        .events(&EventQuery {
            session_id: Some(session_id),
            kinds: &["command", "test", "edit", "write", "save"],
            since_ts: Some(saved + 1),
            limit: MAX_EVENTS,
            ..Default::default()
        })?
        .into_iter()
        .filter(|e| e.host == host)
        // Newest first: what came after the session's last save.
        .take_while(|e| e.kind != "save")
        .collect();
    let fresh = events.iter().take_while(|e| e.ts > offered).count();
    let Some(episode) = find(&events, fresh) else {
        return Ok(None);
    };
    let failed = episode.failed;
    let command = truncate(failed.summary.strip_prefix(RAN).unwrap_or(&failed.summary), 120);
    let when = match episode.tries {
        1 => format!("failed {}", ago(now, failed.ts)),
        tries => format!("failed {tries} times, first {},", ago(now, failed.ts)),
    };
    let output = match failed.detail.as_deref() {
        Some(detail) => format!(" It failed with: \"{}\".", tail(&one_line(detail), 200)),
        None => String::new(),
    };
    let reason = format!(
        "CSM lesson offer: \"{command}\" {when} and passed after changes to {}.{output} If what was wrong would cost \
         a new session the same time, save it with csm_save kind \"lesson\": what failed, why, and what fixed it, in \
         a sentence or two that names the file. If it was only a slip, say so in one line. Either way, do not repeat \
         your reply.",
        names(&episode.files)
    );
    if !store.claim_injection(project, host, session_id, "", LESSON_OFFER, Some(1), &reason, &[], now)? {
        return Ok(None);
    }
    Ok(Some(reason))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::journal::NewEvent;

    const P: &str = "C:/work/app";
    const MIN: i64 = 60_000;

    fn record(store: &Store, kind: &str, summary: &str, ok: Option<bool>, at: i64) -> NewEvent {
        let e = NewEvent {
            project: P.into(),
            host: "claude".into(),
            session_id: Some("s1".into()),
            kind: kind.into(),
            summary: summary.into(),
            ok,
            ..Default::default()
        };
        store.record_at(e.clone(), at).unwrap();
        e
    }

    fn run(store: &Store, command: &str, ok: bool, at: i64) {
        record(store, "command", &format!("Run: {command}"), Some(ok), at);
    }

    fn edit(store: &Store, file: &str, at: i64) {
        let e = NewEvent { files: vec![file.into()], ..record(store, "prompt", "", None, 0) };
        store.record_at(NewEvent { kind: "edit".into(), summary: format!("Edit {file}"), ..e }, at).unwrap();
    }

    #[test]
    fn a_line_is_run_for_its_first_command_that_does_more_than_set_the_scene() {
        let of = |line: &str| subject(&format!("Run: {line}"));
        assert_eq!(of("cd app && cargo test -q 2>&1 | tail -3").as_deref(), Some("cargo test -q"));
        assert_eq!(of(r#"Set-Location "C:\Work\App"; Cargo  TEST -q *> out.txt"#), of("cargo test -q"));
        assert_eq!(of("RUST_BACKTRACE=1 cargo test"), of("cargo test"));
        assert_eq!(
            of(r#"$e = "C:\UE\Editor-Cmd.exe"; & $e game.uproject -run=cook"#).as_deref(),
            Some("$e game.uproject -run=cook")
        );
        assert_ne!(of("python - <<'EOF' import a"), of("python - <<'EOF' import b"), "a script is its text");
        assert_ne!(of("cargo test"), of("cargo build"));
        assert_eq!(of("cd app; echo done"), None);
    }

    #[test]
    fn a_failure_that_passed_after_a_change_is_offered_once() {
        let store = Store::open_in_memory().unwrap();
        let offer = |at: i64| super::offer(&store, "claude", "s1", P, true, at).unwrap();

        // Nothing failed; then a failure that passed after a change to prose.
        run(&store, "cargo test -q", true, MIN);
        run(&store, "cargo test -q", false, 2 * MIN);
        edit(&store, "notes.md", 3 * MIN);
        run(&store, "cargo test -q", true, 4 * MIN);
        // A different command passing says nothing about the one that failed.
        run(&store, "npm run lint", false, 5 * MIN);
        edit(&store, "src/app.js", 6 * MIN);
        run(&store, "npm run build", true, 7 * MIN);
        assert!(offer(8 * MIN).is_none());

        // Two tries: the first change did not fix it.
        let panic = "thread 'parse_unicode' panicked at src/parser.rs:42";
        let failed = record(&store, "test", "Run: cd app && cargo test -q 2>&1 | tail -3", Some(false), 0);
        store.record_at(NewEvent { detail: Some(format!("running 12 tests\n{panic}")), ..failed }, 10 * MIN).unwrap();
        edit(&store, "src/parser.rs", 11 * MIN);
        run(&store, "cargo test -q", false, 12 * MIN);
        edit(&store, "C:/work/app/src/lexer.rs", 13 * MIN);
        edit(&store, "src/parser.rs", 13 * MIN + 1);
        run(&store, "cargo test -q", true, 14 * MIN);
        assert_eq!(
            offer(15 * MIN).expect("offered"),
            format!(
                "CSM lesson offer: \"cd app && cargo test -q 2>&1 | tail -3\" failed 2 times, first 5m ago, and passed \
                 after changes to parser.rs and lexer.rs. It failed with: \"running 12 tests {panic}\". If what was \
                 wrong would cost a new session the same time, save it with csm_save kind \"lesson\": what failed, \
                 why, and what fixed it, in a sentence or two that names the file. If it was only a slip, say so in \
                 one line. Either way, do not repeat your reply."
            )
        );
        assert!(offer(16 * MIN).is_none(), "once");

        // An episode no turn end has asked about yet is still offered.
        run(&store, "npm test", false, 20 * MIN);
        edit(&store, "src/app.js", 21 * MIN);
        run(&store, "npm test", true, 22 * MIN);
        run(&store, "git push", true, 23 * MIN);
        let reason = offer(24 * MIN).expect("offered");
        assert!(
            reason.starts_with("CSM lesson offer: \"npm test\" failed 4m ago and passed after changes to app.js. If")
        );

        // A session that saved something after the failure has kept what it wanted.
        run(&store, "npm test", false, 30 * MIN);
        edit(&store, "src/app.js", 31 * MIN);
        record(&store, "save", "csm_save", None, 32 * MIN);
        run(&store, "npm test", true, 33 * MIN);
        assert!(offer(34 * MIN).is_none());
    }

    #[test]
    fn two_lines_that_show_the_same_recipe_command_are_runs_of_it() {
        let store = Store::open_in_memory().unwrap();
        let shows = |command: &str, ok: bool, at: i64| {
            let e = record(&store, "prompt", "", None, 0);
            let run = NewEvent { kind: "test".into(), summary: format!("Run: {command}"), ok: Some(ok), ..e };
            store.record_at(NewEvent { shows: vec!["cargo test".into()], ..run }, at).unwrap();
        };
        shows("cargo build && cargo test", false, MIN);
        edit(&store, "src/parser.rs", 2 * MIN);
        shows("cargo test -q --lib", true, 3 * MIN);
        let events = store.events(&EventQuery { session_id: Some("s1"), limit: 50, ..Default::default() }).unwrap();
        let events: Vec<Event> = events.into_iter().filter(|e| e.kind != "prompt").collect();
        let episode = find(&events, events.len()).expect("an episode");
        assert_eq!((episode.tries, episode.files.as_slice()), (1, ["src/parser.rs"].as_slice()));
        assert_eq!(episode.failed.summary, "Run: cargo build && cargo test");
        assert!(find(&events, 0).is_none(), "its pass is not new");

        // A subagent's runs are its own to learn from.
        let other = Store::open_in_memory().unwrap();
        let sub = |kind: &str, summary: &str, ok: Option<bool>, at: i64| {
            let e = NewEvent { agent_id: "a1".into(), ..record(&other, "prompt", "", None, 0) };
            other.record_at(NewEvent { kind: kind.into(), summary: summary.into(), ok, ..e }, at).unwrap();
        };
        sub("command", "Run: npm test", Some(false), MIN);
        edit(&other, "src/app.js", 2 * MIN);
        sub("command", "Run: npm test", Some(true), 3 * MIN);
        assert!(super::offer(&other, "claude", "s1", P, true, 4 * MIN).unwrap().is_none());
    }
}
