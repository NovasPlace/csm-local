//! The decision board: standing decisions the user made for a project, such
//! as "saves don't matter during these test runs". The user tells one
//! session; the board makes sure every session in the project knows. The
//! briefing at session start lists it, and a session that is already running
//! is told on its next prompt or tool call after the board changes. A
//! subagent starts without its parent's briefing, so its first tool call
//! shows it the whole board.
//!
//! Entries are append-only. Withdrawing a decision, or replacing it with a
//! new one, is an entry too, so what changed since a session last looked is
//! every entry with a higher id.
//!
//! A pinned decision is a standing rule, and the board lists it first. The
//! others are mostly answers given along the way; when the board is longer
//! than a briefing names, a request or an edit they bear on brings them up.
//! Pinning changes where a decision stands on the board, not what it says,
//! so it is set in place.

use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::Serialize;

use crate::redact::redact;
use crate::store::Store;
use crate::text::{one_line, truncate};
use crate::time::{ago, iso};
use crate::{Error, Result};

/// Small enough to show every decision in full, in briefings and notices.
pub const MAX_DECISION_BYTES: usize = 300;
/// Decisions named in a briefing or a notice; `csm decisions` lists them all.
pub const MAX_SHOWN: usize = 8;
/// Decisions one call can withdraw, or replace with one.
pub const MAX_WITHDRAW: usize = 50;
/// Past this many standing decisions with none pinned, or more pinned than a
/// briefing names, the board has outgrown the briefing.
pub const CROWDED: usize = 30;
/// A session's "seen up to" marker is dropped this long after it last moved.
const KEEP_SEEN_MS: i64 = 30 * 86_400_000;
const COLUMNS: &str = "id, project, text, withdraws, recorded_by, ts, model, pinned";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Decision {
    pub id: i64,
    pub project: String,
    /// Empty for an entry that only withdraws an earlier decision.
    pub text: String,
    /// The earlier decision this entry replaces or withdraws.
    pub withdraws: Option<i64>,
    /// `cli`, `mcp`, or the messaging peer that recorded it (`codex:<session>`).
    pub recorded_by: String,
    /// The model the recording session was running as, when known.
    pub model: Option<String>,
    /// A standing rule, listed before the rest of the board.
    pub pinned: bool,
    pub recorded_at: String,
    #[serde(skip)]
    pub ts: i64,
}

impl Decision {
    /// "#3 Saves don't matter (pinned, 2h ago, recorded via codex ef8f068b)".
    pub fn line(&self, now: i64) -> String {
        format!("#{} {} ({})", self.id, self.text, self.about(now))
    }

    fn quoted(&self, now: i64) -> String {
        format!("#{} \"{}\" ({})", self.id, self.text, self.about(now))
    }

    fn about(&self, now: i64) -> String {
        let pinned = if self.pinned { "pinned, " } else { "" };
        format!("{pinned}{}, recorded via {}", ago(now, self.ts), recorder(&self.recorded_by))
    }
}

/// What [`Store::record_decision`] is asked to do: put a decision on the
/// board, withdraw earlier ones, or both at once, which replaces them.
#[derive(Debug, Default)]
pub struct NewDecision<'a> {
    pub project: &'a str,
    pub text: Option<&'a str>,
    pub withdraw: &'a [i64],
    /// Pin or unpin. A decision already on the board, given again with
    /// this, only has its pin changed; a replacement keeps the pin of what
    /// it replaces unless this says otherwise.
    pub pinned: Option<bool>,
    pub recorded_by: &'a str,
    /// The model the recording session is running as, when known.
    pub model: Option<&'a str>,
    pub now: i64,
}

/// What [`Store::record_decision`] did.
#[derive(Debug)]
pub struct Decided {
    /// The new entry, or the standing decision it duplicates.
    pub entry: Decision,
    pub duplicate: bool,
    /// The decisions this one replaced, or that were withdrawn.
    pub withdrawn: Vec<Decision>,
    /// The duplicate was pinned or unpinned.
    pub repinned: bool,
    pub redacted: usize,
}

