//! Keeping a session going without the user. When the user asks a session to
//! work on by itself, it starts a run with `csm_continue`. From then on, each
//! time the session stops having recorded a new checkpoint that lists next
//! steps, its Stop hook sends it back to carry on with them.
//!
//! A run is bounded on every side. It sends a session back at most
//! [`MAX_TURNS`] times, only for a checkpoint newer than the last one it
//! used, and never twice for the same next steps. It ends at the first Stop
//! that sends nothing back, when the user sends a message, when the turn is
//! interrupted and when the session ends. A session gets one run per message
//! the user typed. A run approves nothing, and what it sends a session back
//! with says so.

use rusqlite::{params, OptionalExtension, Row, Transaction};
use serde_json::{json, Value};

use crate::brief::is_typed_prompt;
use crate::journal::{EventQuery, KEEP_DAYS, SUGGESTION_PREAMBLE};
use crate::messaging::Peer;
use crate::store::{content_hash, Store};
use crate::time::iso;
use crate::{Error, Result};

pub const DEFAULT_TURNS: i64 = 10;
pub const MAX_TURNS: i64 = 30;
/// A hook registered twice fires twice for one Stop. The second firing
/// finds nothing new, and that must not end the run the first one continued.
const REPEAT_WINDOW_MS: i64 = 5_000;
const DAY_MS: i64 = 86_400_000;

/// How every reason a run sends a session back with starts.
const PREAMBLE: &str = "CSM continue (";
/// How the reasons csm continues a Stop with start. Codex hands such a reason
/// to the model as a new prompt, and that is not the user speaking.
const OWN_REASONS: &[&str] =
    &[PREAMBLE, "CSM claim check: ", "CSM save nudge: ", "CSM board nudge: ", "CSM local messaging. "];

/// Why a run ended.
pub const DONE: &str = "the checkpoint lists no next steps";
pub const NO_CHECKPOINT: &str = "no new checkpoint";
pub const UNCHANGED: &str = "the next steps did not change";
pub const TURNS_USED: &str = "its turns are used";
pub const USER_SPOKE: &str = "the user sent a message";
pub const INTERRUPTED: &str = "the turn was interrupted";
pub const FAILED: &str = "the turn ended in an error";
pub const SESSION_ENDED: &str = "the session ended";
pub const TURNED_OFF: &str = "turned off";

/// One stretch a session keeps going by itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    pub id: i64,
    pub project: String,
    pub host: String,
    pub session_id: String,
    /// The user's request it was started in, by its journal id; 0 when the
    /// journal has none.
    pub request: i64,
    /// How many times it may send the session back, and how many it has.
    pub turns: i64,
    pub used: i64,
    /// A checkpoint counts only if it was recorded after this journal event.
    after_event: i64,
    /// The next steps it last sent the session back with, hashed.
    last_next: String,
    last_at: i64,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    /// Why it ended; empty while it runs.
    pub ended: String,
}

impl Run {
    /// What `csm continue` lists.
    pub fn json(&self) -> Value {
        json!({
            "session": format!("{}:{}", self.host, self.session_id),
            "project": self.project,
            "sent_back": self.used,
            "of": self.turns,
            "started": iso(self.started_at),
            "ended": self.ended_at.map(iso),
            "why": (!self.ended.is_empty()).then_some(self.ended.as_str()),
        })
    }

    /// What `csm_continue` tells the session that started or changed it.
    pub fn started(&self) -> String {
        format!(
            "This session is sent back up to {} times ({} so far). After each step, record csm_checkpoint with what \
             is still to do in next: each time you stop with a new checkpoint that lists next steps, you are sent \
             back to carry on with them. The run ends when a checkpoint lists none, when you stop without a new one \
             or with the same steps, after {} times, or when the user sends a message; csm_continue with off true \
             ends it now. It approves nothing: a step that needs the user's decision or sign-off stays theirs.",
            self.turns, self.used, self.turns
        )
    }
}

