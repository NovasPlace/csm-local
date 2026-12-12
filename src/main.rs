use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use csm_local::brief::{self, BriefRequest};
use csm_local::capture::absolute;
use csm_local::claims::{self, peers_json};
use csm_local::decisions::{self, NewDecision};
use csm_local::journal::{Checkpoint, EventQuery, EVENT_KINDS};
use csm_local::mcp::{inbox_json, message_json, wait_for_messages, Server};
use csm_local::messaging::NewMessage;
use csm_local::store::{Filter, NewMemory, Store};
use csm_local::visual::{self, NewVisual, Picture};
use csm_local::{continuation, hook, paths, project, setup, wake, Error, Result};

#[derive(Parser)]
#[command(name = "csm", version, about = "Local-first, private cross-session memory for coding agents")]
struct Cli {
    /// Database file. Defaults to $CSM_DB, or csm.db in $CSM_HOME or ~/.csm.
    #[arg(long, global = true)]
    db: Option<PathBuf>,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Save a memory for the current project
    Save {
        content: String,
        /// note, lesson, decision, fact, card (the one project card every briefing opens with), or verify (the
        /// one verify recipe: a step to a line, "run: cargo test" for a command csm can look for)
        #[arg(long, default_value = "note")]
        kind: String,
        /// Comma-separated tags
        #[arg(long, value_delimiter = ',')]
        tags: Vec<String>,
        /// 1 (trivia) to 5 (critical)
        #[arg(long, default_value_t = 3)]
        importance: i64,
        #[arg(long)]
        project: Option<PathBuf>,
    },
    /// Search memories by keywords
    Search {
        query: String,
        #[arg(long, default_value_t = 10)]
        limit: usize,
        #[arg(long)]
        kind: Option<String>,
        /// Search every project
        #[arg(long)]
        all: bool,
        #[arg(long)]
        project: Option<PathBuf>,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// List recent memories, newest first
    List {
        #[arg(long, default_value_t = 20)]
        limit: usize,
        #[arg(long)]
        kind: Option<String>,
        /// List every project
        #[arg(long)]
        all: bool,
        #[arg(long)]
        project: Option<PathBuf>,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// Permanently delete one memory by id
    Delete { id: i64 },
    /// Show the briefing an agent receives at session start
    Brief {
        #[arg(long)]
        project: Option<PathBuf>,
        /// Size limit in bytes
        #[arg(long, default_value_t = brief::DEFAULT_BUDGET)]
        budget: usize,
        /// Also list the sources used and anything trimmed to fit
        #[arg(long)]
        explain: bool,
    },
    /// Show the session journal recorded by hooks, newest first
    Journal {
        #[arg(long, default_value_t = 30)]
        limit: usize,
        /// Only events of this kind
        #[arg(long)]
        kind: Option<String>,
        /// Only this session
        #[arg(long)]
        session: Option<String>,
        /// Every project
        #[arg(long)]
        all: bool,
        #[arg(long)]
        project: Option<PathBuf>,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// Record where the work stands, for the next session
    Checkpoint {
        summary: String,
        /// A next step (repeatable, up to 5, each up to 180 bytes)
        #[arg(long)]
        next: Vec<String>,
        /// A blocker (repeatable, up to 5, each up to 180 bytes)
        #[arg(long)]
        blocker: Vec<String>,
        /// Set the project's goal
        #[arg(long)]
        goal: Option<String>,
        /// Mark the current goal done
        #[arg(long)]
        goal_done: bool,
        /// A saved picture that shows where the work stands, by name (repeatable, up to 3)
        #[arg(long = "visual")]
        visuals: Vec<String>,
        #[arg(long)]
        project: Option<PathBuf>,
    },
    /// Save, show or list pictures kept as project memories (only ever the file you name)
    Visual {
        #[command(subcommand)]
        action: VisualCommand,
    },
    /// Put a standing decision you made on the project's board, which every session there sees
    Decide {
        /// The decision, in a sentence
        decision: Option<String>,
        /// Withdraw this standing decision (repeat, or separate ids with commas, for more); with DECISION, replace them
        #[arg(long, value_delimiter = ',')]
        withdraw: Vec<i64>,
        /// Pin it: a standing rule, listed before the rest of the board (a decision already there only changes its pin)
        #[arg(long, conflicts_with = "unpin")]
        pin: bool,
        /// Unpin it
        #[arg(long)]
        unpin: bool,
        #[arg(long)]
        project: Option<PathBuf>,
    },
    /// List the project's standing decisions, pinned ones first, then newest first
    Decisions {
        #[arg(long)]
        project: Option<PathBuf>,
        /// Print every entry, withdrawals included, as JSON
        #[arg(long)]
        json: bool,
    },
    /// Show database location and counts
    Status {
        #[arg(long)]
        project: Option<PathBuf>,
    },
    /// Write memories, journal events, decisions and saved pictures' records as JSON to stdout (current project unless --all)
    Export {
        #[arg(long)]
        project: Option<PathBuf>,
        #[arg(long)]
        all: bool,
    },
    /// Permanently delete project memories, saved pictures, journal events, messaging peers, their messages and the decision board
    Forget {
        #[arg(long)]
        project: PathBuf,
        /// Actually delete; without this only shows what would be deleted
        #[arg(long)]
        yes: bool,
    },
    /// List exact messaging peer IDs and last observed session states (JSON)
    Peers {
        #[arg(long)]
        project: Option<PathBuf>,
        #[arg(long)]
        all_projects: bool,
        /// Also list sessions quiet for over 10 minutes but heard from within the last day
        #[arg(long)]
        include_stale: bool,
        /// Also list ended sessions and ones silent for over a day
        #[arg(long)]
        include_ended: bool,
    },
    /// Send addressed peer coordination with durable delivery, not human permission (JSON)
    Send {
        /// Exact hook-registered sender host:session ID
        #[arg(long)]
        from: String,
        /// Exact recipient host:session ID from `csm peers`
        #[arg(long)]
        to: String,
        /// Unique sender request ID; reuse on retry of this same message
        #[arg(long)]
        request_id: String,
        content: String,
        #[arg(long)]
        reply_to: Option<i64>,
        #[arg(long)]
        allow_cross_project: bool,
        #[arg(long, default_value_t = 86400)]
        ttl_seconds: i64,
    },
    /// Read unacknowledged messages without changing delivery or acknowledgment (JSON)
    Inbox {
        #[arg(long)]
        peer: String,
        #[arg(long, default_value_t = 10)]
        limit: usize,
        /// Omit messages already delivered by hooks
        #[arg(long)]
        only_undelivered: bool,
    },
    /// Acknowledge addressed messages after reading; this is not approval or a reply (JSON)
    Ack {
        #[arg(long)]
        peer: String,
        #[arg(required = true, num_args = 1..)]
        ids: Vec<i64>,
    },
    /// Read a sent or received message's delivery/acknowledgment status (JSON)
    MessageStatus {
        #[arg(long)]
        peer: String,
        id: i64,
    },
    /// Wait for pending messages without waking hosts or acknowledging them (JSON)
    Wait {
        #[arg(long)]
        peer: String,
        #[arg(long, default_value_t = 25)]
        timeout_seconds: u64,
        #[arg(long, default_value_t = 10)]
        limit: usize,
    },
    /// Claim files for a peer for a limited time; advisory, nothing is locked (JSON)
    Claim {
        /// Exact hook-registered host:session ID that holds the claims
        #[arg(long)]
        peer: String,
        #[arg(required = true, num_args = 1..)]
        files: Vec<String>,
        #[arg(long, default_value_t = claims::DEFAULT_MINUTES)]
        minutes: i64,
        #[arg(long)]
        note: Option<String>,
    },
    /// Release a peer's file claims: the files given, or all of them (JSON)
    Release {
        #[arg(long)]
        peer: String,
        files: Vec<String>,
    },
    /// Manage opt-in idle inbox wake-ups (no model credentials or terminal injection)
    Wake {
        #[command(subcommand)]
        action: WakeCommand,
    },
    /// List the sessions asked to keep going without you (csm_continue), newest first (JSON)
    Continue {
        /// End every run still going
        #[arg(long)]
        off: bool,
    },
    /// Count sessions started in FOLDER as part of another project; with no arguments, list links
    Link {
        /// The folder sessions start in, e.g. where Claude Code is launched
        folder: Option<PathBuf>,
        /// The project those sessions belong to
        #[arg(long)]
        into: Option<PathBuf>,
        /// Move the folder's history and create the link; without this, only show what would move
        #[arg(long)]
        yes: bool,
    },
    /// Stop counting FOLDER as another project (history already moved stays there)
    Unlink { folder: PathBuf },
    /// Run the MCP server on stdin/stdout
    Mcp {
        #[arg(long)]
        project: Option<PathBuf>,
    },
    /// Handle a Claude Code or Codex hook event (JSON on stdin); always exits 0
    Hook {
        /// claude or codex
        host: String,
    },
    /// Install csm and connect it to Claude Code and Codex (user scope)
    Setup {
        /// Show what would change without changing anything
        #[arg(long)]
        dry_run: bool,
        /// Apply without asking
        #[arg(long, short = 'y')]
        yes: bool,
        /// Remove csm's hooks and MCP registration (keeps the binary and your data)
        #[arg(long)]
        uninstall: bool,
        /// Show what is installed right now
        #[arg(long)]
        status: bool,
        /// Only these agents, comma-separated: claude, codex
        #[arg(long, value_delimiter = ',')]
        only: Vec<String>,
        /// Install automatic session inbox delivery
        #[arg(long)]
        messaging: bool,
        /// Install Claude's native background wake hook (then opt in with `csm wake enable`)
        #[arg(long)]
        wakeup: bool,
    },
}

#[derive(Subcommand)]
enum VisualCommand {
    /// Copy a PNG or JPEG file into csm's store as the current version of NAME
    Save {
        file: PathBuf,
        /// Short name, e.g. arena-layout; the same name adds a new current version
        #[arg(long)]
        name: String,
        /// What the picture shows, in a sentence
        #[arg(long)]
        caption: String,
        /// Exact text that goes with it: coordinates, sizes, a scene file's path
        #[arg(long)]
        notes: Option<String>,
        /// Comma-separated tags; left out, the current version's stay
        #[arg(long, value_delimiter = ',')]
        tags: Option<Vec<String>>,
        /// 1 (trivia) to 5 (critical); left out, the current version's stays, or 3
        #[arg(long)]
        importance: Option<i64>,
        #[arg(long)]
        project: Option<PathBuf>,
    },
    /// Show a saved picture's caption, notes, versions and stored file
    Show {
        name: String,
        /// An earlier version; the current one by default
        #[arg(long)]
        version: Option<i64>,
        #[arg(long)]
        project: Option<PathBuf>,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// List the project's saved pictures, current versions
    List {
        #[arg(long)]
        project: Option<PathBuf>,
        /// Print every version as JSON
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum WakeCommand {
    Enable,
    Disable,
    Status,
    /// Run the local Codex app wake worker
    Run {
        #[arg(long)]
        once: bool,
    },
    #[command(hide = true)]
    CodexCall,
}

fn main() -> ExitCode {
    // Hooks bypass argument parsing entirely: a parse error would exit with
    // status 2, which both hosts treat as "block this prompt".
    let args: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    let wake_at = match args.as_slice() {
        [first, ..] if first == "wake-hook" => Some(0),
        [flag, _, third, ..] if flag == "--db" && third == "wake-hook" => Some(2),
        [flag, second, ..] if flag.starts_with("--db=") && second == "wake-hook" => Some(1),
        _ => None,
    };
    if let Some(at) = wake_at {
        let rest = args[..at].iter().chain(&args[at + 1..]).cloned().collect::<Vec<_>>();
        return wake::hook_main(&rest);
    }
    if let Some(hook_args) = hook_invocation(&args) {
        return hook::main(&hook_args);
    }
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        // Anything mentioning `hook` that clap cannot make sense of (stray
        // flags, unquoted paths with spaces, --help) is still a hook call
        // from a host config, and must not exit 2 or print.
        Err(e) => match args.iter().position(|a| a == "hook") {
            Some(at) => {
                let rest: Vec<String> = args[..at].iter().chain(&args[at + 1..]).cloned().collect();
                return hook::main(&rest);
            }
            None => e.exit(),
        },
    };
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("csm: {e}");
            ExitCode::FAILURE
        }
    }
}

/// `hook ...`, optionally preceded by `--db <path>` or `--db=<path>`.
/// Returns the arguments for [`hook::main`] with the `hook` word removed.
fn hook_invocation(args: &[String]) -> Option<Vec<String>> {
    let at = match args {
        [first, ..] if first == "hook" => 0,
        [flag, _, third, ..] if flag == "--db" && third == "hook" => 2,
        [flag, second, ..] if flag.starts_with("--db=") && second == "hook" => 1,
        _ => return None,
    };
    Some(args[..at].iter().chain(&args[at + 1..]).cloned().collect())
}

/// The stored project key `path` refers to. An exact stored key (as `csm
/// status` or `csm journal --all` print it) is used verbatim. Otherwise the
/// path is resolved; if that key is not stored and the path no longer
/// exists, a stored key that differs only in letter case is accepted.
/// Never a parent or child project: deleting the wrong one is unrecoverable.
fn stored_project_key(store: &Store, path: &std::path::Path) -> Result<String> {
    let keys = store.project_keys()?;
    let typed = path.to_string_lossy().replace('\\', "/");
    if let Some(exact) = keys.iter().find(|k| **k == typed) {
        return Ok(exact.clone());
    }
    let key = project::resolve(path);
    if keys.contains(&key) || path.exists() {
        return Ok(key);
    }
    // Windows paths are case-insensitive; elsewhere a case difference is a
    // different directory.
    let same_name: Vec<&String> = keys.iter().filter(|k| cfg!(windows) && k.eq_ignore_ascii_case(&key)).collect();
    if let [only] = same_name.as_slice() {
        return Ok((*only).clone());
    }
    let related: Vec<&str> = keys
        .iter()
        .map(String::as_str)
        .filter(|k| {
            let (k, key) = (k.to_lowercase(), key.to_lowercase());
            key.starts_with(&format!("{k}/")) || k.starts_with(&format!("{key}/")) || k == key
        })
        .collect();
    if related.is_empty() {
        Ok(key)
    } else {
        Err(Error::Invalid(format!(
            "nothing is stored under {key}; related stored projects: {}. Pass one of them exactly.",
            related.join(", ")
        )))
    }
}

/// The project for a folder (default: the current one), following `csm link`.
fn resolve_project(store: &Store, path: Option<PathBuf>) -> Result<String> {
    let dir = match path {
        Some(p) => p,
        None => std::env::current_dir()?,
    };
    store.canonical_project(&project::resolve(&dir))
}

fn print_json<T: serde::Serialize>(value: &T) {
    println!("{}", serde_json::to_string_pretty(value).expect("serializable"));
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

fn require_peer(store: &Store, peer: &str) -> Result<()> {
    if store.peer(peer)?.is_none() {
        return Err(Error::Invalid(format!(
            "No hook-registered peer {peer}. Enable CSM messaging hooks and use the exact identity from the session hook context."
        )));
    }
    Ok(())
}

/// Command-line file arguments as absolute paths, relative ones against the current folder.
fn absolute_paths(files: &[String]) -> Result<Vec<String>> {
    let cwd = std::env::current_dir()?.display().to_string();
    if files.iter().any(|f| f.trim().is_empty()) {
        return Err(Error::Invalid("file paths must not be empty".into()));
    }
    Ok(files.iter().map(|f| absolute(&cwd, f)).collect())
}

fn require_message_limit(limit: usize) -> Result<()> {
    if !(1..=100).contains(&limit) {
        return Err(Error::Invalid("limit must be 1..100".into()));
    }
    Ok(())
}

fn run(cli: Cli) -> Result<()> {
    // Local IPC helper is stateless; never open a default database for a custom-db worker.
    if matches!(&cli.command, Command::Wake { action: WakeCommand::CodexCall }) {
        use std::io::Read;
        let mut bytes = Vec::new();
        std::io::stdin().take(16_384).read_to_end(&mut bytes)?;
        let request =
            serde_json::from_slice(&bytes).map_err(|_| Error::Invalid("invalid wake helper request".into()))?;
        let outcome = wake::codex_call(&request)
            .unwrap_or_else(|e| wake::WakeOutcome { status: "failed".into(), detail: e.to_string() });
        print_json(&outcome);
        return Ok(());
    }
    if let Command::Hook { host } = &cli.command {
        let mut args = vec![host.clone()];
        if let Some(db) = &cli.db {
            args.extend(["--db".to_string(), db.display().to_string()]);
        }
        hook::main(&args);
        return Ok(());
    }
    if let Command::Setup { dry_run, yes, uninstall, status, only, messaging, wakeup } = &cli.command {
        if *status {
            setup::status(cli.db.clone())?.iter().for_each(|line| println!("{line}"));
            return Ok(());
        }
        let only = only
            .iter()
            .map(|name| {
                setup::Agent::parse(name)
                    .ok_or_else(|| Error::Invalid(format!("unknown agent {name:?}; use claude or codex")))
            })
            .collect::<Result<Vec<_>>>()?;
        let options = setup::Options {
            dry_run: *dry_run,
            yes: *yes,
            uninstall: *uninstall,
            only,
            messaging: *messaging,
            wakeup: *wakeup,
        };
        return setup::run(options, cli.db.clone());
    }
    let db = match cli.db {
        Some(db) => db,
        None => paths::default_db_path()?,
    };
    let store = Store::open(&db)?;

    match cli.command {
        Command::Save { content, kind, tags, importance, project } => {
            let project = resolve_project(&store, project)?;
            let saved =
                store.save(NewMemory { project, kind, content, tags, importance, source: None, model: None })?;
            if saved.duplicate {
                println!("Already saved as #{}.", saved.memory.id);
            } else if saved.replaced {
                println!("Saved #{}, in place of the last {}.", saved.memory.id, saved.last());
            } else {
                println!("Saved #{}.", saved.memory.id);
            }
            if saved.redacted > 0 {
                eprintln!("Redacted {} secret(s) before saving.", saved.redacted);
            }
        }
        Command::Search { query, limit, kind, all, project, json } => {
            let project = resolve_project(&store, project)?;
            let filter = Filter { project: (!all).then_some(project.as_str()), kind: kind.as_deref(), limit };
            let hits = store.search(&query, filter)?;
            if json {
                print_json(&hits);
            } else if hits.is_empty() {
                println!("No matching memories.");
            } else {
                hits.iter().for_each(|h| println!("{}", h.memory.line(all)));
            }
        }
        Command::List { limit, kind, all, project, json } => {
            let project = resolve_project(&store, project)?;
            let filter = Filter { project: (!all).then_some(project.as_str()), kind: kind.as_deref(), limit };
            let memories = store.list(filter)?;
            if json {
                print_json(&memories);
            } else if memories.is_empty() {
                println!("No memories.");
            } else {
                memories.iter().for_each(|m| println!("{}", m.line(all)));
            }
        }
        Command::Delete { id } => {
            let deleted = store.delete_memory(id, None)?.ok_or_else(|| Error::Invalid(format!("no memory #{id}")))?;
            println!("{}", deleted.summary(id));
        }
        Command::Brief { project, budget, explain } => {
            let project = resolve_project(&store, project)?;
            let request = BriefRequest {
                project: &project,
                current_session: None,
                exclude_active: true,
                resumed: false,
                budget,
                now: now_ms(),
            };
            match brief::build(&store, &request)? {
                Some(b) => {
                    println!("{}", b.text);
                    if explain {
                        println!("\n{} bytes; sources: {}", b.text.len(), b.sources.join(" "));
                        if !b.trimmed.is_empty() {
                            println!("trimmed to fit: {}", b.trimmed.join(", "));
                        }
                    }
                }
                None => println!("Nothing recorded for {project} yet."),
            }
        }
        Command::Journal { limit, kind, session, all, project, json } => {
            let project = resolve_project(&store, project)?;
            if let Some(k) = kind.as_deref().filter(|k| !EVENT_KINDS.contains(k)) {
                return Err(Error::Invalid(format!("unknown kind {k}; one of: {}", EVENT_KINDS.join(", "))));
            }
            let kinds: Vec<&str> = kind.as_deref().into_iter().collect();
            let events = store.events(&EventQuery {
                project: (!all).then_some(project.as_str()),
                session_id: session.as_deref(),
                kinds: &kinds,
                limit,
                ..Default::default()
            })?;
            if json {
                print_json(&events);
            } else if events.is_empty() {
                println!("No journal events.");
            } else {
                for e in &events {
                    let ok = match e.ok {
                        Some(true) => " ok",
                        Some(false) => " FAILED",
                        None => "",
                    };
                    let session = e.session_id.as_deref().map_or("-".to_string(), |s| s.chars().take(8).collect());
                    let where_ = if all { format!("  @ {}", e.project) } else { String::new() };
                    println!(
                        "#{} {} {:<6} {:<8} {:<12} {}{ok}{where_}",
                        e.id,
                        &e.at[..16],
                        e.host,
                        session,
                        e.kind,
                        e.summary
                    );
                }
            }
        }
        Command::Checkpoint { summary, next, blocker, goal, goal_done, visuals, project } => {
            let result = store.checkpoint(Checkpoint {
                project: resolve_project(&store, project)?,
                host: "cli".into(),
                session_id: None,
                summary,
                next,
                blockers: blocker,
                goal,
                goal_done,
                model: None,
                visuals,
            })?;
            println!("Checkpoint #{} recorded.", result.checkpoint_id);
            if let Some(closed) = result.closed_goal {
                println!("Closed goal: {closed}");
            }
            for (name, version) in result.visuals {
                println!("Picture: \"{name}\" v{version}");
            }
        }
        Command::Visual { action } => match action {
            VisualCommand::Save { file, name, caption, notes, tags, importance, project } => {
                let source = absolute_paths(&[file.display().to_string()])?.remove(0);
                let picture = Picture::from_file(std::path::Path::new(&source))?;
                let saved = store.save_visual(NewVisual {
                    project: resolve_project(&store, project)?,
                    name,
                    caption,
                    notes,
                    tags,
                    importance,
                    source: Some(source),
                    picture,
                    model: None,
                })?;
                println!("{}", saved.summary());
            }
            VisualCommand::Show { name, version, project, json } => {
                let project = resolve_project(&store, project)?;
                let name = visual::clean_name(&name)?;
                let picture = store
                    .visual(&project, &name, version)?
                    .ok_or_else(|| Error::Invalid(format!("no picture \"{name}\" saved for {project}")))?;
                if json {
                    print_json(&picture);
                } else {
                    println!("{}", picture.describe(&store.visual_versions(&project, &name)?));
                    if let (_, Some(note)) = picture.load() {
                        println!("{note}");
                    }
                }
            }
            VisualCommand::List { project, json } => {
                let project = resolve_project(&store, project)?;
                if json {
                    print_json(&store.visual_history(Some(&project))?);
                } else {
                    println!("{}", visual::list_text(&store.visuals(&project)?));
                }
            }
        },
        Command::Decide { decision, withdraw, pin, unpin, project } => {
            let project = resolve_project(&store, project)?;
            let decided = store.record_decision(NewDecision {
                project: &project,
                text: decision.as_deref(),
                withdraw: &withdraw,
                pinned: (pin || unpin).then_some(pin),
                recorded_by: "cli",
                model: None,
                now: now_ms(),
            })?;
            println!("{}", decided.summary());
        }
        Command::Decisions { project, json } => {
            let project = resolve_project(&store, project)?;
            if json {
                print_json(&store.decision_history(Some(&project))?);
            } else {
                let board = store.decisions(&project)?;
                if board.is_empty() {
                    println!("No standing decisions on this project's board.");
                }
                decisions::shown_first(&board).iter().for_each(|d| println!("{}", d.line(now_ms())));
            }
        }
        Command::Status { project } => {
            let project = resolve_project(&store, project)?;
            let stats = store.stats(Some(&project))?;
            println!("csm {}", env!("CARGO_PKG_VERSION"));
            println!("database: {}", db.display());
            println!("project:  {project}");
            println!("memories in this project: {}", stats.project_memories.unwrap_or(0));
            println!("memories total: {} across {} project(s)", stats.memories, stats.projects);
            println!("journal events in this project: {}", stats.events);
            println!("standing decisions in this project: {}", decisions::counted(&store.decisions(&project)?));
            let (pictures, versions) = store.visual_counts(&project)?;
            println!("saved pictures in this project: {pictures} ({versions} versions)");
            if let Some(dir) = store.visuals_dir() {
                println!("picture folder: {}", dir.display());
            }
            if let Some((host, bytes, _)) = store.last_injection()? {
                println!("last briefing injected: {bytes} bytes via {host}");
            }
            if let Some(line) = hook::last_failure() {
                println!("last hook error: {line}");
            }
            for (other, edits) in store.related_projects(&project)?.into_iter().take(3) {
                println!("sessions started in {other} edited files here ({edits} edits); `csm link` can make them one project");
            }
        }
        Command::Link { folder, into, yes } => match (folder, into) {
            (None, None) => {
                let links = store.links()?;
                if links.is_empty() {
                    println!("No linked folders.");
                }
                for (folder, project) in links {
                    println!("{folder} -> {project}");
                }
                let here = resolve_project(&store, None)?;
                for (other, edits) in store.related_projects(&here)?.into_iter().take(5) {
                    println!("Sessions started in {other} made {edits} edits in {here}. To share one memory:");
                    println!("  csm link \"{other}\" --into \"{here}\"");
                }
            }
            (Some(folder), Some(into)) => {
                // The folder's own key, not where it may already be linked.
                let folder = project::resolve(&folder);
                let into = resolve_project(&store, Some(into))?;
                if yes {
                    let moved = store.link_project(&folder, &into)?;
                    println!(
                        "Linked {folder} into {into}: moved {} memories and {} journal events. Sessions started there now count as {into}.",
                        moved.memories, moved.events
                    );
                } else {
                    let would = store.link_preview(&folder)?;
                    println!(
                        "Would link {folder} into {into}, moving {} memories and {} journal events. Re-run with --yes to do it.",
                        would.memories, would.events
                    );
                }
            }
            _ => return Err(Error::Invalid("give both FOLDER and --into PROJECT, or neither to list links".into())),
        },
        Command::Unlink { folder } => {
            let folder = project::resolve(&folder);
            if store.unlink_project(&folder)? {
                println!("Unlinked {folder}. History already moved stays in the project it was linked into.");
            } else {
                println!("{folder} is not linked.");
            }
        }
        Command::Export { project, all } => {
            let project = resolve_project(&store, project)?;
            let scope = (!all).then_some(project.as_str());
            let events = store.events(&EventQuery { project: scope, limit: usize::MAX >> 1, ..Default::default() })?;
            print_json(&serde_json::json!({
                "memories": store.export(scope)?,
                "events": events,
                "decisions": store.decision_history(scope)?,
                "visuals": store.visual_history(scope)?,
            }));
        }
        Command::Forget { project, yes } => {
            let project = stored_project_key(&store, &project)?;
            let memories = store.count_project(&project)?;
            let events = store.stats(Some(&project))?.events;
            let (messages, peers) = store.mailbox_project_counts(&project)?;
            let links =
                store.links()?.into_iter().filter(|(folder, into)| *folder == project || *into == project).count();
            let decisions = store.decision_history(Some(&project))?.len();
            let pictures = store.stored_pictures(&project)?.len();
            if yes {
                // Always scrub, even with nothing left to delete: a run that
                // was blocked by another process finishes here.
                let forgotten = store.forget_project(&project)?;
                if forgotten.memories == 0
                    && forgotten.events == 0
                    && forgotten.messages == 0
                    && forgotten.peers == 0
                    && forgotten.links == 0
                    && forgotten.decisions == 0
                    && forgotten.pictures == 0
                {
                    println!("Nothing is stored for {project}.");
                } else {
                    println!(
                        "Permanently deleted {} memories and {} journal events for {project}.",
                        forgotten.memories, forgotten.events
                    );
                    if forgotten.messages > 0 || forgotten.peers > 0 {
                        println!(
                            "Also deleted {} messages and {} messaging peers.",
                            forgotten.messages, forgotten.peers
                        );
                    }
                    if forgotten.links > 0 {
                        println!("Removed {} folder link(s) into or out of {project}.", forgotten.links);
                    }
                    if forgotten.decisions > 0 {
                        println!("Also deleted {} decision board entries.", forgotten.decisions);
                    }
                    if forgotten.pictures > 0 {
                        println!("Also deleted {} stored picture file(s).", forgotten.pictures);
                    }
                }
                if !forgotten.pictures_left.is_empty() {
                    let left: Vec<String> = forgotten.pictures_left.iter().map(|f| f.display().to_string()).collect();
                    println!("These stored pictures could not be removed and are still on disk: {}", left.join(", "));
                }
                if !forgotten.scrubbed {
                    println!(
                        "Another csm process was using the database, so copies of deleted text may remain on disk \
                         (in csm.db and its write-ahead log) until it finishes. Run this command again afterwards \
                         to finish scrubbing."
                    );
                }
            } else if memories == 0
                && events == 0
                && messages == 0
                && peers == 0
                && links == 0
                && decisions == 0
                && pictures == 0
            {
                println!("Nothing is stored for {project}.");
            } else {
                println!(
                    "Would permanently delete {memories} memories and {events} journal events for {project}. Re-run with --yes to do it."
                );
                if messages > 0 || peers > 0 {
                    println!("Would also delete {messages} messages and {peers} messaging peers.");
                }
                if links > 0 {
                    println!("Would also remove {links} folder link(s) into or out of {project}.");
                }
                if decisions > 0 {
                    println!("Would also delete {decisions} decision board entries.");
                }
                if pictures > 0 {
                    println!("Would also delete {pictures} stored picture file(s).");
                }
            }
        }
        Command::Peers { project, all_projects, include_stale, include_ended } => {
            let project = resolve_project(&store, project)?;
            let project = (!all_projects).then_some(project.as_str());
            print_json(&peers_json(&store, project, now_ms(), include_stale, include_ended)?);
        }
        Command::Send { from, to, request_id, content, reply_to, allow_cross_project, ttl_seconds } => {
            require_peer(&store, &from)?;
            let message = store.send_message(NewMessage {
                from_peer: from,
                to_peer: to,
                request_id,
                content,
                reply_to,
                allow_cross_project,
                ttl_seconds,
                now: now_ms(),
            })?;
            print_json(&message_json(&message, now_ms()));
        }
        Command::Inbox { peer, limit, only_undelivered } => {
            require_peer(&store, &peer)?;
            require_message_limit(limit)?;
            let messages = store.pending_messages(&peer, limit, now_ms(), only_undelivered)?;
            print_json(&inbox_json(&peer, &messages));
        }
        Command::Ack { peer, ids } => {
            require_peer(&store, &peer)?;
            if ids.is_empty() || ids.len() > 100 || ids.iter().any(|id| *id <= 0) {
                return Err(Error::Invalid("provide 1 to 100 positive message IDs".into()));
            }
            print_json(
                &serde_json::json!({"peer": peer, "acknowledged": store.acknowledge_messages(&peer, &ids, now_ms())?}),
            );
        }
        Command::MessageStatus { peer, id } => {
            require_peer(&store, &peer)?;
            let message = store
                .message_status(&peer, id)?
                .ok_or_else(|| Error::Invalid(format!("No message #{id} visible to this peer.")))?;
            print_json(&message_json(&message, now_ms()));
        }
        Command::Wait { peer, timeout_seconds, limit } => {
            require_peer(&store, &peer)?;
            let messages = wait_for_messages(&store, &peer, timeout_seconds, limit)?;
            print_json(&inbox_json(&peer, &messages));
        }
        Command::Claim { peer, files, minutes, note } => {
            require_peer(&store, &peer)?;
            let holder = store.peer(&peer)?.expect("checked above");
            let paths = absolute_paths(&files)?;
            let now = now_ms();
            print_json(&store.claim_files(&holder, &paths, minutes, note.as_deref(), now)?.json(&peer, now));
        }
        Command::Release { peer, files } => {
            require_peer(&store, &peer)?;
            let paths = absolute_paths(&files)?;
            let released = store.release_claims(&peer, (!paths.is_empty()).then_some(paths.as_slice()))?;
            print_json(&serde_json::json!({"peer": peer, "released": released}));
        }
        Command::Wake { action } => match action {
            WakeCommand::Enable => {
                store.set_wake_enabled(true)?;
                if let (Ok(pipe), Ok(thread)) =
                    (std::env::var("CODEX_APP_TOOLS_PIPE_PATH"), std::env::var("CODEX_THREAD_ID"))
                {
                    let peer = format!("codex:{thread}");
                    if store.peer(&peer)?.is_some() {
                        store.register_codex_route(&peer, &pipe, now_ms())?;
                    }
                }
                wake::spawn_daemon(&db)?;
                print_json(&store.wake_status()?);
            }
            WakeCommand::Disable => {
                store.set_wake_enabled(false)?;
                print_json(&store.wake_status()?);
            }
            WakeCommand::Status => print_json(&store.wake_status()?),
            WakeCommand::Run { once } => wake::run_daemon(&store, once)?,
            WakeCommand::CodexCall => unreachable!("handled before opening the store"),
        },
        Command::Continue { off } => {
            let ended = if off { store.end_all_runs(continuation::TURNED_OFF, now_ms())? } else { 0 };
            let runs: Vec<_> = store.runs(20)?.iter().map(continuation::Run::json).collect();
            print_json(&serde_json::json!({"ended": ended, "runs": runs}));
        }
        Command::Mcp { project } => {
            let project = resolve_project(&store, project)?;
            Server::new(store, project).run_stdio()?;
        }
        Command::Hook { .. } | Command::Setup { .. } => unreachable!("handled before opening the store"),
    }
    Ok(())
}
