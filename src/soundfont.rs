//! The built-in reference sound source: simple looped waveforms written as a
//! SoundFont 2 file. It lets every installation hear MIDI structure without
//! downloading instruments; it does not imitate a game sound chip.
//! [`game`] builds the instrument set new renders use.

mod game;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

/// The built-in sounds a render can use. A render record names its source,
/// so the sound of an existing name never changes; a new sound gets a new name.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum SoundSource {
    /// Instruments with their own spectrum and envelope for each General MIDI
    /// program, and a percussion kit.
    #[default]
    GameInstruments,
    /// The four plain waveforms every render used before 0.2.0.
    ReferenceWaveforms,
}

impl SoundSource {
    pub const ALL: [Self; 2] = [Self::GameInstruments, Self::ReferenceWaveforms];

    /// The name in render records.
    pub fn name(self) -> &'static str {
        match self {
            Self::GameInstruments => "game-instruments",
            Self::ReferenceWaveforms => "reference-waveforms",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|source| source.name() == name)
    }

    /// The SoundFont, built once per process.
    pub fn font(self) -> &'static [u8] {
        static GAME: OnceLock<Vec<u8>> = OnceLock::new();
        static REFERENCE: OnceLock<Vec<u8>> = OnceLock::new();
        match self {
            Self::GameInstruments => GAME.get_or_init(game::game_soundfont),
            Self::ReferenceWaveforms => REFERENCE.get_or_init(reference_soundfont),
        }
    }
}

const CYCLE: usize = 64;
const CYCLES: usize = 8;
/// One 64-point cycle at this rate is 440 Hz, MIDI key 69.
const SAMPLE_RATE: u32 = 440 * CYCLE as u32;
const ROOT_KEY: u8 = 69;
const AMPLITUDE: f64 = 0.45 * i16::MAX as f64;

#[derive(Clone, Copy)]
enum Wave {
    Square,
    Pulse25,
    Triangle,
    Saw,
}

const WAVES: [(Wave, &str); 4] = [
    (Wave::Square, "square"),
    (Wave::Pulse25, "pulse25"),
    (Wave::Triangle, "triangle"),
    (Wave::Saw, "saw"),
];

impl Wave {
    /// One point of a zero-mean cycle. Finite windows, envelopes and
    /// processing can still introduce a nonzero mean or boundary steps.
    fn point(self, phase: f64) -> f64 {
        match self {
            Wave::Square => {
                if phase < 0.5 {
                    1.0
                } else {
                    -1.0
                }
            }
            // The ±1 pulse shifted by its mean (-0.5): same swing and
            // harmonics, no offset.
            Wave::Pulse25 => {
                if phase < 0.25 {
                    1.5
                } else {
                    -0.5
                }
            }
            Wave::Triangle => {
                if phase < 0.5 {
                    4.0 * phase - 1.0
                } else {
                    3.0 - 4.0 * phase
                }
            }
            // Centred on each point's half step so the sampled cycle averages zero.
            Wave::Saw => 2.0 * phase - 1.0 + 1.0 / CYCLE as f64,
        }
    }
}

/// Waveform index in [`WAVES`] used for a General MIDI program number.
pub fn waveform_for_program(program: u8) -> usize {
    match program {
        80 => 0,
        81 => 3,
        32..=39 | 8..=15 | 72..=79 | 112..=119 => 2,
        40..=71 | 88..=95 => 3,
        0..=7 | 24..=31 | 104..=111 => 1,
        _ => 0,
    }
}