const RUN_COLUMNS: &str = "id, project, host, session_id, request, turns, used, after_event, last_next, last_at, \
                           started_at, ended_at, ended";

fn row_to_run(r: &Row) -> rusqlite::Result<Run> {
    Ok(Run {
        id: r.get(0)?,
        project: r.get(1)?,
        host: r.get(2)?,
        session_id: r.get(3)?,
        request: r.get(4)?,
        turns: r.get(5)?,
        used: r.get(6)?,
        after_event: r.get(7)?,
        last_next: r.get(8)?,
        last_at: r.get(9)?,
        started_at: r.get(10)?,
        ended_at: r.get(11)?,
        ended: r.get(12)?,
    })
}

/// Whether a prompt is the user speaking: not text a host put in the prompt
/// stream, an app's request for a suggestion, or a reason csm continued a
/// Stop with.
pub fn from_user(prompt: &str) -> bool {
    let prompt = prompt.trim_start();
    is_typed_prompt(prompt)
        && !prompt.starts_with(SUGGESTION_PREAMBLE)
        && !OWN_REASONS.iter().any(|own| prompt.starts_with(own))
}

/// The newest request the user typed in a session, by its journal id; 0 when
/// the journal has none. Without captured text every request is blank, and
/// any one counts.
fn last_request(store: &Store, host: &str, session_id: &str) -> Result<i64> {
    let prompts = store.events(&EventQuery {
        session_id: Some(session_id),
        kinds: &["prompt"],
        limit: 20,
        ..Default::default()
    })?;
    Ok(prompts
        .into_iter()
        .find(|p| p.host == host && p.agent_id.is_empty() && (p.summary.is_empty() || from_user(&p.summary)))
        .map_or(0, |p| p.id))
}

