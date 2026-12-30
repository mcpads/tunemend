//! Stored work stays usable and inside its workspace: damaged objects,
//! bundles from elsewhere, protections over time and refused sizes.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};
use tunemend::service::{Service, Status, ToolResponse};

fn workspace(name: &str) -> PathBuf {
    let path =
        std::env::temp_dir().join(format!("tunemend-integrity-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).unwrap();
    path
}

fn ok(service: &mut Service, tool: &str, input: Value) -> ToolResponse {
    let response = service.call(tool, input);
    assert_eq!(response.status, Status::Ok, "{tool}: {response:?}");
    response
}

fn refused(service: &mut Service, tool: &str, input: Value) -> ToolResponse {
    let response = service.call(tool, input);
    assert_ne!(response.status, Status::Ok, "{tool}: {response:?}");
    response
}

fn create(service: &mut Service) {
    ok(
        service,
        "create_project",
        json!({"job_id": "create", "project": "p", "timebase": {"kind": "effect"}, "composition": {
            "voices": [{"id": "a"}],
            "notes": [
                {"id": "n1", "voice": "a", "start": 0, "duration": 100_000, "pitch": 60, "velocity": 90},
                {"id": "n2", "voice": "a", "start": 400_000, "duration": 100_000, "pitch": 64, "velocity": 90}],
            "playback": {"end": 600_000}}}),
    );
}

fn render(service: &mut Service, job: &str) -> ToolResponse {
    ok(
        service,
        "render_preview",
        json!({"job_id": job, "project": "p", "layout": {"kind": "full", "loop_passes": 1}}),
    )
}

/// A delivered project with one render, and the folder it lies in.
fn delivery(space: &Path) -> PathBuf {
    let mut service = Service::new(space);
    create(&mut service);
    render(&mut service, "render");
    ok(
        &mut service,
        "export_project",
        json!({"job_id": "export", "project": "p", "destination": "out"}),
    );
    space.join("out")
}

fn change_bundle(folder: &Path, change: impl FnOnce(&mut Value)) {
    let path = folder.join("p.project.json");
    let mut bundle = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    change(&mut bundle);
    std::fs::write(path, bundle.to_string()).unwrap();
}

#[test]
fn a_bundle_cannot_name_files_outside_its_folders() {
    let space = workspace("paths");
    let folder = delivery(&space);
    let mut other = Service::new(space.join("other"));
    let import =
        json!({"job_id": "a", "path": "../out/p.project.json", "missing_renders": "without_audio"});

    change_bundle(&folder, |b| b["renders"][0]["id"] = json!("../../victim"));
    let response = refused(&mut other, "import_project", import.clone());
    assert_eq!(response.diagnostics[0].location, "/renders/0/id");

    change_bundle(&folder, |b| {
        b["renders"][0]["id"] = json!("render-1");
        b["renders"][0]["sha256"] = json!("../../../secret.txt");
    });
    let mut import = import;
    import["job_id"] = json!("b");
    let response = refused(&mut other, "import_project", import);
    assert_eq!(response.diagnostics[0].location, "/renders/0/sha256");
    let _ = std::fs::remove_dir_all(&space);
}

#[test]
fn damaged_audio_is_refused_and_can_be_restored() {
    let space = workspace("damage");
    let mut service = Service::new(&space);
    create(&mut service);
    let object = PathBuf::from(&render(&mut service, "render").artifacts[0].path);
    let intact = std::fs::read(&object).unwrap();
    let damage = || {
        let mut bytes = intact.clone();
        bytes[5000] ^= 0xff;
        std::fs::write(&object, bytes).unwrap();
    };

    damage();
    let export = json!({"job_id": "export", "project": "p", "destination": "out"});
    let response = refused(&mut service, "export_project", export.clone());
    assert!(
        response.summary.contains("regenerate_renders"),
        "{response:?}"
    );
    assert!(!space.join("out").exists());
    refused(
        &mut service,
        "present_review",
        json!({"job_id": "show", "project": "p", "renders": [{"render": "render-1", "label": "A"}]}),
    );
    ok(
        &mut service,
        "render_batch",
        json!({"job_id": "restore", "project": "p", "regenerate_renders": ["render-1"]}),
    );
    assert_eq!(std::fs::read(&object).unwrap(), intact);
    // The refused export was an error, not a recorded answer, so it can be retried.
    ok(&mut service, "export_project", export);

    damage();
    render(&mut service, "again");
    assert_eq!(std::fs::read(&object).unwrap(), intact);
    let _ = std::fs::remove_dir_all(&space);
}

#[test]
fn an_export_that_cannot_be_recorded_can_be_retried() {
    let space = workspace("unrecorded");
    let mut service = Service::new(&space);
    create(&mut service);
    let store = rusqlite::Connection::open(space.join(".tunemend/store.sqlite3")).unwrap();
    store
        .execute_batch(
            "CREATE TRIGGER full BEFORE INSERT ON jobs BEGIN SELECT RAISE(ABORT, 'disk full'); END",
        )
        .unwrap();
    let export = json!({"job_id": "export", "project": "p", "destination": "out"});
    refused(&mut service, "export_project", export.clone());
    assert!(!space.join("out").exists());
    store.execute_batch("DROP TRIGGER full").unwrap();
    ok(&mut service, "export_project", export);
    let _ = std::fs::remove_dir_all(&space);
}

#[test]
fn an_unreadable_job_is_never_treated_as_a_prepared_export() {
    let space = workspace("unreadable-export");
    let mut service = Service::new(&space);
    create(&mut service);
    let request = json!({"job_id":"export","project":"p","destination":"out"});
    ok(&mut service, "export_project", request.clone());
    let path = space.join("out/report.json");
    let original = std::fs::read(&path).unwrap();
    let store = rusqlite::Connection::open(space.join(".tunemend/store.sqlite3")).unwrap();
    store
        .execute(
            "UPDATE jobs SET response = 'incomplete' WHERE job_id = 'export'",
            [],
        )
        .unwrap();
    let error = refused(&mut service, "export_project", request);
    assert_eq!(error.status, Status::Error);
    assert!(!error.replayed);
    assert!(error.summary.contains("cannot be read"), "{error:?}");
    assert_eq!(std::fs::read(path).unwrap(), original);
    let raw: String = store
        .query_row(
            "SELECT response FROM jobs WHERE job_id = 'export'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(raw, "incomplete");
    let _ = std::fs::remove_dir_all(space);
}

// Stop between publishing the folder and committing the final job. Drop the
// original service so recovery cannot depend on its in-memory state.
fn unfinished_export(space: &Path) -> Value {
    let mut service = Service::new(space);
    create(&mut service);
    render(&mut service, "preview");
    let store = rusqlite::Connection::open(space.join(".tunemend/store.sqlite3")).unwrap();
    store
        .execute_batch(
            "CREATE TRIGGER full BEFORE UPDATE ON jobs BEGIN SELECT RAISE(ABORT, 'disk full'); END",
        )
        .unwrap();
    let request = json!({"job_id":"export","project":"p","destination":"out","named_copies":true});
    let failed = refused(&mut service, "export_project", request.clone());
    assert_eq!(failed.status, Status::Error);
    assert!(space.join("out/report.json").is_file());
    store.execute_batch("DROP TRIGGER full").unwrap();
    request
}

#[test]
fn a_retry_preserves_the_published_snapshot_across_later_edits_and_exports() {
    let space = workspace("published");
    let request = unfinished_export(&space);
    let folder = space.join("out");
    let original = std::fs::read(folder.join("p.project.json")).unwrap();
    let mut service = Service::new(&space);
    let mut different = request.clone();
    different["destination"] = json!("other");
    let conflict = refused(&mut service, "export_project", different.clone());
    assert_eq!(
        conflict.diagnostics[0].code,
        tunemend::DiagnosticCode::JobConflict
    );
    assert!(!space.join("other").exists());
    ok(
        &mut service,
        "edit_project",
        json!({"project":"p", "request":{"job_id":"edit",
        "base_revision":"r1","operations":[{"op":"shift_notes","ids":["n1"],"pitch_offset":1}]}}),
    );
    different["job_id"] = json!("second");
    let later = ok(&mut service, "export_project", different);
    assert_eq!(later.result["midi_export"]["revision"], "r2");
    assert_eq!(later.result["midi_export"]["id"], "midi-2");
    let bundle: Value =
        serde_json::from_slice(&std::fs::read(space.join("other/p.project.json")).unwrap())
            .unwrap();
    assert_eq!(bundle["midi_exports"].as_array().unwrap().len(), 1);
    let restored = ok(&mut service, "export_project", request.clone());
    assert!(restored.replayed);
    assert_eq!(restored.result["midi_export"]["id"], "midi-1");
    assert_eq!(restored.result["midi_export"]["revision"], "r1");
    assert_eq!(
        std::fs::read(folder.join("p.project.json")).unwrap(),
        original
    );
    assert_eq!(ok(&mut service, "export_project", request), restored);
    let fresh_job = json!({"job_id":"unrelated","project":"p","destination":"out"});
    let occupied = refused(&mut service, "export_project", fresh_job);
    assert_eq!(
        occupied.diagnostics[0].code,
        tunemend::DiagnosticCode::DuplicateId
    );
    let _ = std::fs::remove_dir_all(space);
}

#[test]
fn a_changed_delivery_is_left_in_place_until_the_original_is_restored() {
    let space = workspace("changed-export");
    let request = unfinished_export(&space);
    let mut service = Service::new(&space);
    let mut retry = || service.call("export_project", request.clone());
    let folder = space.join("out");
    let wav = folder.join("renders/render-1.wav");
    let original = std::fs::read(&wav).unwrap();
    std::fs::write(&wav, b"changed").unwrap();
    assert_eq!(retry().status, Status::Error);
    assert_eq!(std::fs::read(&wav).unwrap(), b"changed");
    std::fs::remove_file(&wav).unwrap();
    assert_eq!(retry().status, Status::Error);
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(folder.join("mix/full.wav"), &wav).unwrap();
        assert_eq!(std::fs::read(&wav).unwrap(), original);
        assert_eq!(retry().status, Status::Error);
        std::fs::remove_file(&wav).unwrap();
    }
    std::fs::write(&wav, original).unwrap();
    let extra = folder.join("renders/notes");
    std::fs::create_dir(&extra).unwrap();
    assert_eq!(retry().status, Status::Error);
    assert!(extra.is_dir());
    std::fs::remove_dir(extra).unwrap();
    assert_eq!(retry().status, Status::Ok);
    let _ = std::fs::remove_dir_all(space);
}

#[test]
fn a_staged_export_can_resume_without_overwriting_a_new_destination() {
    let space = workspace("staged-export");
    let request = unfinished_export(&space);
    let store = tunemend::store::Store::open(&space, false).unwrap();
    let preparation = store.job("export").unwrap().unwrap().response;
    assert_eq!(preparation["status"], "error");
    let staging = Path::new(preparation["result"]["staging"].as_str().unwrap());
    let folder = space.join("out");
    // Recreate the state immediately before the directory rename.
    std::fs::rename(&folder, staging).unwrap();
    std::fs::create_dir(&folder).unwrap();
    let mine = folder.join("my-file");
    std::fs::write(&mine, b"mine").unwrap();
    let mut service = Service::new(&space);
    assert_eq!(
        service.call("export_project", request.clone()).status,
        Status::Error
    );
    assert_eq!(std::fs::read(&mine).unwrap(), b"mine");
    assert!(staging.join("report.json").exists());
    std::fs::remove_file(mine).unwrap();
    let finished = ok(&mut service, "export_project", request);
    assert!(finished.replayed);
    assert!(!staging.exists());
    for file in finished.artifacts {
        let bytes = std::fs::read(file.path).unwrap();
        assert_eq!(tunemend::store::sha256_hex(&bytes), file.sha256);
    }
    assert_eq!(
        store.job("export").unwrap().unwrap().response["status"],
        "ok"
    );
    let _ = std::fs::remove_dir_all(space);
}

#[test]
fn a_controller_value_cannot_reach_into_protected_time() {
    let space = workspace("held");
    let mut service = Service::new(&space);
    create(&mut service);
    let edit = |job: &str, points: Value| {
        json!({"project": "p", "request": {"job_id": job, "base_revision": "r1",
            "operations": [{"op": "set_control_points", "voice": "a", "kind": "volume", "points": points}],
            "protections": [{"voice": "a", "range": {"start": 400_000, "end": 500_000}}]}})
    };
    let response = refused(
        &mut service,
        "edit_project",
        edit("silence", json!([{"at": 0, "value": 0}])),
    );
    assert_eq!(response.diagnostics[0].location, "/protections/0");

    // Outside the protected time the same lane may change freely.
    ok(
        &mut service,
        "edit_project",
        json!({"project": "p", "request": {"job_id": "base", "base_revision": "r1", "operations": [
            {"op": "set_control_points", "voice": "a", "kind": "volume",
             "points": [{"at": 0, "value": 100}, {"at": 300_000, "value": 90}]}]}}),
    );
    let mut before = edit(
        "before",
        json!([{"at": 0, "value": 20}, {"at": 300_000, "value": 90}]),
    );
    before["request"]["base_revision"] = json!("r2");
    before["request"]["scope"] = json!({"range": {"start": 0, "end": 300_000}});
    ok(&mut service, "edit_project", before.clone());
    // The value set last in a scoped range must not last beyond it.
    before["request"]["job_id"] = json!("beyond");
    before["request"]["base_revision"] = json!("r3");
    before["request"]["scope"] = json!({"range": {"start": 0, "end": 200_000}});
    before["request"]["operations"][0]["points"][0]["value"] = json!(30);
    let response = refused(&mut service, "edit_project", before);
    assert_eq!(response.diagnostics[0].location, "/scope");
    let _ = std::fs::remove_dir_all(&space);
}

#[test]
fn positions_and_lengths_past_the_limits_are_refused() {
    let space = workspace("limits");
    let mut service = Service::new(&space);
    create(&mut service);
    let response = refused(
        &mut service,
        "edit_project",
        json!({"project": "p", "request": {"job_id": "wrap", "base_revision": "r1", "operations": [
            {"op": "duplicate_range", "source": {"start": 0, "end": 600_000}, "target_start": u64::MAX - 200_000}]}}),
    );
    assert_eq!(
        response.diagnostics[0].location,
        "/operations/0/target_start"
    );
    ok(
        &mut service,
        "edit_project",
        json!({"project": "p", "request": {"job_id": "long", "base_revision": "r1", "scope": {"timeline": true},
            "operations": [{"op": "set_playback", "playback": {"end": 10_000_000_000_000_000_000u64}}]}}),
    );
    let response = refused(
        &mut service,
        "render_preview",
        json!({"job_id": "huge", "project": "p", "layout": {"kind": "full", "loop_passes": 1}}),
    );
    assert!(response.summary.contains("1800 seconds"), "{response:?}");
    let _ = std::fs::remove_dir_all(&space);
}

#[test]
fn imported_revision_ids_do_not_block_edits() {
    let space = workspace("revisions");
    let folder = delivery(&space);
    change_bundle(&folder, |b| {
        b["project"]["head_revision"] = json!("r7");
        b["revisions"][0]["id"] = json!("r7");
        b["renders"][0]["revision"] = json!("r7");
        b["midi_exports"][0]["revision"] = json!("r7");
    });
    let mut other = Service::new(space.join("other"));
    ok(
        &mut other,
        "import_project",
        json!({"job_id": "in", "path": "../out/p.project.json"}),
    );
    let edited = ok(
        &mut other,
        "edit_project",
        json!({"project": "p", "request": {"job_id": "e", "base_revision": "r7",
            "operations": [{"op": "scale_velocities", "ids": ["n1"], "percent": 90}]}}),
    );
    assert_eq!(edited.result["revision"], "r8");
    let _ = std::fs::remove_dir_all(&space);
}

#[test]
fn arguments_no_command_reads_are_refused() {
    let space = workspace("arguments");
    for arguments in [
        &["call", "create_project", "--workspce", "elsewhere"][..],
        &["call", "create_project", "extra"],
        &["mcp", "--port", "1"],
        &["tools", "all"],
        &["review", "--port"],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_tunemend"))
            .args(arguments)
            .current_dir(&space)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1), "{arguments:?}");
        assert!(output.stdout.is_empty(), "{arguments:?}");
    }
    assert!(!space.join(".tunemend").exists());
    let _ = std::fs::remove_dir_all(&space);
}