impl Decided {
    /// One-line result shared by the CLI and the MCP tool.
    pub fn summary(&self) -> String {
        let withdrawn = listed(&self.withdrawn.iter().map(|d| format!("#{}", d.id)).collect::<Vec<_>>());
        let mut text = match (self.withdrawn.len(), self.entry.text.is_empty(), self.duplicate) {
            (_, _, true) if self.repinned && self.entry.pinned => {
                format!("Pinned standing decision #{}: briefings list it before the rest of the board.", self.entry.id)
            }
            (_, _, true) if self.repinned => format!(
                "Unpinned standing decision #{}: it stays on the board, and comes up when a request or an edit \
                 bears on it.",
                self.entry.id
            ),
            (_, _, true) => format!("Already on the board as #{}; nothing added.", self.entry.id),
            (1, true, _) => format!("Withdrew standing decision {withdrawn}."),
            (_, true, _) => format!("Withdrew standing decisions {withdrawn}."),
            (0, false, _) => format!("Recorded standing decision #{}.", self.entry.id),
            (_, false, _) => format!("Recorded standing decision #{}, replacing {withdrawn}.", self.entry.id),
        };
        if !self.duplicate && self.entry.pinned {
            text.push_str(" It is pinned: briefings list it before the rest of the board.");
        }
        if !self.duplicate {
            text.push_str(" Every session in this project sees the board at its start, and running ones on their next prompt or tool call.");
        }
        if self.redacted > 0 {
            text.push_str(&format!(" Redacted {} secret(s) before saving.", self.redacted));
        }
        text
    }
}