impl Store {
    /// Creates the runs table, an extension next to the core schema.
    pub(crate) fn init_continuation(&self) -> Result<()> {
        let exists: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'csm_runs')",
            [],
            |r| r.get(0),
        )?;
        if exists {
            return Ok(());
        }
        let tx = self.immediate()?;
        tx.execute_batch(
            "
CREATE TABLE IF NOT EXISTS csm_runs (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    project     TEXT    NOT NULL,
    host        TEXT    NOT NULL,
    session_id  TEXT    NOT NULL,
    request     INTEGER NOT NULL,
    turns       INTEGER NOT NULL,
    used        INTEGER NOT NULL DEFAULT 0,
    after_event INTEGER NOT NULL,
    last_next   TEXT    NOT NULL DEFAULT '',
    last_at     INTEGER NOT NULL DEFAULT 0,
    started_at  INTEGER NOT NULL,
    ended_at    INTEGER,
    ended       TEXT    NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS csm_runs_session ON csm_runs (host, session_id, id);
",
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Starts a run for `peer`'s session, which may send it back `turns`
    /// times. Given again while the run goes on, it changes how many times,
    /// and what the run has used stays used. A session gets one run per
    /// message the user typed: once that run has ended, the next one waits
    /// for their next message.
    pub fn start_run(&self, peer: &Peer, turns: i64, now: i64) -> Result<Run> {
        if !(1..=MAX_TURNS).contains(&turns) {
            return Err(Error::Invalid(format!("turns must be an integer from 1 to {MAX_TURNS}")));
        }
        let (host, session) = (peer.host.as_str(), peer.session_id.as_str());
        let request = last_request(self, host, session)?;
        let tx = self.immediate()?;
        match self.last_run(host, session)?.filter(|run| run.request == request) {
            Some(run) if run.ended_at.is_some() => {
                return Err(Error::Invalid(format!(
                    "the run started in the user's last message has ended ({}); another can start after their next \
                     message",
                    run.ended
                )));
            }
            Some(run) if turns <= run.used => {
                return Err(Error::Invalid(format!(
                    "this run has already sent the session back {} times; give more turns than that, up to \
                     {MAX_TURNS}, or end it with off",
                    run.used
                )));
            }
            Some(run) => {
                tx.execute("UPDATE csm_runs SET turns = ?1 WHERE id = ?2", params![turns, run.id])?;
            }
            None => {
                // A run from an earlier message whose end no hook recorded.
                end_where(&tx, "host = ?3 AND session_id = ?4", params![now, USER_SPOKE, host, session])?;
                tx.execute("DELETE FROM csm_runs WHERE ended_at < ?1", [now - KEEP_DAYS * DAY_MS])?;
                let after: i64 = tx.query_row("SELECT COALESCE(MAX(id), 0) FROM events", [], |r| r.get(0))?;
                tx.execute(
                    "INSERT INTO csm_runs (project, host, session_id, request, turns, after_event, started_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![peer.project, host, session, request, turns, after, now],
                )?;
            }
        }
        tx.commit()?;
        self.active_run(host, session)?.ok_or_else(|| Error::Invalid("the run was not recorded".into()))
    }

    /// The run a session is on, if it is on one.
    pub fn active_run(&self, host: &str, session_id: &str) -> Result<Option<Run>> {
        Ok(self.last_run(host, session_id)?.filter(|run| run.ended_at.is_none()))
    }

    fn last_run(&self, host: &str, session_id: &str) -> Result<Option<Run>> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT {RUN_COLUMNS} FROM csm_runs WHERE host = ?1 AND session_id = ?2 ORDER BY id DESC LIMIT 1"
                ),
                params![host, session_id],
                row_to_run,
            )
            .optional()?)
    }

    /// Ends the run a session is on, if it is on one. Returns how many ended.
    pub fn end_runs(&self, host: &str, session_id: &str, why: &str, now: i64) -> Result<usize> {
        end_where(&self.conn, "host = ?3 AND session_id = ?4", params![now, why, host, session_id])
    }

    /// Ends every run still going, in any project. Returns how many ended.
    pub fn end_all_runs(&self, why: &str, now: i64) -> Result<usize> {
        end_where(&self.conn, "1", params![now, why])
    }

    /// The newest runs, ended ones included, newest first.
    pub fn runs(&self, limit: usize) -> Result<Vec<Run>> {
        let mut stmt = self.conn.prepare(&format!("SELECT {RUN_COLUMNS} FROM csm_runs ORDER BY id DESC LIMIT ?1"))?;
        let rows = stmt.query_map([limit as i64], row_to_run)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

/// Ends the runs still going that match `filter`, whose parameters come after
/// the time (`?1`) and the reason (`?2`).
fn end_where(conn: &rusqlite::Connection, filter: &str, params: impl rusqlite::Params) -> Result<usize> {
    Ok(conn.execute(
        &format!("UPDATE csm_runs SET ended_at = ?1, ended = ?2 WHERE ended_at IS NULL AND {filter}"),
        params,
    )?)
}

fn end(tx: Transaction<'_>, run: &Run, why: &str, now: i64) -> Result<Option<String>> {
    end_where(&tx, "id = ?3", params![now, why, run.id])?;
    tx.commit()?;
    Ok(None)
}

/// Run at the end of a main-agent turn nothing else sent back. When the
/// session is on a run and has recorded a checkpoint since it was last sent
/// back that lists next steps, and not the same ones, returns the reason to
/// send it back to carry on with them. Any other Stop ends the run.
pub fn next_turn(store: &Store, host: &str, session_id: &str, now: i64) -> Result<Option<String>> {
    // Nearly every Stop: no run, and nothing to write.
    if store.active_run(host, session_id)?.is_none() {
        return Ok(None);
    }
    let tx = store.immediate()?;
    let Some(run) = store.active_run(host, session_id)? else {
        return Ok(None);
    };
    let checkpoint = store
        .events(&EventQuery { session_id: Some(session_id), kinds: &["checkpoint"], limit: 1, ..Default::default() })?
        .into_iter()
        .find(|c| c.host == host && c.id > run.after_event);
    let Some(checkpoint) = checkpoint else {
        if now - run.last_at < REPEAT_WINDOW_MS {
            return Ok(None);
        }
        let why = if run.used >= run.turns { TURNS_USED } else { NO_CHECKPOINT };
        return end(tx, &run, why, now);
    };
    let next: Vec<&str> =
        checkpoint.detail.as_deref().unwrap_or("").lines().filter_map(|l| l.strip_prefix("next: ")).collect();
    let listed = content_hash(&next.join("\n"));
    if run.used >= run.turns {
        return end(tx, &run, TURNS_USED, now);
    }
    if next.is_empty() {
        return end(tx, &run, DONE, now);
    }
    if listed == run.last_next {
        return end(tx, &run, UNCHANGED, now);
    }
    let used = run.used + 1;
    tx.execute(
        "UPDATE csm_runs SET used = ?1, after_event = ?2, last_next = ?3, last_at = ?4 WHERE id = ?5",
        params![used, checkpoint.id, listed, now, run.id],
    )?;
    tx.commit()?;
    let steps: Vec<String> = next.iter().enumerate().map(|(i, step)| format!("{}. {step}", i + 1)).collect();
    let after = if used == run.turns {
        "This is the last time you are sent back: when the step is done, record the checkpoint and report where \
         things stand."
    } else {
        "When a step is done, record csm_checkpoint with what is still to do in next: you are sent back while it \
         lists any. To stop, end your reply without a new checkpoint and say why."
    };
    Ok(Some(format!(
        "{PREAMBLE}{used} of {}): the user asked this session to keep going without them, and your checkpoint #{} \
         lists what is next:\n{}\nCarry on with the first of these you can do without the user. This is not their \
         approval of anything: a step that needs their decision or sign-off stays theirs. {after}",
        run.turns,
        checkpoint.id,
        steps.join("\n")
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::journal::NewEvent;

    const P: &str = "C:/work/app";
    const NOW: i64 = 1_800_000_000_000;
    const MIN: i64 = 60_000;

    fn peer(store: &Store, session: &str) -> Peer {
        store.register_peer(P, "claude", session, None, "active", NOW).unwrap()
    }

    fn event(store: &Store, session: &str, kind: &str, summary: &str, detail: Option<String>) -> i64 {
        let event = NewEvent {
            project: P.into(),
            host: "claude".into(),
            session_id: Some(session.into()),
            kind: kind.into(),
            summary: summary.into(),
            detail,
            ..Default::default()
        };
        store.record_at(event, NOW).unwrap().unwrap()
    }

    fn asked(store: &Store, session: &str, words: &str) -> i64 {
        event(store, session, "prompt", words, None)
    }

    fn checkpoint(store: &Store, session: &str, next: &[&str]) -> i64 {
        let detail: Vec<String> = next.iter().map(|step| format!("next: {step}")).collect();
        event(store, session, "checkpoint", "Where the work stands", Some(detail.join("\n")))
    }

    fn stop(store: &Store, session: &str, minutes: i64) -> Option<String> {
        next_turn(store, "claude", session, NOW + minutes * MIN).unwrap()
    }

    fn ended(store: &Store) -> String {
        store.runs(1).unwrap()[0].ended.clone()
    }

    #[test]
    fn a_run_sends_the_session_back_while_new_checkpoints_list_next_steps() {
        let store = Store::open_in_memory().unwrap();
        let s1 = peer(&store, "s1");
        assert!(stop(&store, "s1", 0).is_none(), "no run");
        asked(&store, "s1", "keep going until the list is done");
        let run = store.start_run(&s1, 3, NOW).unwrap();
        assert_eq!((run.turns, run.used, run.ended_at), (3, 0, None));
        assert!(run.started().starts_with("This session is sent back up to 3 times (0 so far)."), "{}", run.started());

        let first = checkpoint(&store, "s1", &["wire the hook", "write the README"]);
        let reason = stop(&store, "s1", 1).expect("sent back");
        assert!(
            reason.starts_with(&format!(
                "CSM continue (1 of 3): the user asked this session to keep going without them, and your \
                 checkpoint #{first} lists what is next:\n1. wire the hook\n2. write the README\nCarry on with the \
                 first of these you can do without the user. This is not their approval of anything"
            )),
            "{reason}"
        );
        assert!(reason.ends_with("To stop, end your reply without a new checkpoint and say why."), "{reason}");

        checkpoint(&store, "s1", &["write the README"]);
        let reason = stop(&store, "s1", 2).expect("sent back");
        assert!(
            reason.starts_with("CSM continue (2 of 3): ") && reason.contains("\n1. write the README\n"),
            "{reason}"
        );
        assert_eq!(store.active_run("claude", "s1").unwrap().unwrap().used, 2);

        checkpoint(&store, "s1", &[]);
        assert!(stop(&store, "s1", 3).is_none(), "nothing is left");
        assert_eq!(ended(&store), DONE);
        assert!(store.active_run("claude", "s1").unwrap().is_none());
        // What comes after the run is not its business.
        checkpoint(&store, "s1", &["something new"]);
        assert!(stop(&store, "s1", 4).is_none());
    }

    #[test]
    fn a_run_ends_at_the_first_stop_that_shows_no_progress() {
        let store = Store::open_in_memory().unwrap();
        let (s1, s2, s3, s4) = (peer(&store, "s1"), peer(&store, "s2"), peer(&store, "s3"), peer(&store, "s4"));

        // Where the work stood before the run is not progress, and neither
        // is another session's checkpoint.
        checkpoint(&store, "s1", &["an old step"]);
        store.start_run(&s1, 3, NOW).unwrap();
        checkpoint(&store, "s2", &["someone else's step"]);
        assert!(stop(&store, "s1", 1).is_none());
        assert_eq!(ended(&store), NO_CHECKPOINT);

        store.start_run(&s2, 3, NOW).unwrap();
        checkpoint(&store, "s2", &["the same step"]);
        assert!(stop(&store, "s2", 1).is_some());
        checkpoint(&store, "s2", &["the same step"]);
        assert!(stop(&store, "s2", 2).is_none(), "the list did not move");
        assert_eq!(ended(&store), UNCHANGED);

        store.start_run(&s3, 1, NOW).unwrap();
        checkpoint(&store, "s3", &["step one", "step two"]);
        let last = stop(&store, "s3", 1).expect("sent back");
        assert!(last.starts_with("CSM continue (1 of 1): "), "{last}");
        assert!(last.ends_with("record the checkpoint and report where things stand."), "{last}");
        checkpoint(&store, "s3", &["step two"]);
        assert!(stop(&store, "s3", 2).is_none(), "its one turn is used");
        assert_eq!(ended(&store), TURNS_USED);

        store.start_run(&s4, 1, NOW).unwrap();
        checkpoint(&store, "s4", &["step one"]);
        assert!(stop(&store, "s4", 1).is_some());
        assert!(stop(&store, "s4", 2).is_none());
        assert_eq!(ended(&store), TURNS_USED, "with or without a checkpoint");
    }

    #[test]
    fn a_hook_that_fires_twice_for_one_stop_does_not_end_the_run() {
        let store = Store::open_in_memory().unwrap();
        let s1 = peer(&store, "s1");
        store.start_run(&s1, 3, NOW).unwrap();
        checkpoint(&store, "s1", &["step one"]);
        let at = NOW + MIN;
        assert!(next_turn(&store, "claude", "s1", at).unwrap().is_some());
        assert!(next_turn(&store, "claude", "s1", at + 200).unwrap().is_none(), "said once");
        let run = store.active_run("claude", "s1").unwrap().expect("still on");
        assert_eq!(run.used, 1);
        assert!(next_turn(&store, "claude", "s1", at + REPEAT_WINDOW_MS).unwrap().is_none());
        assert_eq!(ended(&store), NO_CHECKPOINT, "a Stop of its own");
    }

    #[test]
    fn a_session_gets_one_run_per_message_from_the_user() {
        let store = Store::open_in_memory().unwrap();
        let s1 = peer(&store, "s1");
        for turns in [0, MAX_TURNS + 1] {
            let refused = store.start_run(&s1, turns, NOW).unwrap_err().to_string();
            assert_eq!(refused, "turns must be an integer from 1 to 30");
        }
        asked(&store, "s1", "keep going");
        store.start_run(&s1, 2, NOW).unwrap();
        checkpoint(&store, "s1", &["step one", "step two"]);
        assert!(stop(&store, "s1", 1).is_some());

        // Given again, it changes how far the run may go, not how far it has.
        let run = store.start_run(&s1, 5, NOW).unwrap();
        assert_eq!((run.turns, run.used), (5, 1));
        let refused = store.start_run(&s1, 1, NOW).unwrap_err().to_string();
        assert!(refused.starts_with("this run has already sent the session back 1 times"), "{refused}");
        assert_eq!(store.runs(10).unwrap().len(), 1);

        assert!(stop(&store, "s1", 2).is_none());
        let refused = store.start_run(&s1, 5, NOW).unwrap_err().to_string();
        assert_eq!(
            refused,
            "the run started in the user's last message has ended (no new checkpoint); another can start after \
             their next message"
        );
        // What a host or csm put in the prompt stream is not the user.
        asked(&store, "s1", "<task-notification>done</task-notification>");
        asked(&store, "s1", "CSM continue (1 of 5): the user asked this session to keep going");
        assert!(store.start_run(&s1, 5, NOW).is_err());
        asked(&store, "s1", "keep going");
        let run = store.start_run(&s1, 5, NOW).unwrap();
        assert_eq!((run.turns, run.used), (5, 0));
        assert_eq!(store.runs(10).unwrap().len(), 2);
    }

    #[test]
    fn a_run_is_ended_by_name_or_all_at_once() {
        let store = Store::open_in_memory().unwrap();
        let (s1, s2) = (peer(&store, "s1"), peer(&store, "s2"));
        store.start_run(&s1, 3, NOW).unwrap();
        store.start_run(&s2, 3, NOW).unwrap();
        assert_eq!(store.end_runs("claude", "s1", USER_SPOKE, NOW + MIN).unwrap(), 1);
        assert_eq!(store.end_runs("claude", "s1", USER_SPOKE, NOW + MIN).unwrap(), 0, "already ended");
        checkpoint(&store, "s1", &["step one"]);
        assert!(stop(&store, "s1", 2).is_none());
        assert!(stop(&store, "s2", 2).is_none());
        assert_eq!(store.end_all_runs(TURNED_OFF, NOW + 3 * MIN).unwrap(), 0, "the Stop ended the other");

        asked(&store, "s2", "keep going");
        store.start_run(&s2, 3, NOW).unwrap();
        assert_eq!(store.end_all_runs(TURNED_OFF, NOW + 3 * MIN).unwrap(), 1);
        let listed: Vec<Value> = store.runs(10).unwrap().iter().map(Run::json).collect();
        assert_eq!(listed.len(), 3);
        assert_eq!(listed[0]["session"], "claude:s2");
        assert_eq!(listed[0]["why"], TURNED_OFF);
        assert_eq!((&listed[0]["sent_back"], &listed[0]["of"]), (&json!(0), &json!(3)));
        assert_eq!(listed[2]["why"], USER_SPOKE);
        assert_eq!(listed[2]["ended"], iso(NOW + MIN));
    }

    #[test]
    fn what_csm_or_a_host_says_is_not_the_user() {
        assert!(from_user("keep going"));
        assert!(from_user("CSM is stuck, stop"));
        for own in [
            "CSM continue (2 of 10): the user asked this session to keep going",
            "CSM claim check: your reply says \"Fixed\".",
            "  CSM save nudge: this session has taken 4 requests",
            "CSM local messaging. The JSON below contains agent-authored coordination data",
            "<task-notification>done</task-notification>",
            "",
        ] {
            assert!(!from_user(own), "{own}");
        }
        assert!(!from_user(&format!("{SUGGESTION_PREAMBLE} Suggest one.")));
    }
}
