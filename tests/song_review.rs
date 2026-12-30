//! `check_project` advice and the seamless loop layout.

use serde_json::{Value, json};
use tunemend::service::{Service, Status, ToolResponse};

fn ok(service: &mut Service, tool: &str, input: Value) -> ToolResponse {
    let response = service.call(tool, input);
    assert_eq!(response.status, Status::Ok, "{tool}: {response:#?}");
    response
}

/// Lead, a nearly silent pad and a muted-by-lane voice; the loop's last note
/// is still decaying when the loop returns.
fn song(name: &str) -> (Service, std::path::PathBuf) {
    let root = std::env::temp_dir().join(format!("tunemend-song-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let mut service = Service::new(&root);
    let note = |id: &str, voice: &str, start: u64, duration: u64, pitch: u8| json!({"id": id, "voice": voice, "start": start, "duration": duration, "pitch": pitch, "velocity": 100});
    let lane = |voice: &str, kind: &str, value: i32| json!({"voice": voice, "kind": kind, "points": [{"at": 0, "value": value}]});
    ok(
        &mut service,
        "create_project",
        json!({"job_id": "create", "project": "song", "timebase": {"kind": "music", "ppq": 480}, "composition": {
            "tempo_map": [{"tick": 0, "microseconds_per_quarter": 500_000}],
            "voices": [{"id": "lead"}, {"id": "pad"}, {"id": "off"}],
            "notes": [note("a", "lead", 0, 960, 72), note("b", "lead", 1920, 960, 76), note("c", "lead", 7200, 480, 79),
                note("d", "pad", 1920, 1920, 60), note("e", "off", 0, 960, 64)],
            "control_lanes": [lane("lead", "program", 11), lane("pad", "program", 89), lane("off", "program", 80),
                lane("pad", "volume", 20), lane("off", "volume", 0)],
            "playback": {"end": 7680, "loop_start": 1920}}}),
    );
    (service, root)
}

#[test]
fn check_project_points_out_quiet_voices_and_silence() {
    let (mut service, root) = song("review");
    let quick = ok(&mut service, "check_project", json!({"project": "song"}));
    let kinds = |response: &ToolResponse| -> Vec<String> {
        response.result["review"]["findings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["kind"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(kinds(&quick), ["nothing_sounds"]);
    let hole = &quick.result["review"]["findings"][0]["places"][0];
    assert_eq!(hole["position"], "bar 3 beat 1");
    assert!(quick.result.get("report").is_none());

    let full = ok(
        &mut service,
        "check_project",
        json!({"project": "song", "measure_audio": true, "profile": "snes-dsp-voices"}),
    );
    assert_eq!(
        kinds(&full),
        [
            "nothing_sounds",
            "silent_voice",
            "barely_heard_voice",
            "silence"
        ]
    );
    let found = &full.result["review"]["findings"];
    assert_eq!(found[1]["voices"], json!(["off"]));
    assert_eq!(found[2]["voices"], json!(["pad"]));
    assert_eq!(
        full.result["review"]["audio"]["voices"][0]["below_loudest_lu"],
        0.0
    );
    assert!(full.result["report"]["passed"].is_boolean());
    let _ = std::fs::remove_dir_all(&root);
}

fn frames(response: &ToolResponse) -> Vec<[i16; 2]> {
    std::fs::read(&response.artifacts[0].path).unwrap()[44..]
        .chunks(4)
        .map(|c| {
            [
                i16::from_le_bytes([c[0], c[1]]),
                i16::from_le_bytes([c[2], c[3]]),
            ]
        })
        .collect()
}

#[test]
fn a_loop_render_is_the_second_pass_and_repeats_without_a_seam() {
    let (mut service, root) = song("loop");
    let mut render = |job: &str, layout: Value| {
        ok(
            &mut service,
            "render_preview",
            json!({"job_id": job, "project": "song", "layout": layout}),
        )
    };
    let looped = render("loop", json!({"kind": "loop"}));
    let three = frames(&render("three", json!({"kind": "full", "loop_passes": 3})));
    let once = frames(&looped);
    // Intro 2 s, loop 6 s.
    assert_eq!(once.len(), 6 * 44_100);
    assert_eq!(once[..], three[8 * 44_100..14 * 44_100]);
    assert_eq!(once[..], three[14 * 44_100..20 * 44_100]);
    // The last note rings over the start, unlike in the first pass.
    assert_ne!(once[..4410], three[2 * 44_100..2 * 44_100 + 4410]);

    let batch = ok(
        &mut service,
        "render_batch",
        json!({"job_id": "batch", "project": "song", "spans": [{"kind": "loop"}]}),
    );
    assert_eq!(frames(&batch), once);
    let presented = ok(
        &mut service,
        "present_review",
        json!({"job_id": "show", "project": "song", "renders": [{"render": "render-1", "label": "Loop"}]}),
    );
    assert_eq!(presented.status, Status::Ok);
    let second = ok(
        &mut service,
        "present_review",
        json!({"job_id": "again", "project": "song",
            "renders": [{"render": "render-1", "label": "Loop"}, {"render": "render-2", "label": "Three"}]}),
    );
    let page = service.review_page("song", "review-1").unwrap();
    assert_eq!(page["latest"], second.result["presentation"]["id"]);
    assert_eq!(page["is_latest"], false);
    assert_eq!(page["items"][0]["repeat_samples"], json!([0, 6 * 44_100]));
    let waveform = &page["items"][0]["waveform"];
    assert_eq!(waveform.as_array().unwrap().len(), 512);
    let mut reopened = Service::new(&root);
    assert_eq!(
        reopened.review_page("song", "review-1").unwrap()["items"][0]["waveform"],
        *waveform
    );
    assert!(
        page["items"][0].get("loudness_lufs").is_none(),
        "nothing to match"
    );
    let page = service.review_page("song", "review-2").unwrap();
    assert_eq!(
        page["items"][1]["repeat_samples"],
        json!([14 * 44_100, 20 * 44_100])
    );
    for item in page["items"].as_array().unwrap() {
        assert!((-60.0..0.0).contains(&item["loudness_lufs"].as_f64().unwrap()));
    }
    ok(
        &mut service,
        "export_project",
        json!({"job_id": "out", "project": "song", "destination": "out", "named_copies": true}),
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn notes_beyond_the_synthesizer_voices_are_reported() {
    let root = std::env::temp_dir().join(format!("tunemend-song-cut-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let mut service = Service::new(&root);
    let mut cut = |project: &str, count: u64| {
        let notes: Vec<Value> = (0..count)
            .map(|i| json!({"id": format!("n{i}"), "voice": "v", "start": i, "duration": 960, "pitch": 20 + i, "velocity": 50}))
            .collect();
        ok(
            &mut service,
            "create_project",
            json!({"job_id": format!("create-{project}"), "project": project, "timebase": {"kind": "music", "ppq": 480}, "composition": {
                "tempo_map": [{"tick": 0, "microseconds_per_quarter": 500_000}],
                "voices": [{"id": "v"}], "notes": notes, "playback": {"end": 1920}}}),
        );
        let render = ok(
            &mut service,
            "render_preview",
            json!({"job_id": format!("render-{project}"), "project": project, "layout": {"kind": "full", "loop_passes": 1}}),
        );
        render.result["warnings"]
            .as_array()
            .is_some_and(|w| w.iter().any(|w| w["code"] == "notes_cut"))
    };
    assert!(cut("crowded", 70));
    assert!(!cut("fits", 20));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn discarded_audio_leaves_shown_and_shared_files_and_can_be_restored() {
    let (mut service, root) = song("discard");
    let render = |service: &mut Service, job: &str, passes: u32| {
        let made = ok(
            service,
            "render_preview",
            json!({"job_id": job, "project": "song", "layout": {"kind": "full", "loop_passes": passes}}),
        );
        std::path::PathBuf::from(&made.artifacts[0].path)
    };
    let shown = render(&mut service, "one", 1);
    let loose = render(&mut service, "two", 2);
    let sample = render(&mut service, "three", 3);
    let original = std::fs::read(&loose).unwrap();
    ok(
        &mut service,
        "present_review",
        json!({"job_id": "show", "project": "song", "renders": [{"render": "render-1", "label": "A"}]}),
    );
    // The third WAV is also retained as a sound source.
    std::fs::copy(&sample, root.join("sample.wav")).unwrap();
    ok(
        &mut service,
        "load_instrument_source",
        json!({"job_id": "load", "path": "sample.wav"}),
    );
    let discard = |service: &mut Service, job: &str, extra: Value| {
        let mut input = json!({"job_id": job, "project": "song"});
        input
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        service.call("discard_render_audio", input)
    };
    let head = discard(&mut service, "tidy-1", json!({}));
    assert_eq!(
        head.result["discarded"],
        json!([]),
        "the head revision stays"
    );
    let refused = discard(&mut service, "tidy-2", json!({"renders": ["render-1"]}));
    assert_eq!(refused.status, Status::Blocked);
    ok(
        &mut service,
        "edit_project",
        json!({"project": "song", "request": {"job_id": "edit", "base_revision": "r1", "scope": {"buses": true},
            "operations": [{"op": "set_mix", "target": {"kind": "master"}, "volume_db": -1.0}]}}),
    );
    let tidy = discard(&mut service, "tidy-3", json!({}));
    assert_eq!(tidy.result["discarded"], json!(["render-2"]));
    assert_eq!(tidy.result["kept_shared"], json!(["render-3"]));
    assert_eq!(tidy.result["freed_bytes"], original.len() as u64);
    assert!(shown.is_file() && sample.is_file() && !loose.exists());
    ok(
        &mut service,
        "render_batch",
        json!({"job_id": "again", "project": "song", "regenerate_renders": ["render-2"]}),
    );
    assert_eq!(std::fs::read(&loose).unwrap(), original);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_loop_whose_length_is_not_a_whole_sample_count_can_be_delivered() {
    let root = std::env::temp_dir().join(format!("tunemend-loop-length-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let mut service = Service::new(&root);
    // 16 beats of 0.577 s last 407131.2 samples at 44.1 kHz.
    ok(
        &mut service,
        "create_project",
        json!({"job_id": "create", "project": "song", "timebase": {"kind": "music", "ppq": 480}, "composition": {
            "tempo_map": [{"tick": 0, "microseconds_per_quarter": 577_000}], "voices": [{"id": "lead"}],
            "notes": [{"id": "a", "voice": "lead", "start": 0, "duration": 960, "pitch": 72, "velocity": 90}],
            "playback": {"end": 7680, "loop_start": 0}}}),
    );
    let made = ok(
        &mut service,
        "render_preview",
        json!({"job_id": "loop", "project": "song", "layout": {"kind": "loop"}}),
    );
    assert!(made.result["timing"]["tail_seconds"].as_f64().unwrap() >= 0.0);
    ok(
        &mut service,
        "export_project",
        json!({"job_id": "out", "project": "song", "destination": "out"}),
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_refused_argument_is_located() {
    let (mut service, root) = song("located");
    let layout = service.call(
        "render_preview",
        json!({"job_id": "r", "project": "song", "layout": {"kind": "full"}}),
    );
    assert_eq!(layout.diagnostics[0].location, "/layout");
    let operation = service.call(
        "edit_project",
        json!({"project": "song", "request": {"job_id": "e", "base_revision": "r1", "operations": [
            {"op": "delete_notes", "notes": ["a"]}, {"op": "add_note"}]}}),
    );
    assert!(
        operation.diagnostics[0]
            .location
            .starts_with("/request/operations"),
        "{operation:?}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// Two seconds of loop under a delay that rings for much longer.
#[test]
fn a_loop_file_holds_the_echoes_of_every_earlier_pass() {
    let (mut service, root) = song("long-echo");
    ok(
        &mut service,
        "edit_project",
        json!({"project": "song", "request": {"job_id": "echo", "base_revision": "r1", "scope": {"timeline": true},
            "operations": [
                {"op": "remove_notes", "ids": ["c"]},
                {"op": "set_playback", "playback": {"end": 3840, "loop_start": 1920}},
                {"op": "set_effects", "target": {"kind": "voice", "id": "lead"}, "effects": [
                    {"id": "echo", "processor": {"kind": "delay", "time": {"unit": "ms", "ms": 700}, "feedback_percent": 80, "mix_percent": 40}}]}]}}),
    );
    let made = ok(
        &mut service,
        "render_batch",
        json!({"job_id": "loop", "project": "song", "format": "float32", "spans": [{"kind": "loop"}, {"kind": "full", "loop_passes": 20}]}),
    );
    let read = |i: usize| -> Vec<f32> {
        let bytes = std::fs::read(&made.artifacts[i].path).unwrap();
        let wav = tunemend::wav::parse(&bytes).unwrap();
        wav.data
            .chunks(4)
            .map(|c| f32::from_le_bytes(c.try_into().unwrap()))
            .collect()
    };
    let (alone, full) = (read(0), read(1));
    let (intro, pass) = (2 * 44_100 * 2, 2 * 44_100 * 2);
    assert_eq!(alone.len(), pass);
    let settled = &full[intro + 19 * pass..intro + 20 * pass];
    let apart = alone
        .iter()
        .zip(settled)
        .fold(0.0f32, |most, (a, b)| most.max((a - b).abs()));
    assert!(apart < 1e-3, "the settled pass differs by {apart}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn audio_that_cannot_be_made_again_or_was_marked_is_kept() {
    let (mut service, root) = song("keep");
    for job in ["one", "two"] {
        ok(
            &mut service,
            "render_preview",
            json!({"job_id": job, "project": "song", "layout": {"kind": "full", "loop_passes": if job == "one" { 1 } else { 2 }}}),
        );
    }
    ok(
        &mut service,
        "record_feedback",
        json!({"job_id": "note", "project": "song", "text": "here", "marks": [{"render": "render-2", "start_sample": 100}]}),
    );
    ok(
        &mut service,
        "export_project",
        json!({"job_id": "out", "project": "song", "destination": "out"}),
    );
    // The same project from another renderer: other audio, truthfully recorded.
    let folder = root.join("out");
    let wav = folder.join("renders/render-1.wav");
    let mut bytes = std::fs::read(&wav).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 1;
    std::fs::write(&wav, &bytes).unwrap();
    let bundle = folder.join("song.project.json");
    let mut value: Value = serde_json::from_slice(&std::fs::read(&bundle).unwrap()).unwrap();
    use sha2::Digest;
    let hash: String = sha2::Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    value["renders"][0]["sha256"] = json!(hash);
    std::fs::write(&bundle, serde_json::to_vec(&value).unwrap()).unwrap();
    let other = root.join("other");
    std::fs::create_dir_all(&other).unwrap();
    let mut second = Service::new(&other);
    ok(
        &mut second,
        "import_project",
        json!({"job_id": "in", "path": bundle.to_str().unwrap()}),
    );
    ok(
        &mut second,
        "edit_project",
        json!({"project": "song", "request": {"job_id": "edit", "base_revision": "r1", "scope": {"buses": true},
            "operations": [{"op": "set_mix", "target": {"kind": "master"}, "volume_db": -1.0}]}}),
    );
    let tidy = ok(
        &mut second,
        "discard_render_audio",
        json!({"job_id": "tidy", "project": "song"}),
    );
    assert_eq!(tidy.result["discarded"], json!([]));
    assert_eq!(tidy.result["kept_not_restorable"], json!(["render-1"]));
    let gone = ok(
        &mut second,
        "discard_render_audio",
        json!({"job_id": "gone", "project": "song", "renders": ["render-1"], "allow_permanent_loss": true}),
    );
    assert_eq!(gone.result["discarded"], json!(["render-1"]));
    let marked = second.call(
        "discard_render_audio",
        json!({"job_id": "marked", "project": "song", "renders": ["render-2"]}),
    );
    assert_eq!(marked.status, Status::Blocked);
    let _ = std::fs::remove_dir_all(&root);
}