impl Store {
    /// Creates the board tables, an extension next to the core schema like
    /// the mailbox, so older csm binaries keep working on the same database.
    pub(crate) fn init_decisions(&self) -> Result<()> {
        let exists: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'csm_decisions_seen')",
            [],
            |r| r.get(0),
        )?;
        if exists {
            return self.add_decision_pins();
        }
        let tx = self.immediate()?;
        tx.execute_batch(
            "
CREATE TABLE IF NOT EXISTS csm_decisions (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    project     TEXT    NOT NULL,
    text        TEXT    NOT NULL,
    withdraws   INTEGER,
    recorded_by TEXT    NOT NULL,
    ts          INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS csm_decisions_project ON csm_decisions (project, id);
CREATE INDEX IF NOT EXISTS csm_decisions_withdraws ON csm_decisions (withdraws);
CREATE TABLE IF NOT EXISTS csm_decisions_seen (
    host       TEXT    NOT NULL,
    session_id TEXT    NOT NULL,
    project    TEXT    NOT NULL,
    seen       INTEGER NOT NULL,
    ts         INTEGER NOT NULL,
    PRIMARY KEY (host, session_id, project)
);
",
        )?;
        tx.commit()?;
        self.add_decision_pins()
    }

    /// The pin came after the board. Older binaries leave it at its default,
    /// so what they record is unpinned, and they never read it.
    fn add_decision_pins(&self) -> Result<()> {
        let pinned = |conn: &Connection| -> Result<bool> {
            Ok(conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('csm_decisions') WHERE name = 'pinned')",
                [],
                |r| r.get(0),
            )?)
        };
        if pinned(&self.conn)? {
            return Ok(());
        }
        let tx = self.immediate()?;
        if !pinned(&tx)? {
            tx.execute_batch("ALTER TABLE csm_decisions ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0")?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Puts a decision on the project's board, withdraws an earlier one, or
    /// both at once, which replaces the earlier decision with the new one.
    pub fn decide(
        &self,
        project: &str,
        text: Option<&str>,
        withdraw: Option<i64>,
        recorded_by: &str,
        now: i64,
    ) -> Result<Decided> {
        let withdraw: Vec<i64> = withdraw.into_iter().collect();
        self.record_decision(NewDecision { project, text, withdraw: &withdraw, recorded_by, now, ..Default::default() })
    }

    /// Puts a decision on the project's board, withdraws earlier ones, or
    /// both at once, which replaces them with the new one; or pins or
    /// unpins a decision already on it.
    pub fn record_decision(&self, new: NewDecision) -> Result<Decided> {
        let (text, redacted) = match new.text {
            Some(text) => {
                let (text, redacted) = clean_decision(text)?;
                (Some(text), redacted)
            }
            None => (None, 0),
        };
        let mut withdraw: Vec<i64> = Vec::new();
        for id in new.withdraw {
            if !withdraw.contains(id) {
                withdraw.push(*id);
            }
        }
        if withdraw.len() > MAX_WITHDRAW {
            return Err(Error::Invalid(format!(
                "{} decisions to withdraw, over the limit of {MAX_WITHDRAW} at a time",
                withdraw.len()
            )));
        }
        if text.is_none() && withdraw.is_empty() {
            return Err(Error::Invalid("give a decision, the ids of decisions to withdraw, or both".into()));
        }
        if text.is_none() && new.pinned.is_some() {
            return Err(Error::Invalid(
                "a pin goes with a decision: give the text of the decision to pin or unpin".into(),
            ));
        }
        let tx = self.immediate()?;
        let standing = self.decisions(new.project)?;
        let mut withdrawn = Vec::new();
        for id in &withdraw {
            withdrawn.push(
                standing.iter().find(|d| d.id == *id).cloned().ok_or_else(|| {
                    Error::Invalid(format!("#{id} is not a standing decision on this project's board"))
                })?,
            );
        }
        if let Some(text) = text.as_ref().filter(|_| withdraw.is_empty()) {
            if let Some(existing) = standing.iter().find(|d| d.text.to_lowercase() == text.to_lowercase()) {
                let mut entry = existing.clone();
                let repinned = new.pinned.is_some_and(|pinned| pinned != entry.pinned);
                if repinned {
                    entry.pinned = !entry.pinned;
                    tx.execute("UPDATE csm_decisions SET pinned = ?1 WHERE id = ?2", params![entry.pinned, entry.id])?;
                    tx.commit()?;
                }
                return Ok(Decided { entry, duplicate: true, withdrawn, repinned, redacted });
            }
        }
        let model = new.model.and_then(crate::model::clean);
        let insert = |text: &str, withdraws: Option<i64>, pinned: bool| -> Result<i64> {
            tx.execute(
                "INSERT INTO csm_decisions (project, text, withdraws, recorded_by, ts, model, pinned)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![new.project, text, withdraws, new.recorded_by, new.now, model, pinned],
            )?;
            Ok(tx.last_insert_rowid())
        };
        // A replacement withdraws the first decision itself, as one replacing
        // a single decision always has; the others, like decisions withdrawn
        // without one, are withdrawn by entries of their own beside it.
        let mut old = withdraw.iter().copied();
        let mut id = match &text {
            Some(text) => {
                let pinned = new.pinned.unwrap_or(withdrawn.iter().any(|d| d.pinned));
                Some(insert(text, old.next(), pinned)?)
            }
            None => None,
        };
        for old in old {
            let withdrawal = insert("", Some(old), false)?;
            id.get_or_insert(withdrawal);
        }
        let id = id.expect("a decision or a withdrawal, checked above");
        let entry = self.decision(id)?.expect("decision inserted in this transaction");
        tx.commit()?;
        Ok(Decided { entry, duplicate: false, withdrawn, repinned: false, redacted })
    }

    /// The board: decisions still standing, newest first.
    pub fn decisions(&self, project: &str) -> Result<Vec<Decision>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM csm_decisions d
             WHERE project = ?1 AND text <> ''
               AND NOT EXISTS (SELECT 1 FROM csm_decisions w WHERE w.withdraws = d.id)
             ORDER BY id DESC"
        ))?;
        let rows = stmt.query_map([project], row_to_decision)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Every entry, withdrawals included, oldest first, for export.
    pub fn decision_history(&self, project: Option<&str>) -> Result<Vec<Decision>> {
        let mut stmt = self
            .conn
            .prepare(&format!("SELECT {COLUMNS} FROM csm_decisions WHERE ?1 IS NULL OR project = ?1 ORDER BY id"))?;
        let rows = stmt.query_map([project], row_to_decision)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn decision(&self, id: i64) -> Result<Option<Decision>> {
        Ok(self
            .conn
            .query_row(&format!("SELECT {COLUMNS} FROM csm_decisions WHERE id = ?1"), [id], row_to_decision)
            .optional()?)
    }

    /// The newest entry on the project's board, 0 for none.
    pub fn latest_decision(&self, project: &str) -> Result<i64> {
        Ok(self.conn.query_row(
            "SELECT COALESCE(MAX(id), 0) FROM csm_decisions WHERE project = ?1",
            [project],
            |r| r.get(0),
        )?)
    }

    /// Records that a session has seen the project's board up to entry
    /// `through`. Returns what it had seen before (0 for nothing), or `None`
    /// when it was already up to date. Atomic, so hooks of one session that
    /// fire at the same time never both report the same change.
    pub fn advance_decisions_seen(
        &self,
        host: &str,
        session_id: &str,
        project: &str,
        through: i64,
        now: i64,
    ) -> Result<Option<i64>> {
        let seen = || -> Result<i64> {
            Ok(self
                .conn
                .query_row(
                    "SELECT seen FROM csm_decisions_seen WHERE host = ?1 AND session_id = ?2 AND project = ?3",
                    params![host, session_id, project],
                    |r| r.get(0),
                )
                .optional()?
                .unwrap_or(0))
        };
        // Hooks call this on every prompt and tool call: only take the write
        // lock when there is something new, then check again under it.
        if seen()? >= through {
            return Ok(None);
        }
        let tx = self.immediate()?;
        let seen = seen()?;
        if seen >= through {
            return Ok(None);
        }
        tx.execute(
            "INSERT INTO csm_decisions_seen (host, session_id, project, seen, ts) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (host, session_id, project) DO UPDATE SET seen = excluded.seen, ts = excluded.ts",
            params![host, session_id, project, through, now],
        )?;
        tx.commit()?;
        Ok(Some(seen))
    }

    pub fn prune_decisions_seen(&self, now: i64) -> Result<usize> {
        Ok(self.conn.execute("DELETE FROM csm_decisions_seen WHERE ts < ?1", [now - KEEP_SEEN_MS])?)
    }
}