#[test]
fn a_range_edit_may_return_to_the_value_that_follows_it() {
    let space = workspace("swell");
    let mut service = Service::new(&space);
    create(&mut service);
    let edit = |service: &mut Service, job: &str, base: &str, points: Value, extra: Value| {
        let mut request = json!({"job_id": job, "base_revision": base,
            "operations": [{"op": "set_control_points", "voice": "a", "kind": "expression", "points": points}]});
        for (key, value) in extra.as_object().unwrap() {
            request[key] = value.clone();
        }
        service.call(
            "edit_project",
            json!({"project": "p", "branch": true, "request": request}),
        )
    };
    let range = json!({"scope": {"range": {"start": 100, "end": 200}}});
    let swell = json!([{"at": 100, "value": 60}, {"at": 150, "value": 127}]);
    let inside = edit(&mut service, "inside", "r1", swell, range.clone());
    assert_eq!(inside.status, Status::Ok, "{inside:#?}");
    // The point that ends the change may sit exactly on the excluded end.
    let ends = json!([{"at": 100, "value": 60}, {"at": 200, "value": 127}]);
    let at_end = edit(&mut service, "end", "r1", ends.clone(), range.clone());
    assert_eq!(at_end.status, Status::Ok, "{at_end:#?}");
    let protected = json!({"protections": [{"voice": "a", "range": {"start": 200, "end": 300}}]});
    let kept = edit(&mut service, "kept", "r1", ends, protected);
    assert_eq!(kept.status, Status::Blocked, "{kept:#?}");
    let open = edit(
        &mut service,
        "open",
        "r1",
        json!([{"at": 100, "value": 60}]),
        range,
    );
    assert_eq!(open.status, Status::Blocked);
    assert!(
        open.diagnostics[0]
            .message
            .contains("the range is 100..200"),
        "{open:#?}"
    );
    let _ = std::fs::remove_dir_all(&space);
}

