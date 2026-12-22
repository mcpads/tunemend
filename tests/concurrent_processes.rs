//! Separate `tunemend` processes changing one workspace at the same time.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use serde_json::{Value, json};

fn workspace(name: &str) -> PathBuf {
    let path =
        std::env::temp_dir().join(format!("tunemend-concurrent-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).unwrap();
    path
}

fn start(workspace: &Path, tool: &str, input: &Value) -> Child {
    let mut child = Command::new(env!("CARGO_BIN_EXE_tunemend"))
        .args(["call", tool, "--workspace"])
        .arg(workspace)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.to_string().as_bytes())
        .unwrap();
    child
}

fn finish(child: Child) -> Value {
    serde_json::from_slice(&child.wait_with_output().unwrap().stdout).unwrap()
}

fn call(workspace: &Path, tool: &str, input: Value) -> Value {
    finish(start(workspace, tool, &input))
}

/// Starts every call before waiting for any of them.
fn together(workspace: &Path, calls: &[(&str, Value)]) -> Vec<Value> {
    let children: Vec<Child> = calls
        .iter()
        .map(|(tool, input)| start(workspace, tool, input))
        .collect();
    children.into_iter().map(finish).collect()
}

fn create(workspace: &Path) {
    let created = call(
        workspace,
        "create_project",
        json!({"job_id": "create", "project": "p", "timebase": {"kind": "effect"}, "composition": {
            "voices": [{"id": "lead"}],
            "notes": [{"id": "n1", "voice": "lead", "start": 0, "duration": 100_000, "pitch": 72, "velocity": 80}],
            "playback": {"end": 1_000_000}}}),
    );
    assert_eq!(created["status"], "ok", "{created}");
}

fn render(job: &str, end: u64) -> (&'static str, Value) {
    (
        "render_preview",
        json!({"job_id": job, "project": "p", "layout": {"kind": "excerpt", "start": 0, "end": end}}),
    )
}

#[test]
fn simultaneous_renders_keep_every_record() {
    let space = workspace("renders");
    create(&space);
    let calls: Vec<_> = (0..4)
        .map(|k| render(&format!("render-job-{k}"), 200_000 + k * 100_000))
        .collect();
    let answers = together(&space, &calls);
    let mut ids: Vec<String> = answers
        .iter()
        .map(|a| {
            assert_eq!(a["status"], "ok", "{a}");
            a["result"]["render"]["id"].as_str().unwrap().to_owned()
        })
        .collect();
    ids.sort();
    assert_eq!(ids, ["render-1", "render-2", "render-3", "render-4"]);
    // Each id still names the audio its own call reported.
    for answer in &answers {
        let render = &answer["result"]["render"];
        let measured = call(
            &space,
            "measure_audio",
            json!({"audio": {"project": "p", "render": render["id"]}}),
        );
        assert_eq!(measured["status"], "ok", "{measured}");
        assert!(
            measured
                .to_string()
                .contains(render["sha256"].as_str().unwrap()),
            "{measured}"
        );
    }
    let _ = std::fs::remove_dir_all(&space);
}

#[test]
fn one_job_id_cannot_succeed_with_two_requests() {
    let space = workspace("jobs");
    create(&space);
    let answers = together(&space, &[render("same", 200_000), render("same", 300_000)]);
    let mut outcomes: Vec<&str> = answers
        .iter()
        .map(|a| match a["status"].as_str().unwrap() {
            "ok" => "ok",
            _ => a["diagnostics"][0]["code"].as_str().unwrap(),
        })
        .collect();
    outcomes.sort();
    assert_eq!(outcomes, ["job_conflict", "ok"], "{answers:?}");
    let _ = std::fs::remove_dir_all(&space);
}

#[test]
fn simultaneous_brief_and_edit_both_survive() {
    let space = workspace("updates");
    create(&space);
    for round in 1..=5 {
        let purpose = format!("purpose {round}");
        let answers = together(
            &space,
            &[
                (
                    "edit_project",
                    json!({"project": "p", "request": {"job_id": format!("edit-{round}"),
                        "base_revision": format!("r{round}"),
                        "operations": [{"op": "shift_notes", "ids": ["n1"], "pitch_offset": 1}]}}),
                ),
                (
                    "update_brief",
                    json!({"job_id": format!("brief-{round}"), "project": "p", "brief": {"purpose": purpose}}),
                ),
            ],
        );
        for answer in &answers {
            assert_eq!(answer["status"], "ok", "{answer}");
        }
        let summary = call(
            &space,
            "inspect_project",
            json!({"project": "p", "view": "summary"}),
        )
        .to_string();
        assert!(
            summary.contains(&format!("\"head_revision\":\"r{}\"", round + 1)),
            "{summary}"
        );
        assert!(summary.contains(&purpose), "{summary}");
    }
    let _ = std::fs::remove_dir_all(&space);
}