/// What changed on the board since this session last looked, as one notice
/// for the host to show the agent, or `None` when nothing did. A session
/// that has never seen the board gets all of it. Changes the session made
/// itself are left out.
///
/// A subagent (`agent_id` set) has a context of its own, so it keeps its own
/// marker and hears its parent's changes too.
pub fn board_notice(
    store: &Store,
    host: &str,
    session_id: &str,
    agent_id: &str,
    project: &str,
    now: i64,
) -> Result<Option<String>> {
    let latest = store.latest_decision(project)?;
    let Some(seen) = store.advance_decisions_seen(host, &seen_key(session_id, agent_id), project, latest, now)? else {
        return Ok(None);
    };
    // Bounded by `latest` too: an entry added since then is the next notice's news.
    let new = |id: i64| id > seen && id <= latest;
    let me = agent_id.is_empty().then(|| format!("{host}:{session_id}"));
    let by_me = |d: &Decision| me.as_deref() == Some(d.recorded_by.as_str());
    let standing = store.decisions(project)?;
    // The whole board in the order a briefing names it, or what is new on
    // it in the order it came.
    let order = if seen == 0 { shown_first(&standing) } else { standing.iter().rev().collect() };
    let added: Vec<&Decision> = order.into_iter().filter(|d| new(d.id) && !by_me(d)).collect();
    let mut withdrawn = Vec::new();
    for entry in store.decision_history(Some(project))? {
        // Only decisions this session could have seen are news when withdrawn.
        if let Some(old) = entry.withdraws.filter(|old| new(entry.id) && *old <= seen && !by_me(&entry)) {
            withdrawn.extend(store.decision(old)?);
        }
    }
    if added.is_empty() && withdrawn.is_empty() {
        return Ok(None);
    }
    let mut parts = Vec::new();
    if !added.is_empty() {
        let mut named: Vec<String> = added.iter().take(MAX_SHOWN).map(|d| d.quoted(now)).collect();
        if added.len() > MAX_SHOWN {
            named.push(format!("{} more", added.len() - MAX_SHOWN));
        }
        let label = if seen == 0 { "Standing decisions the user made for this project:" } else { "New:" };
        parts.push(format!("{label} {}.", named.join("; ")));
    }
    if !withdrawn.is_empty() {
        let named: Vec<String> =
            withdrawn.iter().take(MAX_SHOWN).map(|d| format!("#{} \"{}\"", d.id, truncate(&d.text, 120))).collect();
        parts.push(format!("Withdrawn: {}.", named.join("; ")));
    }
    let lead = if seen == 0 { "" } else { "The user's standing decisions for this project changed. " };
    Ok(Some(format!("csm: {lead}{} csm_decisions lists the board.", parts.join(" "))))
}

/// The board in the order a briefing names it: pinned decisions, then the
/// rest, newest first in each.
pub fn shown_first(board: &[Decision]) -> Vec<&Decision> {
    let (pinned, rest): (Vec<&Decision>, Vec<&Decision>) = board.iter().partition(|d| d.pinned);
    pinned.into_iter().chain(rest).collect()
}

/// How many decisions stand on a board: "12", or "12 (3 pinned)".
pub fn counted(board: &[Decision]) -> String {
    match board.iter().filter(|d| d.pinned).count() {
        0 => board.len().to_string(),
        pinned => format!("{} ({pinned} pinned)", board.len()),
    }
}

