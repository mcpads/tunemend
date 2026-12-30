//! Hashes of whole renders. A render record promises that its audio can be
//! made again bit for bit, so sound-producing code must not drift unnoticed.
//!
//! When a change is meant to alter existing sound, give the new sound its own
//! name or setting; update a hash here only for a defect fix that the status
//! document names, because stored renders then fail to regenerate.

mod common;

use serde_json::{Value, json};
use tunemend::ProjectBundle;
use tunemend::render::{render, wav_bytes};
use tunemend::review::RenderLayout;
use tunemend::service::{Service, Status};
use tunemend::soundfont::SoundSource;
use tunemend::store::sha256_hex;

/// Compares every scene before failing, so one run shows all new hashes.
fn compare(scenes: &[(&str, String, &str)]) {
    let changed: Vec<String> = scenes
        .iter()
        .filter(|(_, actual, expected)| actual != expected)
        .map(|(name, actual, _)| format!("{name}: {actual}"))
        .collect();
    assert!(
        changed.is_empty(),
        "changed renders:\n{}",
        changed.join("\n")
    );
}

fn played(
    source: SoundSource,
    bundle: &ProjectBundle,
    layout: RenderLayout,
    sample_rate: u32,
) -> String {
    let composition = &bundle.revisions[0].composition;
    let timebase = bundle.project.timebase;
    let audio = render(
        timebase,
        composition,
        &layout,
        None,
        source.font(),
        sample_rate,
    )
    .unwrap();
    sha256_hex(&wav_bytes(&audio))
}

#[test]
fn built_in_sound_renders_keep_their_bytes() {
    use SoundSource::{GameInstruments as Game, ReferenceWaveforms as Reference};
    let (village, chime) = (common::village(), common::chime());
    let full = |loop_passes| RenderLayout::Full { loop_passes };
    let excerpt = RenderLayout::Excerpt {
        start: 5000,
        end: 9000,
    };
    compare(&[
        (
            "sound source",
            sha256_hex(Reference.font()),
            "6904c8d8732795ee8706ea2426ef51bfa092d67e5513342e0543646fe1c58135",
        ),
        (
            "village, two passes",
            played(Reference, &village, full(2), 44_100),
            "d58ae756e1e8196f605e20adeccb194d710436dca9ffc194f0d2c9378ddc22ee",
        ),
        (
            "village, excerpt",
            played(Reference, &village, excerpt, 32_000),
            "dd553ca2f8eb08e1559735b7ad4670be1733c21da2a44487e0cc8d55354417f2",
        ),
        (
            "chime",
            played(Reference, &chime, full(1), 48_000),
            "94140e0573752ae2eed8512c803a3bc670d3748a2a1b6768146fd8d7b34079b1",
        ),
        (
            "game sounds",
            sha256_hex(Game.font()),
            "97252f0a5b7e273a8d59c44ede04d8aadb69d60caa824a6f922b7d2b459361e2",
        ),
        (
            "village, game sounds",
            played(Game, &village, full(2), 44_100),
            "52386fc4d31802b6e1259cf2b5fb3d6205c4ae3d76dbdf91f97ff8e307f9972a",
        ),
    ]);
}

struct Scene(Service, std::path::PathBuf);

impl Scene {
    fn new(name: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("tunemend-golden-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        Self(Service::new(&root), root)
    }

    fn call(&mut self, tool: &str, input: Value) -> Value {
        let response = self.0.call(tool, input);
        assert_eq!(response.status, Status::Ok, "{tool}: {response:#?}");
        response.result
    }

    /// Creates a two-voice piece, applies `operations` and renders it.
    fn render(&mut self, operations: Value) -> String {
        let note = |id: &str, voice: &str, start: u64, duration: u64, pitch: u8| {
            json!({"id": id, "voice": voice, "start": start, "duration": duration,
                "pitch": pitch, "velocity": 96})
        };
        self.call(
            "create_project",
            json!({"job_id": "create", "project": "p", "timebase": {"kind": "music", "ppq": 480},
                "composition": {
                    "tempo_map": [{"tick": 0, "microseconds_per_quarter": 500_000}],
                    "voices": [{"id": "lead"}, {"id": "low"}],
                    "notes": [note("a", "lead", 0, 400, 72), note("b", "lead", 480, 400, 76),
                        note("c", "lead", 960, 900, 79), note("d", "lead", 960, 900, 84),
                        note("e", "low", 0, 900, 48), note("f", "low", 960, 900, 43)],
                    "playback": {"end": 1920}}}),
        );
        self.call(
            "edit_project",
            json!({"project": "p", "request": {"job_id": "edit", "base_revision": "r1",
                "scope": {"buses": true}, "operations": operations}}),
        );
        let rendered = self.0.call(
            "render_preview",
            json!({"job_id": "render", "project": "p", "sound_source": "reference-waveforms", "layout": {"kind": "full", "loop_passes": 1}}),
        );
        assert_eq!(rendered.status, Status::Ok, "{rendered:#?}");
        sha256_hex(&std::fs::read(&rendered.artifacts[0].path).unwrap())
    }
}

impl Drop for Scene {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.1);
    }
}