/// Builds the reference SoundFont. The output is the same on every call.
pub fn reference_soundfont() -> Vec<u8> {
    let mut font = FontBuilder::default();
    for (wave, name) in WAVES {
        let points: Vec<i16> = (0..CYCLE * CYCLES)
            .map(|i| {
                let phase = (i % CYCLE) as f64 / CYCLE as f64;
                (wave.point(phase) * AMPLITUDE).round() as i16
            })
            .collect();
        let looped = CYCLE..points.len() - CYCLE;
        font.sample(name, &points, looped, SAMPLE_RATE, ROOT_KEY);
    }
    // One instrument per waveform with a short envelope and a looped sample.
    for (index, (_, name)) in WAVES.iter().enumerate() {
        font.instrument(
            name,
            &[vec![
                (ATTACK, -11959), // 1 ms
                (RELEASE, -4870), // 60 ms
                (SAMPLE_MODES, 1),
                (SAMPLE_ID, index as i16),
            ]],
        );
    }
    for program in 0..128u16 {
        let wave = waveform_for_program(program as u8);
        let name = format!("{program:03} {}", WAVES[wave].1);
        font.preset(&name, 0, program, wave);
    }
    font.finish("Tunemend reference waveforms")
}

// Generators written by the built-in fonts (SoundFont 2.04, section 8.1.2).
const VIBRATO_TO_PITCH: u16 = 6;
const ENVELOPE_TO_PITCH: u16 = 7;
const FILTER_CUTOFF: u16 = 8;
const ENVELOPE_TO_FILTER: u16 = 11;
const TREMOLO_TO_VOLUME: u16 = 13;
const PAN: u16 = 17;
const TREMOLO_RATE: u16 = 22;
const VIBRATO_DELAY: u16 = 23;
const VIBRATO_RATE: u16 = 24;
const ENVELOPE_DECAY: u16 = 28;
const ENVELOPE_SUSTAIN: u16 = 29;
const ATTACK: u16 = 34;
const DECAY: u16 = 36;
const SUSTAIN: u16 = 37;
const RELEASE: u16 = 38;
const KEY_TO_DECAY: u16 = 40;
const KEY_RANGE: u16 = 43;
const ATTENUATION: u16 = 48;
const COARSE_TUNE: u16 = 51;
const FINE_TUNE: u16 = 52;
const SAMPLE_ID: u16 = 53;
const SAMPLE_MODES: u16 = 54;
const SCALE_TUNING: u16 = 56;
const EXCLUSIVE_CLASS: u16 = 57;

/// Collects samples, instruments and presets and writes a SoundFont 2 file.
#[derive(Default)]
struct FontBuilder {
    samples: Vec<i16>,
    sample_headers: Vec<Vec<u8>>,
    instruments: Vec<Vec<u8>>,
    instrument_bags: Vec<Vec<u8>>,
    instrument_generators: Vec<Vec<u8>>,
    presets: Vec<Vec<u8>>,
    preset_bags: Vec<Vec<u8>>,
    preset_generators: Vec<Vec<u8>>,
}

impl FontBuilder {
    /// Adds a mono sample and returns its index for [`SAMPLE_ID`].
    fn sample(
        &mut self,
        name: &str,
        points: &[i16],
        looped: std::ops::Range<usize>,
        sample_rate: u32,
        root_key: u8,
    ) -> i16 {
        let start = self.samples.len() as u32;
        self.samples.extend(points);
        let end = self.samples.len() as u32;
        // The specification requires 46 zero points after each sample.
        self.samples.extend([0; 46]);
        let mut header = name_field(name);
        for value in [
            start,
            end,
            start + looped.start as u32,
            start + looped.end as u32,
            sample_rate,
        ] {
            header.extend(value.to_le_bytes());
        }
        header.extend([root_key, 0]);
        header.extend(0u16.to_le_bytes());
        header.extend(1u16.to_le_bytes()); // mono sample
        self.sample_headers.push(header);
        self.sample_headers.len() as i16 - 1
    }

    /// Adds an instrument of `zones`, each its generators in file order, and
    /// returns its index.
    fn instrument(&mut self, name: &str, zones: &[Vec<(u16, i16)>]) -> usize {
        self.instruments
            .push([name_field(name), index(&self.instrument_bags)].concat());
        for zone in zones {
            self.instrument_bags
                .push(bag(self.instrument_generators.len()));
            self.instrument_generators
                .extend(zone.iter().map(|&(op, amount)| generator(op, amount)));
        }
        self.instruments.len() - 1
    }