/// "#4", "#4 and #5", "#4, #5 and #6".
fn listed(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// Where a subagent's "seen up to" marker is kept: beside its parent's, in
/// the same table, so the schema older binaries write to stays as it is.
fn seen_key(session_id: &str, agent_id: &str) -> String {
    if agent_id.is_empty() {
        session_id.to_string()
    } else {
        format!("{session_id}/{agent_id}")
    }
}

/// "codex ef8f068b" for a session, otherwise as recorded ("cli", "mcp").
pub(crate) fn recorder(recorded_by: &str) -> String {
    match recorded_by.split_once(':') {
        Some((host, session)) => format!("{host} {}", short_session(session)),
        None => recorded_by.to_string(),
    }
}

/// The first eight characters of a session id, as the journal prints them.
pub(crate) fn short_session(session_id: &str) -> String {
    session_id.chars().take(8).collect()
}

/// One line, redacted, within the size limit. Returns the redaction count.
fn clean_decision(text: &str) -> Result<(String, usize)> {
    let text = one_line(text);
    if text.is_empty() || text.chars().any(char::is_control) {
        return Err(Error::Invalid("a decision must be nonempty text without control characters".into()));
    }
    if text.len() > MAX_DECISION_BYTES {
        return Err(Error::Invalid(format!(
            "a decision must fit in {MAX_DECISION_BYTES} bytes; state it in a sentence or two"
        )));
    }
    let redacted = redact(&text);
    Ok((redacted.text, redacted.count))
}

fn row_to_decision(r: &Row<'_>) -> rusqlite::Result<Decision> {
    let ts: i64 = r.get(5)?;
    Ok(Decision {
        id: r.get(0)?,
        project: r.get(1)?,
        text: r.get(2)?,
        withdraws: r.get(3)?,
        recorded_by: r.get(4)?,
        model: r.get(6)?,
        pinned: r.get(7)?,
        recorded_at: iso(ts),
        ts,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const P: &str = "C:/work/game";
    const NOW: i64 = 1_791_979_445_000;
    const MIN: i64 = 60_000;

    fn decide(store: &Store, text: &str, by: &str, at: i64) -> i64 {
        store.decide(P, Some(text), None, by, at).unwrap().entry.id
    }

    #[test]
    fn records_withdraws_and_replaces_decisions() {
        let store = Store::open_in_memory().unwrap();
        let saves = decide(&store, "Saves don't matter: the real-game runs are deliberate.", "claude:aaaa1111", NOW);
        let ac = decide(&store, "AC isn't the default", "cli", NOW + 1);
        let again = store.decide(P, Some("  ac ISN'T the\ndefault "), None, "codex:x", NOW + 2).unwrap();
        assert!(again.duplicate && again.entry.id == ac, "{again:?}");

        let replaced = store.decide(P, Some("AC is the default on hard mode only"), Some(ac), "cli", NOW + 3).unwrap();
        assert_eq!(replaced.withdrawn.iter().map(|d| d.id).collect::<Vec<_>>(), [ac]);
        assert!(replaced
            .summary()
            .starts_with(&format!("Recorded standing decision #{}, replacing #{ac}.", replaced.entry.id)));
        let board: Vec<String> = store.decisions(P).unwrap().into_iter().map(|d| d.text).collect();
        assert_eq!(
            board,
            ["AC is the default on hard mode only", "Saves don't matter: the real-game runs are deliberate."]
        );

        let gone = store.decide(P, None, Some(saves), "cli", NOW + 4).unwrap();
        assert_eq!(gone.summary().split(". ").next().unwrap(), format!("Withdrew standing decision #{saves}"));
        assert_eq!(store.decisions(P).unwrap().len(), 1);
        assert_eq!(store.decision_history(Some(P)).unwrap().len(), 4);
        assert!(store.decide(P, None, Some(saves), "cli", NOW + 5).is_err(), "already withdrawn");
        assert!(store.decide("C:/other", None, Some(replaced.entry.id), "cli", NOW).is_err(), "other project");
        assert!(store.decide(P, None, None, "cli", NOW).is_err());
        assert!(store.decide(P, Some("   "), None, "cli", NOW).is_err());
        assert!(store.decide(P, Some(&"x".repeat(MAX_DECISION_BYTES + 1)), None, "cli", NOW).is_err());
    }

    #[test]
    fn pins_merges_and_withdraws_several_at_once() {
        let store = Store::open_in_memory().unwrap();
        let record = |text: Option<&str>, withdraw: &[i64], pinned: Option<bool>, at: i64| {
            store.record_decision(NewDecision {
                project: P,
                text,
                withdraw,
                pinned,
                recorded_by: "cli",
                model: None,
                now: NOW + at,
            })
        };
        let lights = decide(&store, "Lights off by ten", "cli", NOW);
        let lamps = decide(&store, "Lamps off by ten too", "cli", NOW + 1);
        let saves = decide(&store, "Saves don't matter", "cli", NOW + 2);

        // Two that say one thing, merged into one.
        let merged = record(Some("Every light off by ten"), &[lights, lamps], None, 3).unwrap();
        assert_eq!(merged.withdrawn.iter().map(|d| d.id).collect::<Vec<_>>(), [lights, lamps]);
        assert!(
            merged.summary().starts_with(&format!(
                "Recorded standing decision #{}, replacing #{lights} and #{lamps}. Every session",
                merged.entry.id
            )),
            "{}",
            merged.summary()
        );
        let board: Vec<String> = store.decisions(P).unwrap().into_iter().map(|d| d.text).collect();
        assert_eq!(board, ["Every light off by ten", "Saves don't matter"]);
        assert_eq!(store.decision_history(Some(P)).unwrap().len(), 5, "the merge and one more withdrawal");

        // Pinned and unpinned in place, by its text.
        let pinned = record(Some("saves DON'T matter"), &[], Some(true), 4).unwrap();
        assert!(pinned.duplicate && pinned.repinned && pinned.entry.pinned && pinned.entry.id == saves);
        assert!(pinned.summary().starts_with(&format!("Pinned standing decision #{saves}: ")), "{}", pinned.summary());
        let again = record(Some("Saves don't matter"), &[], Some(true), 5).unwrap();
        assert!(!again.repinned, "already pinned");
        assert!(again.summary().starts_with("Already on the board"), "{}", again.summary());
        assert_eq!(store.decision_history(Some(P)).unwrap().len(), 5, "a pin is no entry");

        let shown: Vec<i64> = shown_first(&store.decisions(P).unwrap()).iter().map(|d| d.id).collect();
        assert_eq!(shown, [saves, merged.entry.id], "pinned first");
        let board = store.decisions(P).unwrap();
        assert_eq!(counted(&board), "2 (1 pinned)");
        let line = board.iter().find(|d| d.id == saves).unwrap().line(NOW + 2 + 2 * MIN);
        assert_eq!(line, format!("#{saves} Saves don't matter (pinned, 2m ago, recorded via cli)"));

        // A replacement keeps the pin unless told otherwise; a new decision
        // is pinned only when told.
        let kept = record(Some("Saves don't matter until release"), &[saves], None, 6).unwrap();
        assert!(kept.entry.pinned, "{kept:?}");
        assert!(kept.summary().contains(" It is pinned: "), "{}", kept.summary());
        let rule = record(Some("Ship on Fridays"), &[], Some(true), 7).unwrap();
        assert!(rule.entry.pinned && !rule.duplicate);
        let unpinned = record(Some("Ship on Fridays"), &[], Some(false), 8).unwrap();
        assert!(unpinned.repinned && !unpinned.entry.pinned);
        assert!(unpinned.summary().starts_with("Unpinned standing decision #"), "{}", unpinned.summary());

        // Several withdrawn at once, and nothing recorded when one is not
        // on the board.
        let gone = record(None, &[kept.entry.id, rule.entry.id], None, 9).unwrap();
        assert!(
            gone.summary()
                .starts_with(&format!("Withdrew standing decisions #{} and #{}.", kept.entry.id, rule.entry.id)),
            "{}",
            gone.summary()
        );
        let before = store.decision_history(Some(P)).unwrap().len();
        assert!(record(None, &[merged.entry.id, saves], None, 10).is_err(), "#{saves} was replaced");
        assert!(record(Some("x"), &[saves], None, 10).is_err());
        assert_eq!(store.decision_history(Some(P)).unwrap().len(), before);
        assert_eq!(store.decisions(P).unwrap().len(), 1);

        assert!(record(None, &[], Some(true), 11).is_err(), "a pin needs the decision");
        let many: Vec<i64> = (1..=MAX_WITHDRAW as i64 + 1).collect();
        assert!(record(None, &many, None, 11).unwrap_err().to_string().contains("over the limit"));
    }

    #[test]
    fn the_pin_is_added_to_a_board_made_before_it() {
        let store = Store::open_in_memory().unwrap();
        decide(&store, "Saves don't matter", "cli", NOW);
        store.conn.execute_batch("ALTER TABLE csm_decisions DROP COLUMN pinned").unwrap();
        store.init_decisions().unwrap();
        store.init_decisions().unwrap();
        let board = store.decisions(P).unwrap();
        assert_eq!((board.len(), board[0].pinned), (1, false));
    }

    #[test]
    fn a_first_notice_names_the_pinned_and_the_newest() {
        let store = Store::open_in_memory().unwrap();
        let rule = decide(&store, "Never touch the save format", "cli", NOW);
        store
            .record_decision(NewDecision {
                project: P,
                text: Some("Never touch the save format"),
                pinned: Some(true),
                recorded_by: "cli",
                now: NOW,
                ..Default::default()
            })
            .unwrap();
        let answers: Vec<i64> =
            (0..MAX_SHOWN + 2).map(|i| decide(&store, &format!("Answer {i}"), "cli", NOW + i as i64)).collect();
        let first = board_notice(&store, "codex", "s1", "", P, NOW + MIN).unwrap().unwrap();
        let named: Vec<&str> = first.split("; ").collect();
        assert!(
            named[0].ends_with(&format!("#{rule} \"Never touch the save format\" (pinned, 1m ago, recorded via cli)")),
            "{first}"
        );
        assert!(named[1].starts_with(&format!("#{} \"Answer {}\"", answers[MAX_SHOWN + 1], MAX_SHOWN + 1)), "{first}");
        assert!(first.contains("; 3 more."), "the oldest answers: {first}");
        assert!(!first.contains("\"Answer 0\""), "{first}");
    }

    #[test]
    fn redacts_secrets_in_decisions() {
        let store = Store::open_in_memory().unwrap();
        let d =
            store.decide(P, Some("Use the staging key sk-proj-AbCdEfGhIjKlMnOpQrStUv12"), None, "cli", NOW).unwrap();
        assert_eq!(d.redacted, 1);
        assert!(!d.entry.text.contains("AbCdEf"), "{}", d.entry.text);
    }

    #[test]
    fn a_running_session_hears_each_change_once() {
        let store = Store::open_in_memory().unwrap();
        assert!(board_notice(&store, "codex", "s1", "", P, NOW).unwrap().is_none(), "empty board");
        let saves = decide(&store, "Saves don't matter", "claude:aaaa1111-2222", NOW - 2 * MIN);

        let first = board_notice(&store, "codex", "s1", "", P, NOW).unwrap().expect("the whole board");
        assert_eq!(
            first,
            format!("csm: Standing decisions the user made for this project: #{saves} \"Saves don't matter\" (2m ago, recorded via claude aaaa1111). csm_decisions lists the board.")
        );
        assert!(board_notice(&store, "codex", "s1", "", P, NOW + MIN).unwrap().is_none(), "said once");

        let ac = decide(&store, "AC isn't the default", "cli", NOW + 2 * MIN);
        store.decide(P, None, Some(saves), "cli", NOW + 3 * MIN).unwrap();
        let change = board_notice(&store, "codex", "s1", "", P, NOW + 4 * MIN).unwrap().expect("a change");
        assert_eq!(
            change,
            format!("csm: The user's standing decisions for this project changed. New: #{ac} \"AC isn't the default\" (2m ago, recorded via cli). Withdrawn: #{saves} \"Saves don't matter\". csm_decisions lists the board.")
        );

        // Another session that never looked gets the board as it stands now.
        let fresh = board_notice(&store, "claude", "s2", "", P, NOW + 4 * MIN).unwrap().unwrap();
        assert!(fresh.contains("AC isn't the default") && !fresh.contains("Saves"), "{fresh}");
    }

    #[test]
    fn a_session_is_not_told_about_its_own_changes() {
        let store = Store::open_in_memory().unwrap();
        store.decide(P, Some("Saves don't matter"), None, "codex:s1", NOW).unwrap();
        assert!(board_notice(&store, "codex", "s1", "", P, NOW).unwrap().is_none());
        assert!(board_notice(&store, "claude", "s2", "", P, NOW).unwrap().is_some());
        // Seen markers are per project.
        store.decide("C:/other", Some("Ship Fridays"), None, "cli", NOW).unwrap();
        assert!(board_notice(&store, "claude", "s2", "", P, NOW).unwrap().is_none());
    }

    #[test]
    fn a_subagent_hears_the_whole_board_and_its_parents_changes() {
        let store = Store::open_in_memory().unwrap();
        decide(&store, "Saves don't matter", "claude:s1", NOW);
        decide(&store, "AC isn't the default", "cli", NOW);
        let parent = board_notice(&store, "claude", "s1", "", P, NOW).unwrap().unwrap();
        assert!(!parent.contains("Saves"), "{parent}");

        let sub = board_notice(&store, "claude", "s1", "a1", P, NOW + MIN).unwrap().expect("the whole board");
        assert!(sub.starts_with("csm: Standing decisions the user made for this project:"), "{sub}");
        assert!(sub.contains("Saves don't matter") && sub.contains("AC isn't the default"), "{sub}");
        assert!(board_notice(&store, "claude", "s1", "a1", P, NOW + MIN).unwrap().is_none(), "said once");
        assert!(board_notice(&store, "claude", "s1", "a2", P, NOW + MIN).unwrap().is_some(), "each subagent");

        let ship = decide(&store, "Ship Fridays", "claude:s1", NOW + 2 * MIN);
        assert!(board_notice(&store, "claude", "s1", "", P, NOW + 3 * MIN).unwrap().is_none(), "the parent's own");
        let change = board_notice(&store, "claude", "s1", "a1", P, NOW + 3 * MIN).unwrap().expect("news to a1");
        assert!(change.contains(&format!("New: #{ship} \"Ship Fridays\"")), "{change}");
    }

    #[test]
    fn a_decision_withdrawn_before_the_session_saw_it_is_not_news() {
        let store = Store::open_in_memory().unwrap();
        decide(&store, "Keep", "cli", NOW);
        board_notice(&store, "codex", "s1", "", P, NOW).unwrap();
        let brief = decide(&store, "Short-lived", "cli", NOW + 1);
        store.decide(P, None, Some(brief), "cli", NOW + 2).unwrap();
        assert!(board_notice(&store, "codex", "s1", "", P, NOW + 3).unwrap().is_none());
    }

    #[test]
    fn prunes_old_seen_markers() {
        let store = Store::open_in_memory().unwrap();
        decide(&store, "Keep", "cli", NOW);
        store.advance_decisions_seen("codex", "old", P, 1, NOW - 2 * KEEP_SEEN_MS).unwrap();
        store.advance_decisions_seen("codex", "new", P, 1, NOW).unwrap();
        assert_eq!(store.prune_decisions_seen(NOW).unwrap(), 1);
    }

    #[test]
    fn a_decision_recorded_while_a_notice_is_built_is_announced_once() {
        let store = Store::open_in_memory().unwrap();
        decide(&store, "Keep", "cli", NOW);
        // Stands in for a `csm decide` in another process landing mid-notice.
        store
            .conn
            .execute_batch(&format!(
                "CREATE TRIGGER sneak AFTER INSERT ON csm_decisions_seen BEGIN
                 INSERT INTO csm_decisions (project, text, recorded_by, ts) VALUES ('{P}', 'Sneaked in', 'cli', {NOW});
                 END;"
            ))
            .unwrap();
        let first = board_notice(&store, "codex", "s1", "", P, NOW).unwrap().unwrap();
        store.conn.execute_batch("DROP TRIGGER sneak").unwrap();
        let second = board_notice(&store, "codex", "s1", "", P, NOW).unwrap().unwrap();
        assert!(first.contains("Keep") && !first.contains("Sneaked"), "{first}");
        assert!(second.contains("Sneaked") && !second.contains("Keep"), "{second}");
    }

    #[test]
    fn linking_a_folder_retells_the_merged_board() {
        let store = Store::open_in_memory().unwrap();
        let folder = "C:/work/launcher";
        store.decide(folder, Some("Decided in the launcher"), None, "cli", NOW).unwrap();
        decide(&store, "Decided in the game", "cli", NOW + 1);
        board_notice(&store, "codex", "s1", "", P, NOW + 2).unwrap();
        store.link_project(folder, P).unwrap();
        let told = board_notice(&store, "codex", "s1", "", P, NOW + 3).unwrap().expect("the merged board");
        assert!(told.contains("Decided in the launcher"), "{told}");
    }
}