#[test]
fn chip_instrument_renders_keep_their_bytes() {
    let mut scene = Scene::new("chips");
    // One cycle of a 32-sample triangle, so no platform sine is involved.
    let pcm: Vec<u8> = (0..64i16)
        .flat_map(|i| (((i % 32) - 16).abs() * 1500 - 12_000).to_le_bytes())
        .collect();
    std::fs::write(scene.1.join("pcm"), pcm).unwrap();
    let source = scene.call(
        "load_instrument_source",
        json!({"job_id": "pcm", "path": "pcm"}),
    )["source"]
        .clone();
    let plan = scene.call(
        "prepare_sample",
        json!({"job_id": "plan", "source": source, "encoding": "s16le", "sample_rate": 32000,
            "target": "brr", "loop_offset": 64, "loop_policy": "preserve"}),
    )["plan"]
        .clone();
    let hash = scene.render(json!([
        {"op": "set_instrument", "voice": "lead", "instrument": {"kind": "fm",
            "registers": {"algorithm_feedback": 0x2c, "operators": [[1,30,31,8,4,0x26,0],[2,40,28,6,3,0x26,0],[1,12,31,5,2,0x27,0],[1,10,31,5,2,0x27,0]]},
            "context": {"chip": "ym2612", "clock_hz": 7_670_454, "pan": "center"}, "a4_hz": 440.0,
            "velocity": {"kind": "scale_carrier_tl", "range": 24}}},
        {"op": "set_instrument", "voice": "low", "instrument": {"kind": "snes_brr", "plan": plan,
            "pitch": {"kind": "root", "root_note": 60, "root_register": 4096},
            "envelope": {"kind": "registers", "adsr1": 0x8f, "adsr2": 0xe0, "gain": 0},
            "volume": {"left": 64, "right": 64}, "velocity": {"kind": "scale_volume"}}}
    ]));
    let psg = Scene::new("psg").render(json!([
        {"op": "remove_notes", "ids": ["d"]},
        {"op": "set_instrument", "voice": "lead", "instrument": {"kind": "psg", "channel": "nes_pulse",
            "volume": [15, 13, 11, 10], "release": [5, 3, 1], "duty": [1, 2], "vibrato": {"cents": 20, "hz": 5.5, "delay_ms": 200}}},
        {"op": "set_instrument", "voice": "low", "instrument": {"kind": "psg", "channel": "gb_wave",
            "wave": [0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,15,14,13,12,11,10,9,8,7,6,5,4,3,2,1,0]}}
    ]));
    compare(&[
        (
            "FM and S-DSP",
            hash,
            "44e3a976f63e082d6a6ccc95c1676b463c8c8766f6f02dfded345d5fc3f5a124",
        ),
        (
            "NES and Game Boy",
            psg,
            "72c4a06ddfd796735746dad5be0894d2f2320104664c6d2998816c81762c9e50",
        ),
    ]);
}

/// Mixer gains and effects use the platform math library, whose last bit may
/// differ between systems, so this hash holds where it was recorded.
#[test]
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn mixer_renders_keep_their_bytes() {
    let mut scene = Scene::new("mixer");
    let lead = json!({"kind": "voice", "id": "lead"});
    let hash = scene.render(json!([
        {"op": "add_bus", "bus": {"id": "room", "volume_db": -4.0}},
        {"op": "set_effects", "target": {"kind": "bus", "id": "room"}, "effects": [
            {"id": "delay", "processor": {"kind": "delay", "time": {"unit": "note", "numerator": 1, "denominator": 8},
                "feedback_percent": 30.0, "mix_percent": 60.0}},
            {"id": "verb", "processor": {"kind": "reverb", "room_size_percent": 50.0,
                "damping_percent": 50.0, "mix_percent": 25.0}}]},
        {"op": "set_mix", "target": lead, "volume_db": -5.5, "pan": 30},
        {"op": "set_send", "send": {"voice": "lead", "bus": "room", "gain_db": -6.0}}
    ]));
    compare(&[(
        "mixer with delay and reverb",
        hash,
        "987f443b40a7bd8a19e1a7234632724dfb578cf23d9ee27b8a9475e4902a1f33",
    )]);
}
