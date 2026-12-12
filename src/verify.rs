//! The verify recipe: what has to happen in a project before a change
//! counts as checked. One memory of kind `verify` per project, a step to a
//! line. A step written `run: cargo test` names a command the journal can
//! show ran; any other step is one only the agent can vouch for.
//!
//! The briefing shows the recipe after the project card, and the claim
//! check holds a reported result against it: the commands it names have to
//! have run after the last change, and the agent is asked about any other
//! step its reply does not speak to. Which commands a command line showed
//! is settled when the hooks record it, from the whole line.

use std::collections::BTreeSet;

use rusqlite::Connection;

use crate::capture::COMMAND_SEPARATOR;
use crate::journal::Event;
use crate::recall::terms;
use crate::store::{Memory, Store};
use crate::text::one_line;
use crate::{Error, Result};

pub const VERIFY: &str = "verify";
/// Shown in every briefing and quoted by the claim check, so it is kept
/// short; a longer one is refused rather than cut.
pub const MAX_VERIFY_BYTES: usize = 600;
const RUN: &str = "run:";
/// How the journal starts the summary of a command.
pub(crate) const RAN: &str = "Run: ";

impl Store {
    /// Adds the `shows` column to the journal, an extension next to the core
    /// schema: older binaries never name the column, so a command they
    /// record shows only what its summary does.
    pub(crate) fn init_verify(&self) -> Result<()> {
        let shows = |conn: &Connection| -> Result<bool> {
            Ok(conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('events') WHERE name = 'shows')",
                [],
                |r| r.get(0),
            )?)
        };
        if shows(&self.conn)? {
            return Ok(());
        }
        let tx = self.immediate()?;
        if !shows(&tx)? {
            tx.execute_batch("ALTER TABLE events ADD COLUMN shows TEXT NOT NULL DEFAULT ''")?;
        }
        tx.commit()?;
        Ok(())
    }
}

/// One line of a recipe.
#[derive(Debug, PartialEq, Eq)]
pub struct Step {
    /// The step as written, without a list marker.
    pub text: String,
    /// For a `run:` step, the part of a command line that shows it ran.
    pub command: Option<String>,
}

/// The steps of `recipe`, in order. Blank lines are not steps.
pub fn steps(recipe: &str) -> Vec<Step> {
    recipe
        .lines()
        .map(|line| line.trim_start_matches(['-', '*', ' ', '\t']).trim_end())
        .filter(|line| !line.is_empty())
        .map(|line| match line.get(..RUN.len()).filter(|start| start.eq_ignore_ascii_case(RUN)) {
            Some(_) => {
                let command = one_line(line[RUN.len()..].trim_matches(['`', ' ', '\t']));
                Step { text: format!("{RUN} {command}"), command: Some(command) }
            }
            None => Step { text: one_line(line), command: None },
        })
        .collect()
}

/// Refuses a recipe too long to show whole, or with a `run:` step that
/// names no command.
pub fn check(recipe: &str) -> Result<()> {
    if recipe.len() > MAX_VERIFY_BYTES {
        return Err(Error::Invalid(format!(
            "a verify recipe is at most {MAX_VERIFY_BYTES} bytes and this is {}; keep the steps that show a change \
             works and save the rest as separate memories",
            recipe.len()
        )));
    }
    for command in steps(recipe).iter().filter_map(|step| step.command.as_deref()) {
        if command.is_empty() {
            return Err(Error::Invalid(
                "a verify step that starts with run: names the command to look for, e.g. run: cargo test".into(),
            ));
        }
        if COMMAND_SEPARATOR.is_match(command) {
            return Err(Error::Invalid(format!(
                "a verify step that starts with run: names one command, and \"{command}\" is several; give each a \
                 line of its own"
            )));
        }
    }
    Ok(())
}

/// A command line as two are compared: letter case, quotes and the
/// direction of slashes aside.
pub(crate) fn plain(command: &str) -> String {
    one_line(&command.to_lowercase().replace('\\', "/").replace(['"', '\'', '`'], ""))
}

/// Whether a command line, or the journal's summary of one, shows `wanted`
/// ran: one of the line's commands has its words, in its order. So
/// `cargo test` is shown by `cd app && cargo +nightly test -q` and
/// `godot --headless` by `C:\Godot\godot.exe --headless --quit`, and neither
/// by a line that builds with cargo and tests with something else.
fn shows(line: &str, wanted: &str) -> bool {
    let wanted = plain(wanted);
    COMMAND_SEPARATOR.split(line.strip_prefix(RAN).unwrap_or(line)).map(plain).any(|command| {
        let mut rest = command.as_str();
        wanted.split(' ').all(|word| match rest.find(word) {
            Some(at) => {
                rest = &rest[at + word.len()..];
                true
            }
            None => false,
        })
    })
}

/// The commands `recipe` names that a whole command line shows ran. The
/// hooks work this out while they have the line, and the journal keeps the
/// answer with the command: its summary is only the start of the line, and
/// a line that runs every check at once is longer than that.
pub fn shown(recipe: &str, line: &str) -> Vec<String> {
    steps(recipe).into_iter().filter_map(|step| step.command).filter(|command| shows(line, command)).collect()
}

/// Whether a reply with these words already speaks to a step only the agent
/// can vouch for: it has most of the step's distinctive words. Done or not
/// done, the user has then been told.
fn speaks_to(reply: &BTreeSet<String>, step: &str) -> bool {
    let words = terms(step);
    let shared = words.intersection(reply).count();
    shared > 0 && shared >= (words.len() / 2 + 1).min(words.len())
}