#[test]
fn refusals_point_at_the_note_that_was_sent() {
    let space = workspace("note-place");
    let mut service = Service::new(&space);
    create(&mut service);
    let mut add = |job: &str, pitch: Value| {
        service.call(
            "edit_project",
            json!({"project": "p", "request": {"job_id": job, "base_revision": "r1", "operations": [{"op": "add_notes", "notes": [
                {"id": "fine", "voice": "a", "start": 0, "duration": 10, "pitch": 90, "velocity": 90},
                {"id": "bad", "voice": "a", "start": 20, "duration": 10, "pitch": pitch, "velocity": 90}]}]}}),
        )
    };
    let high = add("high", json!(130));
    assert_eq!(high.diagnostics[0].location, "/operations/0/notes/1/pitch");
    assert!(high.diagnostics[0].message.contains("`bad`"), "{high:#?}");
    for (job, pitch) in [("wide", json!(300)), ("text", json!("C4"))] {
        let refused = add(job, pitch);
        assert_eq!(
            refused.diagnostics[0].location, "/request/operations/0/notes/1/pitch",
            "{refused:#?}"
        );
    }
    let target = service.call(
        "edit_project",
        json!({"project": "p", "request": {"job_id": "target", "base_revision": "r1",
            "operations": [{"op": "set_mix", "target": "a", "pan": 1.0}]}}),
    );
    assert!(
        target.diagnostics[0]
            .message
            .contains(r#"{"kind": "master"}"#),
        "{target:#?}"
    );
    let _ = std::fs::remove_dir_all(&space);
}

#[test]
fn a_removed_voice_takes_everything_it_had() {
    let space = workspace("remove-voice");
    let mut service = Service::new(&space);
    create(&mut service);
    let edit = |service: &mut Service, job: &str, base: &str, scope: Value, operations: Value| {
        service.call(
            "edit_project",
            json!({"project": "p", "request": {"job_id": job, "base_revision": base, "scope": scope, "operations": operations}}),
        )
    };
    let furnished = edit(
        &mut service,
        "add",
        "r1",
        json!({"buses": true}),
        json!([
        {"op": "add_voice", "voice": {"id": "extra"}},
        {"op": "add_notes", "notes": [{"id": "x", "voice": "extra", "start": 0, "duration": 10, "pitch": 60, "velocity": 90}]},
        {"op": "set_control_points", "voice": "extra", "kind": "volume", "points": [{"at": 0, "value": 90}]},
        {"op": "add_bus", "bus": {"id": "b"}},
        {"op": "set_send", "send": {"voice": "extra", "bus": "b", "gain_db": -6.0}},
        {"op": "set_mix", "target": {"kind": "voice", "id": "extra"}, "pan": 20.0},
        {"op": "set_mix_automation", "target": {"kind": "voice", "id": "extra"}, "parameter": "volume", "points": [{"at": 0, "value": -3.0}]},
        {"op": "set_effects", "target": {"kind": "voice", "id": "extra"}, "effects": [{"id": "r", "processor": {"kind": "reverb", "room_size_percent": 50, "damping_percent": 20, "mix_percent": 20}}]},
        {"op": "set_instrument", "voice": "extra", "instrument": {"kind": "psg", "channel": "nes_pulse"}}]),
    );
    assert_eq!(furnished.status, Status::Ok, "{furnished:#?}");
    let outside = edit(
        &mut service,
        "outside",
        "r2",
        json!({"voices": ["a"]}),
        json!([{"op": "remove_voice", "id": "extra"}]),
    );
    assert_eq!(outside.status, Status::Blocked);
    let removed = edit(
        &mut service,
        "remove",
        "r2",
        json!({"voices": ["extra"]}),
        json!([{"op": "remove_voice", "id": "extra"}]),
    );
    assert_eq!(removed.status, Status::Ok, "{removed:#?}");
    let folder = delivery_of(&mut service, &space);
    let text = std::fs::read_to_string(folder.join("p.project.json")).unwrap();
    let bundle: Value = serde_json::from_str(&text).unwrap();
    let last = bundle["revisions"].as_array().unwrap().last().unwrap();
    assert!(
        !last["composition"].to_string().contains("extra"),
        "{last:#}"
    );
    let _ = std::fs::remove_dir_all(&space);
}

fn delivery_of(service: &mut Service, space: &Path) -> PathBuf {
    ok(
        service,
        "export_project",
        json!({"job_id": "deliver", "project": "p", "destination": "delivered"}),
    );
    space.join("delivered")
}

#[test]
fn a_delivery_of_an_older_revision_says_so_on_both_sides() {
    let space = workspace("older-delivery");
    let mut service = Service::new(&space);
    create(&mut service);
    render(&mut service, "render");
    ok(
        &mut service,
        "edit_project",
        json!({"project": "p", "request": {"job_id": "edit", "base_revision": "r1", "scope": {"buses": true},
            "operations": [{"op": "set_mix", "target": {"kind": "master"}, "volume_db": -1.0}]}}),
    );
    let out = ok(
        &mut service,
        "export_project",
        json!({"job_id": "old", "project": "p", "revision": "r1", "destination": "old"}),
    );
    assert_eq!(out.result["head_revision"], "r2");
    // Another tool may leave the render hash and number its records anyhow.
    let folder = space.join("old");
    change_bundle(&folder, |bundle| {
        bundle["midi_exports"][0]["id"] = json!("midi-2");
        bundle["renders"][0]
            .as_object_mut()
            .unwrap()
            .remove("sha256");
    });
    let import = |name: &str| {
        let space = space.join(name);
        std::fs::create_dir_all(&space).unwrap();
        let mut service = Service::new(&space);
        let path = folder.join("p.project.json");
        let response = service.call(
            "import_project",
            json!({"job_id": "in", "path": path.to_str().unwrap()}),
        );
        (service, response)
    };
    let (mut second, imported) = import("second");
    assert_eq!(imported.status, Status::Ok, "{imported:#?}");
    assert_eq!(imported.result["delivered_revision"], "r1");
    ok(
        &mut second,
        "export_project",
        json!({"job_id": "again", "project": "p", "destination": "again"}),
    );
    std::fs::write(folder.join("renders/render-1.wav"), "not audio").unwrap();
    let (_, refused) = import("third");
    assert_eq!(refused.status, Status::Blocked, "{refused:#?}");
    let _ = std::fs::remove_dir_all(&space);
}
