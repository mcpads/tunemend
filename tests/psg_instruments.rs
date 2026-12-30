//! NES and Game Boy channels as voice instruments, measured in renders.

use serde_json::{Value, json};
use tunemend::service::{Service, Status, ToolResponse};

const RATE: usize = 44_100;

struct Song {
    service: Service,
    root: std::path::PathBuf,
    head: String,
    calls: usize,
}

impl Song {
    /// One voice at 120 BPM and 480 PPQ (960 ticks a second), four seconds.
    fn new(name: &str, notes: &[(u64, u64, u8, u8)], lanes: Value) -> Self {
        let root = std::env::temp_dir().join(format!("tunemend-psg-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let mut service = Service::new(&root);
        let notes: Vec<Value> = notes
            .iter()
            .enumerate()
            .map(|(i, (start, duration, pitch, velocity))| {
                json!({"id": format!("n{i}"), "voice": "v", "start": start, "duration": duration,
                    "pitch": pitch, "velocity": velocity})
            })
            .collect();
        let made = service.call(
            "create_project",
            json!({"job_id": "create", "project": "p", "timebase": {"kind": "music", "ppq": 480}, "composition": {
                "tempo_map": [{"tick": 0, "microseconds_per_quarter": 500_000}],
                "voices": [{"id": "v"}], "notes": notes, "control_lanes": lanes, "playback": {"end": 3840}}}),
        );
        assert_eq!(made.status, Status::Ok, "{made:#?}");
        Self {
            service,
            root,
            head: made.result["revision"].as_str().unwrap().to_owned(),
            calls: 0,
        }
    }

    fn assign(&mut self, instrument: Value) -> ToolResponse {
        self.calls += 1;
        let mut instrument = instrument;
        instrument["kind"] = json!("psg");
        self.service.call(
            "edit_project",
            json!({"project": "p", "request": {"job_id": format!("set-{}", self.calls), "base_revision": self.head,
                "scope": {"voices": ["v"]}, "protections": [],
                "operations": [{"op": "set_instrument", "voice": "v", "instrument": instrument}]}}),
        )
    }

    fn render(&mut self) -> ToolResponse {
        self.calls += 1;
        self.service.call(
            "render_preview",
            json!({"job_id": format!("render-{}", self.calls), "project": "p", "layout": {"kind": "full", "loop_passes": 1}}),
        )
    }

    /// The left side of a render with this instrument, and its chip report.
    fn play(&mut self, instrument: Value) -> (Vec<f64>, Value) {
        let set = self.assign(instrument);
        assert_eq!(set.status, Status::Ok, "{set:#?}");
        self.head = set.result["revision"].as_str().unwrap().to_owned();
        let rendered = self.render();
        assert_eq!(rendered.status, Status::Ok, "{rendered:#?}");
        let left = std::fs::read(&rendered.artifacts[0].path).unwrap()[44..]
            .chunks(4)
            .map(|c| f64::from(i16::from_le_bytes([c[0], c[1]])) / 32768.0)
            .collect();
        (left, rendered.result["instruments"]["voices"][0].clone())
    }
}

impl Drop for Song {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn part(samples: &[f64], from: f64, to: f64) -> &[f64] {
    &samples[(from * RATE as f64) as usize..(to * RATE as f64) as usize]
}

fn rms(samples: &[f64]) -> f64 {
    (samples.iter().map(|v| v * v).sum::<f64>() / samples.len() as f64).sqrt()
}

/// Strength of one frequency, by projection.
fn tone(samples: &[f64], hz: f64) -> f64 {
    let (mut re, mut im) = (0.0, 0.0);
    for (i, v) in samples.iter().enumerate() {
        let turn = std::f64::consts::TAU * hz * i as f64 / RATE as f64;
        re += v * turn.cos();
        im += v * turn.sin();
    }
    2.0 * re.hypot(im) / samples.len() as f64
}

fn hz(key: f64) -> f64 {
    440.0 * ((key - 69.0) / 12.0).exp2()
}

/// The key, in tenths of a semitone, whose fundamental is strongest.
fn heard_key(samples: &[f64], around: f64) -> f64 {
    (-40..=40)
        .map(|step| around + f64::from(step) / 10.0)
        .max_by(|a, b| tone(samples, hz(*a)).total_cmp(&tone(samples, hz(*b))))
        .unwrap()
}

#[test]
fn pitched_channels_play_the_written_keys_without_a_dc_level() {
    let mut song = Song::new(
        "pitch",
        &[(0, 960, 60, 100), (1920, 960, 72, 100)],
        json!([]),
    );
    let wave: Vec<u8> = (0..32).map(|i| if i < 16 { i } else { 31 - i }).collect();
    for instrument in [
        json!({"channel": "nes_pulse"}),
        json!({"channel": "nes_triangle"}),
        json!({"channel": "gb_pulse"}),
        json!({"channel": "gb_wave", "wave": wave}),
    ] {
        let (left, report) = song.play(instrument.clone());
        for (from, key) in [(0.2, 60.0), (2.2, 72.0)] {
            let sound = part(&left, from, from + 0.7);
            let heard = heard_key(sound, key);
            assert!(
                (heard - key).abs() < 0.11,
                "{instrument}: {heard} for {key}"
            );
            let mean = sound.iter().sum::<f64>() / sound.len() as f64;
            assert!(mean.abs() < 0.01, "{instrument}: DC {mean}");
            assert!(
                (0.03..0.4).contains(&rms(sound)),
                "{instrument}: {}",
                rms(sound)
            );
        }
        assert!(rms(part(&left, 1.3, 1.9)) < 0.002, "{instrument}: rings on");
        assert!(
            report["chip"]["largest_pitch_error_cents"]
                .as_f64()
                .unwrap()
                < 10.0
        );
    }
}

#[test]
fn volume_release_velocity_and_duty_lists_shape_the_note() {
    let mut song = Song::new(
        "shape",
        &[(0, 960, 60, 127), (1920, 960, 60, 64)],
        json!([]),
    );
    for channel in ["nes_pulse", "gb_pulse"] {
        let (steady, _) = song.play(json!({"channel": channel}));
        let (loud, soft) = (rms(part(&steady, 0.2, 0.9)), rms(part(&steady, 2.2, 2.9)));
        assert!(loud > soft * 1.4, "{channel}: velocity {loud} {soft}");

        let list: Vec<u8> = (0..16).rev().collect();
        let (plucked, _) = song.play(json!({"channel": channel, "volume": list}));
        assert!(rms(part(&plucked, 0.0, 0.03)) > 4.0 * rms(part(&plucked, 0.2, 0.23)));
        assert!(rms(part(&plucked, 0.4, 0.9)) < 0.002);

        let (released, _) = song.play(json!({"channel": channel, "release": vec![6; 30]}));
        assert!(rms(part(&released, 1.1, 1.4)) > 0.01, "{channel}: release");
        assert!(rms(part(&released, 1.65, 1.95)) < 0.002);

        // A 12.5% pulse has a second harmonic; a square has none.
        let (narrow, _) = song.play(json!({"channel": channel, "duty": [0]}));
        let second =
            |s: &[f64]| tone(part(s, 0.2, 0.9), hz(72.0)) / tone(part(s, 0.2, 0.9), hz(60.0));
        assert!(second(&steady) < 0.05 && second(&narrow) > 0.5);
    }
}

#[test]
fn bends_arpeggios_and_vibrato_move_the_pitch() {
    let bend = json!([{"voice": "v", "kind": "pitch_bend_range", "points": [{"at": 0, "value": 2}]},
        {"voice": "v", "kind": "pitch_bend", "points": [{"at": 0, "value": 0}, {"at": 960, "value": 8191}]}]);
    let mut song = Song::new("bend", &[(0, 1920, 60, 100)], bend);
    for channel in ["nes_pulse", "nes_triangle", "gb_pulse"] {
        let (left, report) = song.play(json!({"channel": channel}));
        assert!((heard_key(part(&left, 0.1, 0.9), 60.0) - 60.0).abs() < 0.11);
        let bent = heard_key(part(&left, 1.1, 1.9), 62.0);
        assert!((bent - 62.0).abs() < 0.11, "{channel}: bent to {bent}");
        assert!(report["not_applied"].get("pitch_bend").is_none());
    }
    let mut song = Song::new("arpeggio", &[(0, 1920, 60, 100)], json!([]));
    let (plain, _) = song.play(json!({"channel": "nes_pulse"}));
    let (chord, _) = song.play(json!({"channel": "nes_pulse", "arpeggio": [0, 4, 7]}));
    for key in [64.0, 67.0] {
        let strength = |s: &[f64]| tone(part(s, 0.1, 1.9), hz(key));
        assert!(strength(&chord) > 10.0 * strength(&plain));
    }
    let (wavering, _) = song.play(
        json!({"channel": "nes_pulse", "vibrato": {"cents": 50, "hz": 6.0, "delay_ms": 1000}}),
    );
    let steady = |s: &[f64], from: f64| tone(part(s, from, from + 0.8), hz(60.0));
    assert!((steady(&wavering, 0.1) / steady(&plain, 0.1) - 1.0).abs() < 0.02);
    assert!(steady(&wavering, 1.1) < 0.9 * steady(&plain, 1.1));
}

#[test]
fn noise_drums_differ_and_ring_past_short_notes() {
    let mut song = Song::new(
        "drums",
        &[
            (0, 10, 36, 110),
            (960, 10, 38, 110),
            (1920, 10, 42, 110),
            (2880, 10, 49, 110),
        ],
        json!([]),
    );
    let crossings = |s: &[f64]| {
        s.windows(2)
            .filter(|w| w[0].signum() != w[1].signum())
            .count()
    };
    for channel in ["nes_noise", "gb_noise"] {
        let (left, _) = song.play(json!({"channel": channel, "drums": true}));
        let hit = |at: f64| part(&left, at, at + 0.06);
        for at in [0.0, 1.0, 2.0, 3.0] {
            assert!(rms(hit(at)) > 0.01, "{channel} at {at}: {}", rms(hit(at)));
        }
        assert!(
            crossings(hit(0.0)) * 2 < crossings(hit(1.0)),
            "{channel}: kick below snare"
        );
        assert!(
            rms(part(&left, 3.3, 3.4)) > 0.002,
            "{channel}: the crash rings"
        );
        assert!(
            rms(part(&left, 2.3, 2.9)) < 0.002,
            "{channel}: the hat is short"
        );
    }
}

#[test]
fn unusable_settings_and_chords_are_refused() {
    let mut song = Song::new(
        "refused",
        &[(0, 960, 60, 100), (0, 960, 64, 100)],
        json!([]),
    );
    for (instrument, place) in [
        (json!({"channel": "nes_pulse", "volume": [16]}), "volume"),
        (json!({"channel": "nes_triangle", "duty": [1]}), "duty"),
        (json!({"channel": "gb_wave"}), "wave"),
        (json!({"channel": "gb_wave", "wave": [1, 2]}), "wave"),
        (json!({"channel": "gb_pulse", "drums": true}), "drums"),
        (json!({"channel": "nes_noise", "arpeggio": [1]}), "channel"),
        (
            json!({"channel": "nes_pulse", "vibrato": {"cents": 0, "hz": 5.0}}),
            "vibrato",
        ),
    ] {
        let refused = song.assign(instrument.clone());
        assert_eq!(refused.status, Status::Blocked, "{instrument}");
        assert!(
            refused
                .diagnostics
                .iter()
                .any(|d| d.location.ends_with(place)),
            "{instrument}: {:#?}",
            refused.diagnostics
        );
    }
    assert_eq!(
        song.assign(json!({"channel": "nes_pulse"})).status,
        Status::Ok
    );
    let chord = song.render();
    assert_eq!(chord.status, Status::Blocked);
    assert!(
        chord.diagnostics[0]
            .message
            .contains("plays two notes at once")
    );

    let mut low = Song::new("low", &[(0, 960, 24, 100)], json!([]));
    assert_eq!(
        low.assign(json!({"channel": "nes_pulse"})).status,
        Status::Ok
    );
    let refused = low.render();
    assert_eq!(refused.status, Status::Blocked);
    assert!(refused.diagnostics[0].message.contains("outside the range"));
}

#[test]
fn check_project_points_out_more_channels_than_a_console_has() {
    let root = std::env::temp_dir().join(format!("tunemend-psg-console-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let mut service = Service::new(&root);
    let voices = ["a", "b", "c"];
    let notes: Vec<Value> = voices
        .iter()
        .zip([60, 64, 67])
        .map(|(v, pitch)| json!({"id": v, "voice": v, "start": 0, "duration": 960, "pitch": pitch, "velocity": 90}))
        .collect();
    service.call(
        "create_project",
        json!({"job_id": "create", "project": "p", "timebase": {"kind": "music", "ppq": 480}, "composition": {
            "tempo_map": [{"tick": 0, "microseconds_per_quarter": 500_000}],
            "voices": voices.map(|v| json!({"id": v})), "notes": notes, "playback": {"end": 960}}}),
    );
    let mut found = |base: &str, channels: [&str; 3]| {
        let operations: Vec<Value> = voices
            .iter()
            .zip(channels)
            .map(|(v, c)| json!({"op": "set_instrument", "voice": v, "instrument": {"kind": "psg", "channel": c}}))
            .collect();
        let set = service.call(
            "edit_project",
            json!({"project": "p", "request": {"job_id": base, "base_revision": base, "operations": operations}}),
        );
        assert_eq!(set.status, Status::Ok, "{set:#?}");
        let checked = service.call("check_project", json!({"project": "p"}));
        let findings = checked.result["review"]["findings"]
            .as_array()
            .unwrap()
            .clone();
        findings
            .into_iter()
            .find(|f| f["kind"] == "console_channels")
    };
    let three = found("r1", ["nes_pulse"; 3]).expect("three pulses at once");
    assert_eq!(three["places"][0]["notes"], json!(["a", "b", "c"]));
    assert!(found("r2", ["nes_pulse", "nes_pulse", "nes_triangle"]).is_none());
    // A pan between centre and side, and a chord on one voice.
    let changed = service.call(
        "edit_project",
        json!({"project": "p", "request": {"job_id": "more", "base_revision": "r3", "scope": {"buses": true}, "operations": [
            {"op": "set_mix", "target": {"kind": "voice", "id": "a"}, "pan": 30.0},
            {"op": "add_notes", "notes": [{"id": "d", "voice": "a", "start": 480, "duration": 240, "pitch": 72, "velocity": 90}]}]}}),
    );
    assert_eq!(changed.status, Status::Ok, "{changed:#?}");
    let checked = service.call("check_project", json!({"project": "p"}));
    let findings = checked.result["review"]["findings"].as_array().unwrap();
    let find = |kind: &str| findings.iter().find(|f| f["kind"] == kind).unwrap();
    assert_eq!(find("console_mix")["voices"], json!(["a"]));
    assert_eq!(find("channel_overlap")["voices"], json!(["a"]));
    // The refused voice is named, and the other findings stay.
    let measured = service.call(
        "check_project",
        json!({"project": "p", "measure_audio": true}),
    );
    assert_eq!(measured.status, Status::Ok, "{measured:#?}");
    let findings = measured.result["review"]["findings"].as_array().unwrap();
    let find = |kind: &str| findings.iter().find(|f| f["kind"] == kind).unwrap();
    assert_eq!(find("unplayable_voice")["voices"][0]["voice"], "a");
    find("console_mix");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn game_boy_noise_sounds_while_its_volume_falls() {
    let mut song = Song::new(
        "falling-noise",
        &[(0, 480, 36, 127), (1920, 480, 60, 127)],
        json!([]),
    );
    let falling = json!({"channel": "gb_noise", "volume": [15, 13, 11, 9, 7, 5, 3, 1]});
    let (left, _) = song.play(falling);
    for at in [0.0, 2.0] {
        let start = rms(part(&left, at, at + 0.1));
        let end = rms(part(&left, at + 0.3, at + 0.5));
        assert!(start > 0.03, "at {at}: {start}");
        assert!(end < start / 4.0, "at {at}: {start} falls to {end}");
    }
    let (kick, _) = song.play(json!({"channel": "gb_noise", "drums": true}));
    let ringing = rms(part(&kick, 0.05, 0.1));
    assert!(ringing > 0.02, "the kick lasts: {ringing}");
    assert!(rms(part(&kick, 0.5, 0.9)) < 0.001, "the kick ends");
    let mut hats = Song::new("hats", &[(0, 10, 42, 127), (1920, 10, 46, 127)], json!([]));
    let (hats, _) = hats.play(json!({"channel": "gb_noise", "drums": true}));
    let (closed, open) = (part(&hats, 0.12, 0.2), part(&hats, 2.12, 2.2));
    assert!(rms(closed) * 4.0 < rms(open), "an open hat rings longer");
}

#[test]
fn high_notes_a_channel_cannot_tune_are_named_or_refused() {
    let mut song = Song::new(
        "high",
        &[(0, 960, 118, 100), (960, 960, 69, 100)],
        json!([]),
    );
    let set = song.assign(json!({"channel": "nes_triangle"}));
    assert_eq!(set.status, Status::Ok, "{set:#?}");
    let checked = song.service.call("check_project", json!({"project": "p"}));
    let findings = checked.result["review"]["findings"].as_array().unwrap();
    let off = findings
        .iter()
        .find(|f| f["kind"] == "console_tuning")
        .unwrap();
    assert_eq!(off["places"][0]["notes"], json!(["n0"]));
    assert_eq!(off["count"], 1);
    let mut above = Song::new("above", &[(0, 960, 120, 100)], json!([]));
    above.assign(json!({"channel": "nes_triangle"}));
    assert_eq!(above.render().status, Status::Blocked);
}