    fn preset(&mut self, name: &str, bank: u16, program: u16, instrument: usize) {
        self.presets
            .push(preset_header(name, program, bank, index(&self.preset_bags)));
        self.preset_bags.push(bag(self.preset_generators.len()));
        self.preset_generators
            .push(generator(41, instrument as i16));
    }

    /// Writes the file; every list ends with its terminal record.
    fn finish(mut self, title: &str) -> Vec<u8> {
        let mut terminal_sample = name_field("EOS");
        terminal_sample.resize(46, 0);
        self.sample_headers.push(terminal_sample);
        self.instruments
            .push([name_field("EOI"), index(&self.instrument_bags)].concat());
        self.instrument_bags
            .push(bag(self.instrument_generators.len()));
        self.instrument_generators.push(generator(0, 0));
        self.presets
            .push(preset_header("EOP", 0, 0, index(&self.preset_bags)));
        self.preset_bags.push(bag(self.preset_generators.len()));
        self.preset_generators.push(generator(0, 0));

        let info = list(
            b"INFO",
            &[
                chunk(b"ifil", &[2u16.to_le_bytes(), 1u16.to_le_bytes()].concat()),
                chunk(b"isng", &zero_terminated("EMU8000")),
                chunk(b"INAM", &zero_terminated(title)),
            ],
        );
        let sample_data: Vec<u8> = self.samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        let sdta = list(b"sdta", &[chunk(b"smpl", &sample_data)]);
        let pdta = list(
            b"pdta",
            &[
                chunk(b"phdr", &self.presets.concat()),
                chunk(b"pbag", &self.preset_bags.concat()),
                chunk(b"pmod", &[0u8; 10]),
                chunk(b"pgen", &self.preset_generators.concat()),
                chunk(b"inst", &self.instruments.concat()),
                chunk(b"ibag", &self.instrument_bags.concat()),
                chunk(b"imod", &[0u8; 10]),
                chunk(b"igen", &self.instrument_generators.concat()),
                chunk(b"shdr", &self.sample_headers.concat()),
            ],
        );
        chunk(b"RIFF", &[b"sfbk".to_vec(), info, sdta, pdta].concat())
    }
}

/// The index the next record of `records` will have, as a file field.
fn index(records: &[Vec<u8>]) -> Vec<u8> {
    (records.len() as u16).to_le_bytes().to_vec()
}

fn preset_header(name: &str, program: u16, bank: u16, bag: Vec<u8>) -> Vec<u8> {
    let mut header = name_field(name);
    header.extend(program.to_le_bytes());
    header.extend(bank.to_le_bytes());
    header.extend(bag);
    header.extend([0u8; 12]);
    header
}

fn name_field(name: &str) -> Vec<u8> {
    let mut field = name.as_bytes().to_vec();
    field.resize(20, 0);
    field
}

fn zero_terminated(text: &str) -> Vec<u8> {
    let mut bytes = text.as_bytes().to_vec();
    bytes.push(0);
    if bytes.len() % 2 == 1 {
        bytes.push(0);
    }
    bytes
}

fn bag(generator_index: usize) -> Vec<u8> {
    [(generator_index as u16).to_le_bytes(), 0u16.to_le_bytes()].concat()
}

fn generator(operator: u16, amount: i16) -> Vec<u8> {
    [operator.to_le_bytes(), amount.to_le_bytes()].concat()
}

fn chunk(id: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = id.to_vec();
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(data);
    if data.len() % 2 == 1 {
        out.push(0);
    }
    out
}

fn list(kind: &[u8; 4], chunks: &[Vec<u8>]) -> Vec<u8> {
    chunk(b"LIST", &[kind.to_vec(), chunks.concat()].concat())
}
