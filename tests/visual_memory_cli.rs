//! Visual memory through the binary: a picture saved from a file on the
//! command line and over MCP comes back as an image block, the session-start
//! briefing names it in text, and deleting it removes its stored files.

use std::fs;
use std::io::{Cursor, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use csm_local::project;
use csm_local::visual::base64;
use image::{ImageBuffer, ImageFormat, Rgb};
use serde_json::{json, Value};

struct Sandbox {
    root: PathBuf,
    temp: PathBuf,
}

impl Sandbox {
    fn new() -> Self {
        let temp = fs::canonicalize(std::env::temp_dir()).unwrap();
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let root = temp.join(format!("csm-visual-memory-{}-{nonce}", std::process::id()));
        fs::create_dir(&root).unwrap();
        fs::create_dir_all(root.join("repo/.git")).unwrap();
        fs::create_dir(root.join("home")).unwrap();
        Self { root, temp }
    }

    fn db(&self) -> PathBuf {
        self.root.join("csm.db")
    }

    fn csm(&self, args: &[&str], input: &str) -> String {
        let mut child = Command::new(env!("CARGO_BIN_EXE_csm"))
            .arg("--db")
            .arg(self.db())
            .args(args)
            .current_dir(self.root.join("repo"))
            .env("HOME", self.root.join("home"))
            .env("USERPROFILE", self.root.join("home"))
            .env("CSM_HOME", self.root.join("home"))
            .env_remove("CSM_DB")
            .env_remove("CLAUDE_PROJECT_DIR")
            .env_remove("CSM_CAPTURE_TEXT")
            .env_remove("CSM_BRIEF_BYTES")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
        assert!(out.stderr.is_empty(), "{args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap()
    }

    /// Runs one MCP session making `calls`, and returns their results.
    fn mcp(&self, calls: &[(&str, Value)]) -> Vec<Value> {
        let mut input = vec![
            json!({ "jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {
                "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "regression", "version": "1" }
            }}),
            json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
        ];
        for (i, (name, arguments)) in calls.iter().enumerate() {
            input.push(json!({ "jsonrpc": "2.0", "id": i + 1, "method": "tools/call",
                               "params": { "name": name, "arguments": arguments } }));
        }
        let input: String = input.iter().map(|m| format!("{m}\n")).collect();
        let out = self.csm(&["mcp"], &input);
        let replies: Vec<Value> = out.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
        assert_eq!(replies.len(), calls.len() + 1, "{out}");
        replies[1..].iter().map(|reply| reply["result"].clone()).collect()
    }

    /// Every file in the picture folder beside the database.
    fn stored(&self) -> Vec<PathBuf> {
        let Ok(projects) = fs::read_dir(self.root.join("csm-visuals")) else {
            return Vec::new();
        };
        let mut files: Vec<PathBuf> = projects
            .flat_map(|dir| fs::read_dir(dir.unwrap().path()).unwrap())
            .map(|file| file.unwrap().path())
            .collect();
        files.sort();
        files
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        if let Ok(root) = fs::canonicalize(&self.root) {
            if root.parent() == Some(self.temp.as_path())
                && root.file_name().is_some_and(|name| name.to_string_lossy().starts_with("csm-visual-memory-"))
            {
                let _ = fs::remove_dir_all(root);
            }
        }
    }
}

fn png(width: u32, height: u32, seed: u8) -> Vec<u8> {
    let image = ImageBuffer::from_fn(width, height, |x, y| Rgb([(x * 3) as u8, (y * 5) as u8, seed]));
    let mut out = Cursor::new(Vec::new());
    image.write_to(&mut out, ImageFormat::Png).unwrap();
    out.into_inner()
}

#[test]
fn a_picture_saved_from_a_file_comes_back_as_an_image_and_is_briefed_as_text() {
    let sb = Sandbox::new();
    let sketch = sb.root.join("arena sketch.png");
    fs::write(&sketch, png(64, 48, 1)).unwrap();

    let saved = sb.csm(
        &[
            "visual",
            "save",
            sketch.to_str().unwrap(),
            "--name",
            "arena-layout",
            "--caption",
            "Top-down sketch of the arena",
            "--notes",
            "Spawn A at (-12, 0, 4); scene res://levels/arena.tscn",
            "--tags",
            "level,arena",
            "--importance",
            "4",
        ],
        "",
    );
    assert!(saved.starts_with("Saved #1 (visual \"arena-layout\", version 1). Stored a 64x48 PNG of "), "{saved}");
    let first = sb.stored();
    assert_eq!(first.len(), 1, "{first:?}");
    assert_eq!(fs::read(&first[0]).unwrap(), png(64, 48, 1), "a copy of the file");
    // The memory keeps what was saved, whatever happens to the file.
    fs::write(&sketch, png(64, 48, 2)).unwrap();

    let results = sb.mcp(&[
        ("csm_visual", json!({ "name": "arena-layout" })),
        ("csm_brief", json!({})),
        ("csm_search", json!({ "query": "arena.tscn" })),
        (
            "csm_save_visual",
            json!({ "file": sketch.display().to_string(), "name": "arena-layout", "caption": "Arena with the bridge" }),
        ),
        ("csm_visual", json!({ "name": "arena-layout", "version": 1 })),
        ("csm_checkpoint", json!({ "summary": "Bridge placed", "visuals": ["arena-layout"] })),
    ]);
    for result in &results {
        assert_eq!(result["isError"], false, "{result}");
    }

    let fetched = results[0]["content"].as_array().unwrap();
    let text = fetched[0]["text"].as_str().unwrap();
    assert!(text.contains("\nCaption: Top-down sketch of the arena\n"), "{text}");
    assert!(text.contains("\nNotes:\nSpawn A at (-12, 0, 4); scene res://levels/arena.tscn\n"), "{text}");
    assert!(text.contains(&format!("\nFile: {} (PNG, 64x48 pixels", first[0].display())), "{text}");
    assert_eq!(fetched[1], json!({ "type": "image", "data": base64(&png(64, 48, 1)), "mimeType": "image/png" }));

    let brief = results[1]["content"].as_array().unwrap();
    let text = brief[0]["text"].as_str().unwrap();
    assert!(
        text.contains("\"arena-layout\" v1: Top-down sketch of the arena (64x48 PNG, with notes, saved "),
        "{text}"
    );
    assert!(brief[1]["text"].as_str().unwrap().contains("Notes:\nSpawn A at (-12, 0, 4)"), "{brief:?}");
    assert_eq!(brief[2]["type"], "image");
    assert!(results[2]["content"][0]["text"].as_str().unwrap().starts_with("#1 [visual]"), "{}", results[2]);

    let replaced = results[3]["content"][0]["text"].as_str().unwrap();
    assert!(
        replaced.starts_with("Saved #1 (visual \"arena-layout\", version 2, in place of version 1, which is kept).")
    );
    assert_eq!(results[4]["content"][1]["data"], base64(&png(64, 48, 1)), "the earlier version as it was");
    let checkpoint = results[5]["content"][0]["text"].as_str().unwrap();
    assert!(checkpoint.ends_with(" recorded. Pictures: \"arena-layout\" v2."), "{checkpoint}");

    let both = sb.stored();
    assert_eq!(both.len(), 2, "{both:?}");
    let second = both.iter().find(|f| **f != first[0]).unwrap();
    assert_eq!(fs::read(second).unwrap(), png(64, 48, 2));

    // The session-start briefing is text: which pictures exist and where.
    let project = project::resolve(&sb.root.join("repo"));
    let hook = sb.csm(
        &["hook", "codex"],
        &json!({ "hook_event_name": "SessionStart", "session_id": "next", "cwd": project, "source": "startup" })
            .to_string(),
    );
    let hook: Value = serde_json::from_str(&hook).unwrap();
    let context = hook["hookSpecificOutput"]["additionalContext"].as_str().unwrap();
    assert!(context.contains("Saved pictures (csm_visual with a name returns one; each file also opens as an image):"));
    assert!(context.contains("\"arena-layout\" v2: Arena with the bridge (64x48 PNG, saved "), "{context}");
    assert!(context.contains(&format!("; file {})", second.display())), "{context}");
    assert!(context.contains("Bridge placed\n  Picture: \"arena-layout\" v2: Arena with the bridge"), "{context}");
    assert!(!context.contains(&base64(&png(64, 48, 2))[..60]), "no image data in a hook's text");

    let listed = sb.csm(&["visual", "list"], "");
    assert!(listed.contains("\n  \"arena-layout\" v2 (64x48 PNG, saved "), "{listed}");
    let shown = sb.csm(&["visual", "show", "arena-layout", "--version", "1"], "");
    assert!(shown.contains("version 1 of 2; the current one is version 2"), "{shown}");
    assert!(sb.csm(&["status"], "").contains("saved pictures in this project: 1 (2 versions)"));
    let export: Value = serde_json::from_str(&sb.csm(&["export"], "")).unwrap();
    assert_eq!(export["visuals"].as_array().unwrap().len(), 2, "{export}");
    assert_eq!(export["memories"][0]["kind"], "visual");

    let deleted = sb.csm(&["delete", "1"], "");
    assert_eq!(deleted.trim(), "Deleted #1 and the 2 stored picture file(s) of its versions.");
    assert!(sb.stored().is_empty(), "{:?}", sb.stored());
    assert_eq!(sb.csm(&["visual", "list"], "").trim(), "No visuals saved for this project yet.");
}
