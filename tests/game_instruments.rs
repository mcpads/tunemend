//! The default sound source, percussion voices and the recorded source name.

mod common;

use midly::{Smf, TrackEventKind};
use serde_json::{Value, json};
use tunemend::service::{Service, Status, ToolResponse};

fn workspace(name: &str) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!("tunemend-game-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

fn ok(service: &mut Service, tool: &str, input: Value) -> ToolResponse {
    let response = service.call(tool, input);
    assert_eq!(response.status, Status::Ok, "{tool}: {response:#?}");
    response
}

/// Fifteen melodic voices, a kick voice and a hat voice.
fn band(service: &mut Service) {
    let mut voices: Vec<Value> = (0..15).map(|i| json!({"id": format!("m{i}")})).collect();
    let mut notes: Vec<Value> = (0..15)
        .map(|i| json!({"id": format!("n{i}"), "voice": format!("m{i}"), "start": 0, "duration": 400, "pitch": 48 + i, "velocity": 60}))
        .collect();
    for (voice, key, start) in [("kick", 36, 0), ("hat", 42, 0), ("hat", 46, 480)] {
        if !voices.iter().any(|v| v["id"] == voice) {
            voices.push(json!({"id": voice, "percussion": true}));
        }
        notes.push(json!({"id": format!("{voice}{start}"), "voice": voice, "start": start, "duration": 60, "pitch": key, "velocity": 110}));
    }
    ok(
        service,
        "create_project",
        json!({"job_id": "create", "project": "band", "timebase": {"kind": "music", "ppq": 480},
            "composition": {"tempo_map": [{"tick": 0, "microseconds_per_quarter": 500_000}],
                "voices": voices, "notes": notes,
                "control_lanes": [{"voice": "hat", "kind": "volume", "points": [{"at": 0, "value": 0}]}],
                "playback": {"end": 960}}}),
    );
}

fn render(service: &mut Service, job: &str, extra: Value) -> (ToolResponse, Vec<u8>) {
    let mut input =
        json!({"job_id": job, "project": "band", "layout": {"kind": "full", "loop_passes": 1}});
    for (key, value) in extra.as_object().unwrap() {
        input[key] = value.clone();
    }
    let response = ok(service, "render_preview", input);
    let bytes = std::fs::read(&response.artifacts[0].path).unwrap();
    (response, bytes)
}

fn unmute(service: &mut Service) {
    ok(
        service,
        "edit_project",
        json!({"project": "band", "request": {"job_id": "unmute", "base_revision": "r1", "operations": [
            {"op": "set_control_points", "voice": "hat", "kind": "volume", "points": []}]}}),
    );
}

fn silent(wav: &[u8]) -> bool {
    wav[44..].iter().all(|b| *b == 0)
}

#[test]
fn percussion_voices_play_the_kit_apart_and_export_on_channel_10() {
    let root = workspace("drums");
    let mut service = Service::new(&root);
    band(&mut service);
    render(&mut service, "all", json!({}));
    // The silent hat lane must not silence the kick on the shared MIDI channel.
    let (_, kick) = render(&mut service, "kick", json!({"voices": ["kick"]}));
    let (_, both) = render(&mut service, "both", json!({"voices": ["kick", "hat"]}));
    let (_, hat) = render(&mut service, "hat", json!({"voices": ["hat"]}));
    assert!(!silent(&kick) && !silent(&both) && silent(&hat));
    // A drum is not a pitched wave: the kick of the plain waves differs.
    let (_, plain) = render(
        &mut service,
        "plain",
        json!({"voices": ["kick"], "sound_source": "reference-waveforms"}),
    );
    assert_ne!(kick, plain);

    // One MIDI channel cannot hold a volume of the hat alone.
    let export = json!({"job_id": "out", "project": "band", "destination": "out"});
    let refused = service.call("export_project", export.clone());
    assert_eq!(refused.diagnostics[0].location, "/export/assignments");
    unmute(&mut service);
    let mut export = export;
    export["job_id"] = json!("out-2");
    ok(&mut service, "export_project", export);
    let midi = std::fs::read(root.join("out/band.mid")).unwrap();
    let smf = Smf::parse(&midi).unwrap();
    let mut drum_keys = Vec::new();
    for event in smf.tracks.iter().flatten() {
        if let TrackEventKind::Midi {
            channel,
            message: midly::MidiMessage::NoteOn { key, vel },
        } = event.kind
            && vel > 0
            && channel == 9
        {
            drum_keys.push(key.as_int());
        }
    }
    drum_keys.sort_unstable();
    assert_eq!(drum_keys, [36, 42, 46]);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_render_record_names_the_sounds_that_restore_it() {
    let root = workspace("records");
    let mut service = Service::new(&root);
    band(&mut service);
    let mut made = Vec::new();
    for (job, extra, name) in [
        ("default", json!({}), "game-instruments"),
        (
            "plain",
            json!({"sound_source": "reference-waveforms"}),
            "reference-waveforms",
        ),
    ] {
        let (response, bytes) = render(&mut service, job, extra);
        assert_eq!(response.result["render"]["sound_source"], name);
        made.push((response.artifacts[0].path.clone(), bytes));
    }
    for (path, _) in &made {
        std::fs::remove_file(path).unwrap();
    }
    ok(
        &mut service,
        "render_batch",
        json!({"job_id": "again", "project": "band", "regenerate_renders": ["render-1", "render-2"]}),
    );
    for (path, bytes) in &made {
        assert_eq!(&std::fs::read(path).unwrap(), bytes);
    }

    unmute(&mut service);
    ok(
        &mut service,
        "export_project",
        json!({"job_id": "out", "project": "band", "destination": "out", "render_audio": "none"}),
    );
    let bundle = root.join("out/band.project.json");
    let text = std::fs::read_to_string(&bundle).unwrap();
    std::fs::write(
        &bundle,
        text.replace("game-instruments", "later-instruments"),
    )
    .unwrap();
    let mut other = Service::new(root.join("other"));
    let response = other.call(
        "import_project",
        json!({"job_id": "in", "path": "../out/band.project.json", "missing_renders": "regenerate"}),
    );
    assert_ne!(response.status, Status::Ok);
    assert!(
        response.summary.contains("later-instruments"),
        "{response:?}"
    );
    let _ = std::fs::remove_dir_all(&root);
}