/// What `recipe` asks for that neither `ran` nor `reply` accounts for, as
/// the claim check puts it to the agent. `ran` holds the commands and tests
/// run since the last change, which was to `changed`, newest first. `None`
/// when every command the recipe names ran and did not fail, and the reply
/// speaks to every other step.
pub fn unmet(recipe: &Memory, ran: &[&Event], changed: &str, reply: &str) -> Option<String> {
    let said = terms(reply);
    let (mut unrun, mut failed, mut unseen) = (Vec::new(), Vec::new(), Vec::new());
    for step in steps(&recipe.content) {
        match &step.command {
            // What the hook saw in the whole line, or, for a command recorded
            // before the recipe named this one, what its summary shows.
            Some(command) => match ran.iter().find(|e| e.shows.contains(command) || shows(&e.summary, command)) {
                None => unrun.push(format!("\"{command}\"")),
                Some(e) if e.ok == Some(false) => failed.push(format!("\"{command}\"")),
                Some(_) => {}
            },
            None if speaks_to(&said, &step.text) => {}
            None => unseen.push(format!("\"{}\"", step.text)),
        }
    }
    if unrun.is_empty() && failed.is_empty() && unseen.is_empty() {
        return None;
    }
    let mut out = format!(
        "After the last change to {changed}, the project's verify recipe (memory #{}) is not all accounted for.",
        recipe.id
    );
    for (what, steps) in [
        ("Did not run", unrun),
        ("Failed when last run", failed),
        ("CSM cannot see whether this was done, so say", unseen),
    ] {
        if !steps.is_empty() {
            out.push_str(&format!(" {what}: {}.", steps.join("; ")));
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_recipe_is_a_step_to_a_line_and_run_names_a_command() {
        let recipe = "run: cargo test -q\n\n- RUN:  `csm.exe  --db`\n  * Install the build and  watch one briefing\n";
        let found = steps(recipe);
        assert_eq!(
            found.iter().map(|s| (s.text.as_str(), s.command.as_deref())).collect::<Vec<_>>(),
            [
                ("run: cargo test -q", Some("cargo test -q")),
                ("run: csm.exe --db", Some("csm.exe --db")),
                ("Install the build and watch one briefing", None),
            ]
        );
        assert!(check(recipe).is_ok());
        let empty = check("run: cargo test\nrun:").unwrap_err().to_string();
        assert!(empty.contains("names the command to look for"), "{empty}");
        let several = check("run: cargo build && cargo test").unwrap_err().to_string();
        assert!(several.contains("\"cargo build && cargo test\" is several"), "{several}");
        let long = check(&"a".repeat(MAX_VERIFY_BYTES + 1)).unwrap_err().to_string();
        assert!(long.contains("at most 600 bytes and this is 601"), "{long}");
    }

    #[test]
    fn a_command_shows_a_step_when_it_has_the_steps_words_in_order() {
        let build = r#"Run: & "C:\work\app\target\release\CSM.exe" --db C:\tmp\copy.db brief"#;
        assert!(shows(build, "csm.exe --db"));
        assert!(shows(build, "csm --db"), "a word may be part of one");
        assert!(shows(build, "target/release/csm.exe brief"));
        assert!(!shows(build, "brief --db"), "in the step's order");
        assert!(shows("Run: cd app && cargo  +nightly test -q (background)", "cargo test"));
        assert!(shows("Run: cargo test 2>&1 | tail -60", "cargo test"));
        assert!(!shows("Run: cargo build", "cargo test"));
        assert!(!shows("Run: cargo build && npm test", "cargo test"), "within one command of the line");
        assert!(!shows("Run: cargo build", "run"), "the journal's own word is not part of the command");
    }

    #[test]
    fn a_whole_line_shows_every_recipe_command_it_ran() {
        let recipe = "run: cargo test\nrun: cargo clippy\nLoad level 2 and walk to the exit\nrun: fmt --check";
        let line = "cd app && cargo test -q 2>&1 | tail -3\ncargo fmt -- --check";
        assert_eq!(shown(recipe, line), ["cargo test", "fmt --check"]);
        assert!(shown(recipe, "cargo build").is_empty());
        assert!(shown(recipe, "cargo\ntest").is_empty(), "a line break ends a command");
        assert!(shown("Load level 2 and walk to the exit", line).is_empty(), "no step names a command");
    }

    #[test]
    fn the_column_is_added_to_a_journal_made_before_it() {
        let store = Store::open_in_memory().unwrap();
        store.conn.execute_batch("ALTER TABLE events DROP COLUMN shows").unwrap();
        store.init_verify().unwrap();
        store.init_verify().unwrap();
        store.conn.query_row("SELECT COUNT(shows) FROM events", [], |r| r.get::<_, i64>(0)).unwrap();
    }

    #[test]
    fn a_reply_speaks_to_a_step_when_it_has_most_of_its_words() {
        let step = "Load level 2 and walk to the exit";
        let said = |reply: &str| speaks_to(&terms(reply), step);
        assert!(said("I loaded level 2 and walked to the exit: the door opens."));
        assert!(said("Nobody has loaded a level and walked it since."), "not done is said too");
        assert!(!said("Fixed the level loader: level 2 now loads."), "two of its four words");
        assert!(!said("All 12 checks pass."));
        assert!(!speaks_to(&terms("do it"), "Do it"), "a step with no word of its own is always asked about");
    }
}
