//! The game instrument set: every General MIDI program with a spectrum and
//! envelope of its family, and a percussion kit on bank 128. Everything is
//! computed here from harmonic series, decaying partials and noise; nothing is
//! sampled from an instrument, a game or another sound set.
//!
//! Each tone is stored once per octave with only the harmonics that stay
//! below [`TOP_HZ`] at the top of that octave, so high notes do not alias.

use super::*;
use crate::synth::math::{exp2, log2, sin_cos};

/// Highest harmonic frequency kept in a tone.
const TOP_HZ: f64 = 17_000.0;
/// Root keys of the octave samples: every A, whose frequency times a power
/// of two is a whole sample rate.
const ROOTS: [u8; 10] = [9, 21, 33, 45, 57, 69, 81, 93, 105, 117];
const RMS: f64 = 0.3 * i16::MAX as f64;
const PEAK: f64 = 0.95 * i16::MAX as f64;
const KIT_RATE: u32 = 44_100;

/// Attenuation per program that brings all of them to a similar loudness,
/// from the loudest 200 ms of a note, K-weighted, in the program's register.
#[rustfmt::skip]
const TRIM_DB: [u8; 128] = [
    1, 1, 1, 1, 1, 1, 3, 0, 1, 1, 1, 2, 0, 0, 3, 1,
    5, 5, 6, 8, 4, 5, 4, 5, 0, 0, 0, 1, 0, 3, 4, 2,
    0, 0, 0, 0, 0, 0, 0, 0, 4, 4, 3, 2, 6, 0, 0, 0,
    4, 4, 4, 4, 5, 5, 5, 1, 5, 4, 3, 3, 3, 5, 4, 4,
    4, 4, 4, 2, 4, 4, 0, 4, 4, 4, 4, 4, 4, 4, 4, 4,
    4, 4, 4, 4, 5, 5, 7, 8, 6, 4, 4, 5, 6, 4, 5, 4,
    1, 4, 1, 2, 2, 4, 0, 4, 0, 0, 0, 0, 0, 5, 4, 4,
    1, 0, 1, 0, 0, 0, 0, 6, 0, 2, 3, 0, 8, 0, 4, 1,
];

/// A harmonic spectrum.
#[derive(Clone, Copy, PartialEq)]
enum Tone {
    Sine,
    Triangle,
    /// A pulse wave with this duty cycle in percent.
    Pulse(u8),
    Saw,
    /// Struck or plucked string: a softened saw missing every seventh partial.
    String,
    /// Drawbar organ.
    Organ,
    /// Mostly odd harmonics, falling faster than a square.
    Reed,
    /// Harmonics rising to the third and then falling.
    Brass,
    /// Strong fundamental, weak second and third.
    Flute,
    /// Harmonics near two vowel formants.
    Voice,
    /// Fundamental with a bright fourteenth, as an electric piano tine.
    Tine,
    /// White noise; its colour follows the key by half the usual tuning.
    Noise,
}

impl Tone {
    /// Amplitude of harmonic `n` of a tone with fundamental `hz`.
    fn harmonic(self, n: usize, hz: f64) -> f64 {
        let k = n as f64;
        let odd = n % 2 == 1;
        let bell = |centre: f64, width: f64| {
            let x = (k * hz - centre) / width;
            1.0 / (1.0 + x * x)
        };
        match self {
            Tone::Sine => f64::from(n == 1),
            Tone::Triangle if odd => (if n % 4 == 1 { 1.0 } else { -1.0 }) / (k * k),
            Tone::Triangle => 0.0,
            Tone::Pulse(duty) => sin_cos(std::f64::consts::PI * k * f64::from(duty) / 100.0).0 / k,
            Tone::Saw => 1.0 / k,
            Tone::String if n.is_multiple_of(7) => 0.0,
            Tone::String => 1.0 / (k * (1.0 + 0.12 * k)),
            Tone::Organ => match n {
                1 => 1.0,
                2 => 0.8,
                3 => 0.5,
                4 => 0.45,
                6 => 0.25,
                8 => 0.3,
                _ => 0.0,
            },
            Tone::Reed => (if odd { 1.0 } else { 0.25 }) / (k * (1.0 + 0.04 * k)),
            Tone::Brass => k / (1.0 + (k / 3.0) * (k / 3.0) * (k / 3.0)),
            Tone::Flute => match n {
                1 => 1.0,
                2 => 0.22,
                3 => 0.1,
                4 => 0.03,
                _ => 0.0,
            },
            Tone::Voice => (bell(650.0, 220.0) + 0.45 * bell(1150.0, 260.0) + 0.04) / k.min(6.0),
            Tone::Tine => match n {
                1 => 1.0,
                2 => 0.12,
                14 => 0.1,
                _ => 0.0,
            },
            Tone::Noise => 0.0,
        }
    }

    fn name(self) -> String {
        match self {
            Tone::Pulse(duty) => format!("pulse{duty}"),
            Tone::Sine => "sine".into(),
            Tone::Triangle => "triangle".into(),
            Tone::Saw => "saw".into(),
            Tone::String => "string".into(),
            Tone::Organ => "organ".into(),
            Tone::Reed => "reed".into(),
            Tone::Brass => "brass".into(),
            Tone::Flute => "flute".into(),
            Tone::Voice => "voice".into(),
            Tone::Tine => "tine".into(),
            Tone::Noise => "noise".into(),
        }
    }

    /// Three cycles at the octave root `key`, and their sample rate.
    fn points(self, key: u8) -> (Vec<i16>, u32) {
        let hz = 440.0 * exp2((f64::from(key) - 69.0) / 12.0);
        let highest = hz * exp2(6.0 / 12.0);
        let harmonics = ((TOP_HZ / highest) as usize).clamp(1, 256);
        let cycle = (harmonics * 4).next_power_of_two().max(64);
        let wave: Vec<f64> = (0..cycle)
            .map(|i| {
                (1..=harmonics)
                    .map(|n| {
                        // Reduced first, so high harmonics stay exact.
                        let phase = (i * n % cycle) as f64 / cycle as f64;
                        self.harmonic(n, hz) * sin_cos(std::f64::consts::TAU * phase).0
                    })
                    .sum()
            })
            .collect();
        let rms = (wave.iter().map(|v| v * v).sum::<f64>() / cycle as f64).sqrt();
        let peak = wave.iter().fold(0.0f64, |peak, v| peak.max(v.abs()));
        let scale = (RMS / rms).min(PEAK / peak);
        let cycle_points: Vec<i16> = wave.iter().map(|v| (v * scale).round() as i16).collect();
        (cycle_points.repeat(3), (hz * cycle as f64).round() as u32)
    }
}

/// One oscillator of a patch.
#[derive(Clone, Copy)]
struct Layer {
    tone: Tone,
    semitones: i16,
    cents: i16,
    /// Attenuation in decibels.
    down_db: f64,
    /// Decay relative to the patch, for partials that die away sooner.
    decay: f64,
    /// Percent right of centre.
    pan: i16,
}

const fn layer(tone: Tone) -> Layer {
    Layer {
        tone,
        semitones: 0,
        cents: 0,
        down_db: 0.0,
        decay: 1.0,
        pan: 0,
    }
}

/// Two copies `cents` apart, left and right of centre.
fn wide(tone: Tone, cents: i16) -> Vec<Layer> {
    [-1, 1]
        .map(|side| Layer {
            cents: side * cents / 2,
            down_db: 3.0,
            pan: side * 25,
            ..layer(tone)
        })
        .to_vec()
}

fn with(mut layers: Vec<Layer>, more: Layer) -> Vec<Layer> {
    layers.push(more);
    layers
}

/// A quiet or short partial `semitones` above the fundamental.
fn partial(semitones: i16, cents: i16, down_db: f64, decay: f64) -> Layer {
    Layer {
        semitones,
        cents,
        down_db,
        decay,
        ..layer(Tone::Sine)
    }
}

/// An instrument. Times are in seconds; decay is the time to fall 100 dB.
struct Patch {
    layers: Vec<Layer>,
    attack: f64,
    decay: f64,
    /// Decibels below the peak while held; 100 is silence.
    sustain_db: f64,
    release: f64,
    /// Low-pass cutoff, how many octaves the envelope opens it, and how fast
    /// that closes.
    filter: Option<(f64, f64, f64)>,
    /// Depth in cents, rate in Hz and delay.
    vibrato: Option<(i16, f64, f64)>,
    /// Depth in decibels and rate in Hz.
    tremolo: Option<(f64, f64)>,
    /// Starting pitch offset in cents and how fast it settles.
    bend: Option<(i16, f64)>,
}

fn held(layers: Vec<Layer>, attack: f64, release: f64) -> Patch {
    Patch {
        layers,
        attack,
        decay: 1.0,
        sustain_db: 0.0,
        release,
        filter: None,
        vibrato: None,
        tremolo: None,
        bend: None,
    }
}

fn struck(layers: Vec<Layer>, decay: f64, release: f64) -> Patch {
    Patch {
        decay,
        sustain_db: 100.0,
        ..held(layers, 0.001, release)
    }
}

impl Patch {
    fn filter(mut self, hz: f64, octaves: f64, decay: f64) -> Self {
        self.filter = Some((hz, octaves, decay));
        self
    }

    fn vibrato(mut self, cents: i16, hz: f64, delay: f64) -> Self {
        self.vibrato = Some((cents, hz, delay));
        self
    }

    fn tremolo(mut self, db: f64, hz: f64) -> Self {
        self.tremolo = Some((db, hz));
        self
    }

    fn bend(mut self, cents: i16, seconds: f64) -> Self {
        self.bend = Some((cents, seconds));
        self
    }

    fn sustain(mut self, down_db: f64, decay: f64) -> Self {
        (self.sustain_db, self.decay) = (down_db, decay);
        self
    }

    fn zones(&self, samples: &[(Tone, Vec<i16>)], trim_db: u8) -> Vec<Vec<(u16, i16)>> {
        let mut zones = Vec::new();
        for layer in &self.layers {
            let (_, ids) = samples
                .iter()
                .find(|(tone, _)| *tone == layer.tone)
                .expect("every tone of the patches is sampled");
            let noise = layer.tone == Tone::Noise;
            for (&root, &sample) in ROOTS.iter().zip(ids) {
                // Keys whose sounding pitch lies in this sample's octave.
                let root = i16::from(root) - layer.semitones;
                let (low, high) = (root - 6, root + 5);
                // The end samples reach the ends of the keyboard.
                let low = if sample == ids[0] { 0 } else { low.max(0) };
                let high = if sample == ids[ids.len() - 1] {
                    127
                } else {
                    high.min(127)
                };
                if low > high {
                    continue;
                }
                let mut zone = vec![(KEY_RANGE, low | high << 8)];
                let mut set = |generator, amount: f64| {
                    zone.push((generator, amount.round() as i16));
                };
                if let Some((cents, hz, delay)) = self.vibrato {
                    set(VIBRATO_TO_PITCH, cents.into());
                    set(VIBRATO_DELAY, timecents(delay));
                    set(VIBRATO_RATE, absolute_cents(hz));
                }
                if let Some((db, hz)) = self.tremolo {
                    set(TREMOLO_TO_VOLUME, db * 10.0);
                    set(TREMOLO_RATE, absolute_cents(hz));
                }
                if let Some((cutoff, octaves, seconds)) = self.filter {
                    set(FILTER_CUTOFF, absolute_cents(cutoff));
                    set(ENVELOPE_TO_FILTER, octaves * 1200.0);
                    set(ENVELOPE_DECAY, timecents(seconds));
                    set(ENVELOPE_SUSTAIN, 1000.0);
                }
                if let Some((cents, seconds)) = self.bend {
                    set(ENVELOPE_TO_PITCH, cents.into());
                    set(ENVELOPE_DECAY, timecents(seconds));
                    set(ENVELOPE_SUSTAIN, 1000.0);
                }
                set(PAN, f64::from(layer.pan) * 10.0);
                set(ATTACK, timecents(self.attack));
                set(DECAY, timecents(self.decay * layer.decay));
                set(SUSTAIN, self.sustain_db * 10.0);
                set(RELEASE, timecents(self.release));
                if self.sustain_db >= 100.0 {
                    // High strings and bars ring shorter: half per two octaves.
                    set(KEY_TO_DECAY, 50.0);
                }
                set(ATTENUATION, (f64::from(trim_db) + layer.down_db) * 10.0);
                set(COARSE_TUNE, layer.semitones.into());
                set(FINE_TUNE, layer.cents.into());
                set(SAMPLE_MODES, 1.0);
                if noise {
                    set(SCALE_TUNING, 50.0);
                }
                zone.push((SAMPLE_ID, sample));
                zones.push(zone);
            }
        }
        zones
    }
}

fn timecents(seconds: f64) -> f64 {
    1200.0 * log2(seconds)
}

/// Cents above 8.176 Hz, the unit of filter and LFO frequencies.
fn absolute_cents(hz: f64) -> f64 {
    6900.0 + 1200.0 * log2(hz / 440.0)
}

/// The patch of a General MIDI program.
fn patch(program: u8) -> Patch {
    use Tone::*;
    let one = |tone| vec![layer(tone)];
    let bars = |second: Layer, third: Layer| vec![layer(Sine), second, third];
    match program {
        // Pianos and keyboards
        0..=3 => struck(
            if program == 3 {
                wide(String, 14)
            } else {
                one(String)
            },
            9.0,
            0.25,
        )
        .filter(
            [2200.0, 3200.0, 2800.0, 2200.0][usize::from(program)],
            1.6,
            1.2,
        ),
        4 => struck(one(Tine), 8.0, 0.25).tremolo(1.0, 4.5),
        5 => struck(with(one(Tine), partial(12, 4, 10.0, 0.5)), 7.0, 0.25),
        6 => struck(
            with(
                one(Pulse(12)),
                Layer {
                    semitones: 12,
                    down_db: 8.0,
                    ..layer(Pulse(12))
                },
            ),
            5.0,
            0.08,
        ),
        7 => struck(one(Pulse(25)), 4.0, 0.05).filter(1800.0, 2.0, 0.4),
        // Tuned percussion
        8 => struck(
            bars(partial(24, 0, 10.0, 0.4), partial(36, 0, 18.0, 0.2)),
            5.0,
            0.5,
        ),
        9 => struck(
            bars(partial(29, -20, 9.0, 0.35), partial(41, 0, 16.0, 0.15)),
            5.0,
            0.8,
        ),
        10 => struck(
            bars(partial(24, 6, 8.0, 0.5), partial(31, 0, 14.0, 0.3)),
            6.0,
            1.0,
        ),
        11 => struck(
            bars(partial(24, 0, 14.0, 0.3), partial(39, 0, 24.0, 0.1)),
            10.0,
            0.6,
        )
        .tremolo(2.0, 5.0),
        12 => struck(
            bars(partial(24, 0, 10.0, 0.25), partial(40, 0, 18.0, 0.1)),
            2.5,
            0.3,
        ),
        13 => struck(
            bars(partial(19, 2, 7.0, 0.4), partial(34, 0, 13.0, 0.2)),
            1.4,
            0.2,
        ),
        14 => struck(
            bars(partial(12, 30, 5.0, 0.8), partial(17, 40, 8.0, 0.6)),
            14.0,
            1.5,
        ),
        15 => struck(wide(String, 10), 5.0, 0.6),
        // Organs and free reeds
        16 | 17 => held(one(Organ), 0.004, 0.05).vibrato(6, 6.0, 0.05),
        18 => held(
            with(
                one(Organ),
                Layer {
                    semitones: 12,
                    down_db: 9.0,
                    ..layer(Pulse(50))
                },
            ),
            0.003,
            0.05,
        )
        .tremolo(1.5, 6.5),
        19 => held(
            with(
                wide(Organ, 6),
                Layer {
                    semitones: 12,
                    down_db: 9.0,
                    ..layer(Organ)
                },
            ),
            0.03,
            0.4,
        ),
        20 => held(one(Reed), 0.05, 0.1),
        21 | 23 => held(wide(Reed, 16), 0.04, 0.08),
        22 => held(one(Reed), 0.03, 0.08)
            .filter(3500.0, 0.0, 1.0)
            .vibrato(14, 5.5, 0.25),
        // Guitars
        24 | 25 => struck(one(String), if program == 24 { 4.0 } else { 5.0 }, 0.15).filter(
            if program == 24 { 1500.0 } else { 2600.0 },
            1.8,
            0.5,
        ),
        26 => struck(one(String), 4.0, 0.15).filter(1200.0, 1.2, 0.5),
        27 => struck(one(Pulse(25)), 5.0, 0.15).filter(1800.0, 1.5, 0.7),
        28 => struck(one(Pulse(25)), 0.9, 0.05).filter(900.0, 1.6, 0.15),
        29 => held(one(Pulse(40)), 0.002, 0.08)
            .filter(2600.0, 0.8, 0.5)
            .sustain(5.0, 8.0),
        30 => held(
            with(
                wide(Saw, 14),
                Layer {
                    semitones: 7,
                    down_db: 6.0,
                    ..layer(Pulse(50))
                },
            ),
            0.002,
            0.08,
        )
        .filter(3200.0, 0.8, 0.5)
        .sustain(4.0, 8.0),
        31 => struck(
            vec![
                Layer {
                    semitones: 12,
                    ..layer(Sine)
                },
                partial(24, 0, 8.0, 0.6),
            ],
            6.0,
            0.3,
        ),
        // Basses
        32 => {
            struck(with(one(Triangle), partial(12, 0, 9.0, 0.5)), 3.5, 0.1).filter(900.0, 1.5, 0.3)
        }
        33 | 34 => struck(one(String), 5.0, 0.08).filter(
            if program == 33 { 700.0 } else { 1200.0 },
            2.0,
            0.3,
        ),
        35 => held(one(Triangle), 0.01, 0.1)
            .sustain(6.0, 4.0)
            .vibrato(8, 5.0, 0.3),
        36 | 37 => struck(one(Pulse(25)), 3.0, 0.05).filter(700.0, 3.2, 0.15),
        38 => held(one(Saw), 0.002, 0.05)
            .filter(500.0, 3.0, 0.3)
            .sustain(6.0, 2.0),
        39 => held(one(Pulse(50)), 0.002, 0.05)
            .filter(900.0, 1.5, 0.4)
            .sustain(4.0, 2.0),
        // Solo strings
        40 | 41 | 110 => held(one(Saw), 0.06, 0.12)
            .filter(if program == 41 { 2600.0 } else { 3800.0 }, 0.0, 1.0)
            .vibrato(14, 5.6, 0.25),
        42 | 43 => held(one(Saw), 0.07, 0.15)
            .filter(if program == 42 { 1900.0 } else { 1200.0 }, 0.0, 1.0)
            .vibrato(10, 5.2, 0.3),
        44 => held(wide(Saw, 14), 0.05, 0.2)
            .filter(3000.0, 0.0, 1.0)
            .tremolo(5.0, 11.0),
        45 => struck(wide(String, 8), 1.2, 0.2).filter(1600.0, 1.4, 0.15),
        46 => struck(one(String), 5.0, 0.8).filter(1400.0, 1.6, 0.6),
        47 => struck(
            vec![
                layer(Sine),
                partial(7, 0, 8.0, 0.5),
                partial(12, 0, 12.0, 0.3),
            ],
            3.0,
            0.8,
        )
        .bend(60, 0.1),
        // Ensembles and voices
        48 | 49 => held(wide(Saw, 18), if program == 48 { 0.09 } else { 0.2 }, 0.35)
            .filter(2800.0, 0.0, 1.0)
            .vibrato(5, 5.0, 0.2),
        50 | 51 => held(wide(Saw, 26), if program == 50 { 0.06 } else { 0.18 }, 0.35)
            .filter(4200.0, 0.0, 1.0),
        52..=54 | 85 => {
            held(wide(Voice, 12), if program == 53 { 0.05 } else { 0.1 }, 0.3).vibrato(10, 5.0, 0.3)
        }
        55 => struck(
            with(
                wide(Saw, 20),
                Layer {
                    semitones: -12,
                    down_db: 3.0,
                    ..layer(Brass)
                },
            ),
            1.6,
            0.25,
        ),
        // Brass
        56 | 57 => held(one(Brass), 0.025, 0.08)
            .filter(if program == 56 { 3200.0 } else { 2000.0 }, 1.0, 0.25)
            .vibrato(8, 5.4, 0.4),
        58 => held(one(Brass), 0.04, 0.1).filter(900.0, 0.8, 0.3),
        59 => held(one(Pulse(12)), 0.02, 0.06).filter(3000.0, 0.0, 1.0),
        60 => held(one(Brass), 0.05, 0.15).filter(1100.0, 0.7, 0.4),
        61 => held(wide(Brass, 14), 0.03, 0.12).filter(3000.0, 1.0, 0.3),
        62 => held(wide(Saw, 18), 0.01, 0.12).filter(1800.0, 1.8, 0.5),
        63 => held(wide(Saw, 12), 0.03, 0.2).filter(1200.0, 1.5, 0.6),
        // Reeds
        64..=67 => held(one(Reed), 0.03, 0.08)
            .filter(
                [4200.0, 3400.0, 2600.0, 1900.0][usize::from(program - 64)],
                0.4,
                0.2,
            )
            .vibrato(12, 5.2, 0.3),
        68 | 69 | 111 => held(one(Pulse(20)), 0.03, 0.08)
            .filter(if program == 69 { 2400.0 } else { 3800.0 }, 0.0, 1.0)
            .vibrato(9, 5.4, 0.3),
        70 => held(one(Pulse(20)), 0.03, 0.08).filter(1300.0, 0.0, 1.0),
        71 => held(one(Reed), 0.03, 0.08).filter(2200.0, 0.0, 1.0),
        // Pipes
        72..=74 => {
            held(one(Flute), if program == 72 { 0.02 } else { 0.04 }, 0.08).vibrato(9, 5.2, 0.3)
        }
        75 | 76 => held(one(Flute), 0.03, 0.12)
            .bend(-40, 0.06)
            .tremolo(1.5, 5.0),
        77 => held(one(Flute), 0.05, 0.15)
            .bend(-80, 0.1)
            .vibrato(22, 4.8, 0.3),
        78 => held(one(Sine), 0.03, 0.08).vibrato(12, 5.5, 0.2),
        79 => held(one(Triangle), 0.03, 0.08).vibrato(7, 5.0, 0.3),
        // Leads: the plain waves chip music expects
        80 => held(one(Pulse(50)), 0.002, 0.05),
        81 => held(one(Saw), 0.002, 0.05),
        82 => held(one(Flute), 0.01, 0.08).vibrato(8, 5.5, 0.15),
        83 => held(one(Pulse(25)), 0.002, 0.06).bend(700, 0.03),
        84 => held(wide(Pulse(12), 12), 0.002, 0.06),
        86 => held(
            with(
                one(Saw),
                Layer {
                    semitones: 7,
                    down_db: 3.0,
                    ..layer(Saw)
                },
            ),
            0.002,
            0.06,
        ),
        87 => held(
            with(
                one(Pulse(50)),
                Layer {
                    semitones: -12,
                    ..layer(Saw)
                },
            ),
            0.002,
            0.06,
        )
        .filter(1500.0, 1.8, 0.4),
        // Pads
        88 => held(
            with(wide(Triangle, 12), partial(12, 5, 12.0, 1.0)),
            0.25,
            0.9,
        ),
        89 => held(wide(Saw, 12), 0.35, 0.9).filter(1100.0, 0.0, 1.0),
        90 => held(wide(Saw, 24), 0.04, 0.5).filter(2600.0, 1.2, 0.8),
        91 => held(wide(Voice, 16), 0.3, 0.9).vibrato(6, 4.5, 0.4),
        92 => held(wide(Flute, 8), 0.3, 1.0).vibrato(4, 4.0, 0.2),
        93 => held(wide(Pulse(12), 18), 0.25, 0.9).filter(3200.0, 0.0, 1.0),
        94 => held(wide(Pulse(50), 14), 0.4, 1.0).filter(1600.0, 0.0, 1.0),
        95 => held(wide(Saw, 16), 0.5, 1.0).filter(700.0, 2.0, 3.0),
        // Synth effects
        96 => struck(with(wide(Tine, 14), partial(19, 0, 9.0, 0.5)), 5.0, 1.0),
        97 => held(wide(Pulse(25), 20), 0.5, 1.2).filter(1200.0, 1.5, 2.0),
        98 | 112 => struck(
            bars(partial(19, 40, 5.0, 0.6), partial(31, 20, 9.0, 0.4)),
            4.0,
            1.0,
        ),
        99 => struck(with(wide(String, 14), partial(24, 0, 12.0, 0.8)), 7.0, 1.0),
        100 => struck(
            with(wide(Pulse(25), 14), partial(24, 0, 9.0, 0.6)),
            6.0,
            0.8,
        ),
        101 => held(wide(Voice, 30), 0.4, 1.2).vibrato(25, 3.5, 0.1),
        102 => struck(wide(Pulse(50), 16), 3.0, 1.0).filter(1800.0, 1.0, 0.5),
        103 => held(wide(Pulse(40), 22), 0.1, 0.8)
            .filter(1500.0, 2.0, 1.0)
            .vibrato(12, 4.0, 0.2),
        // Plucked and folk instruments
        104 | 106 | 107 => struck(one(Pulse(12)), if program == 106 { 2.0 } else { 5.0 }, 0.3)
            .filter(2600.0, 1.6, 0.6)
            .bend(35, 0.12),
        105 => struck(one(Pulse(12)), 1.6, 0.1).filter(2200.0, 2.0, 0.2),
        108 => struck(vec![layer(Sine), partial(29, 0, 14.0, 0.15)], 2.6, 0.4),
        109 => held(wide(Pulse(20), 8), 0.02, 0.05),
        // Pitched percussion
        113 => struck(vec![layer(Pulse(50)), partial(7, 40, 6.0, 0.8)], 1.2, 0.2)
            .filter(3500.0, 0.0, 1.0),
        114 => struck(
            vec![
                layer(Triangle),
                partial(12, 6, 4.0, 0.8),
                partial(24, 8, 10.0, 0.5),
            ],
            3.0,
            0.4,
        ),
        115 => struck(vec![layer(Sine), partial(16, 0, 7.0, 0.5)], 0.5, 0.1),
        116..=118 => struck(vec![layer(Sine), partial(7, 50, 9.0, 0.3)], 2.0, 0.4)
            .bend(if program == 118 { 1200 } else { 400 }, 0.15),
        // Sound effects
        119 => held(one(Noise), 1.2, 0.1).filter(9000.0, 0.0, 1.0),
        120 => struck(one(Noise), 1.0, 0.05).filter(6000.0, 0.0, 1.0),
        121 => held(one(Noise), 0.08, 0.15).filter(3500.0, 0.0, 1.0),
        122 => held(one(Noise), 0.8, 1.0)
            .filter(1800.0, 0.0, 1.0)
            .tremolo(6.0, 0.3),
        123 => struck(one(Sine), 1.5, 0.1).vibrato(300, 9.0, 0.001),
        124 => held(one(Triangle), 0.002, 0.05).tremolo(12.0, 20.0),
        125 => held(one(Noise), 0.05, 0.3)
            .filter(900.0, 0.0, 1.0)
            .tremolo(9.0, 11.0),
        126 => held(one(Noise), 0.3, 0.8).filter(5000.0, 0.0, 1.0),
        _ => struck(one(Noise), 2.5, 0.4).filter(2500.0, 2.0, 0.6),
    }
}

/// White noise from a 64-bit xorshift generator with a fixed start.
struct Noise(u64);

impl Noise {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 52) as f64 - 1.0
    }
}

/// A decaying sine whose frequency settles from `from` to `to` Hz.
#[derive(Clone, Copy)]
struct Ring {
    from: f64,
    to: f64,
    settle: f64,
    level: f64,
    decay: f64,
}

const fn ring(hz: f64, level: f64, decay: f64) -> Ring {
    sweep(hz, hz, 1.0, level, decay)
}

const fn sweep(from: f64, to: f64, settle: f64, level: f64, decay: f64) -> Ring {
    Ring {
        from,
        to,
        settle,
        level,
        decay,
    }
}

/// Decaying noise between two one-pole corner frequencies, repeated `bursts`
/// times 11 ms apart as in a hand clap.
#[derive(Clone, Copy)]
struct Hiss {
    above: f64,
    below: f64,
    level: f64,
    decay: f64,
    attack: f64,
    bursts: u8,
}

const fn hiss(above: f64, below: f64, level: f64, decay: f64) -> Hiss {
    Hiss {
        above,
        below,
        level,
        decay,
        attack: 0.0005,
        bursts: 1,
    }
}

/// Decays are time constants in seconds, so a hit lasts about seven of them.
fn hit(rings: &[Ring], noise: Option<Hiss>) -> Vec<f64> {
    let rate = f64::from(KIT_RATE);
    let falling = |seconds: f64| exp2(-std::f64::consts::LOG2_E / (seconds * rate));
    let longest = rings
        .iter()
        .map(|r| r.decay)
        .chain(noise.map(|n| n.decay + f64::from(n.bursts - 1) * 0.0015))
        .fold(0.0, f64::max);
    let length = (longest * 7.0 * rate) as usize;
    let mut out = vec![0.0; length];
    for r in rings {
        let (fall, settle) = (falling(r.decay), falling(r.settle));
        let (mut level, mut offset, mut phase) = (r.level, r.from - r.to, 0.0f64);
        for value in &mut out {
            *value += level * sin_cos(std::f64::consts::TAU * phase).0;
            phase = (phase + (r.to + offset) / rate).fract();
            level *= fall;
            offset *= settle;
        }
    }
    if let Some(n) = noise {
        let mut source = Noise(0x9E37_79B9_7F4A_7C15);
        let (fall, gap) = (falling(n.decay), (0.011 * rate) as usize);
        let smooth = |hz: f64| 1.0 - falling(1.0 / (std::f64::consts::TAU * hz));
        let (high, low) = (smooth(n.above), smooth(n.below));
        let (mut level, mut slow, mut slower, mut top) = (n.level, 0.0, 0.0, 0.0);
        for (i, value) in out.iter_mut().enumerate() {
            let burst = i / gap;
            if i % gap == 0 && burst < usize::from(n.bursts) {
                level = n.level;
            }
            let last = burst + 1 >= usize::from(n.bursts);
            // Two high-pass stages, then one low-pass.
            let x = source.next();
            slow += high * (x - slow);
            let first = x - slow;
            slower += high * (first - slower);
            top += low * (first - slower - top);
            let rise = (i as f64 / (n.attack * rate)).min(1.0);
            *value += level * rise * top;
            level *= if last { fall } else { falling(0.004) };
        }
    }
    let fade = (0.003 * rate) as usize;
    for (i, value) in out.iter_mut().rev().take(fade).enumerate() {
        *value *= i as f64 / fade as f64;
    }
    out
}

/// Inharmonic partials of a cymbal, scaled by `size`.
fn metal(size: f64, level: f64, decay: f64) -> Vec<Ring> {
    [2050.0, 3070.0, 3690.0, 4520.0, 5400.0, 6790.0]
        .map(|hz| ring(hz * size, level, decay))
        .to_vec()
}

/// A kit piece: its hit, peak level in decibels below full scale, percent
/// right of centre, and the group whose members cut each other off.
struct Piece(Vec<f64>, f64, i16, i16);

/// The General MIDI percussion key map, keys 35–81.
fn piece(key: u8) -> Piece {
    let drum = |hz: f64, decay: f64| {
        hit(
            &[
                sweep(hz * 1.7, hz, 0.03, 1.0, decay),
                ring(hz * 1.6, 0.25, decay * 0.4),
            ],
            Some(hiss(300.0, 4000.0, 0.5, 0.012)),
        )
    };
    let hand = |hz: f64, decay: f64| {
        hit(
            &[
                sweep(hz * 1.15, hz, 0.02, 1.0, decay),
                ring(hz * 2.3, 0.2, decay * 0.4),
            ],
            Some(hiss(800.0, 6000.0, 0.5, 0.006)),
        )
    };
    let shake = |attack: f64, decay: f64| {
        hit(
            &[],
            Some(Hiss {
                attack,
                ..hiss(5000.0, 12_000.0, 1.0, decay)
            }),
        )
    };
    match key {
        35 | 36 => {
            let hz = if key == 35 { 45.0 } else { 52.0 };
            Piece(
                hit(
                    &[sweep(hz * 5.0, hz, 0.022, 1.0, 0.11)],
                    Some(hiss(500.0, 5000.0, 0.7, 0.004)),
                ),
                -1.0,
                0,
                0,
            )
        }
        37 => Piece(
            hit(
                &[ring(1700.0, 0.7, 0.012), ring(480.0, 0.5, 0.015)],
                Some(hiss(1000.0, 8000.0, 0.8, 0.006)),
            ),
            -7.0,
            0,
            0,
        ),
        38 | 40 => {
            let hz = if key == 38 { 185.0 } else { 220.0 };
            Piece(
                hit(
                    &[
                        sweep(hz * 1.6, hz, 0.015, 0.8, 0.045),
                        ring(hz * 1.78, 0.35, 0.03),
                    ],
                    Some(hiss(1100.0, 9000.0, 1.6, 0.065)),
                ),
                -2.0,
                0,
                0,
            )
        }
        39 => Piece(
            hit(
                &[],
                Some(Hiss {
                    bursts: 4,
                    ..hiss(900.0, 5000.0, 1.0, 0.06)
                }),
            ),
            -4.0,
            0,
            0,
        ),
        41 => Piece(drum(75.0, 0.16), -3.0, -35, 0),
        43 => Piece(drum(92.0, 0.15), -3.0, -22, 0),
        45 => Piece(drum(112.0, 0.14), -3.0, -10, 0),
        47 => Piece(drum(136.0, 0.13), -3.0, 5, 0),
        48 => Piece(drum(164.0, 0.12), -3.0, 18, 0),
        50 => Piece(drum(200.0, 0.11), -3.0, 30, 0),
        42 | 44 => Piece(
            hit(
                &metal(1.5, 0.12, 0.018),
                Some(hiss(
                    6500.0,
                    15_000.0,
                    1.2,
                    if key == 42 { 0.02 } else { 0.03 },
                )),
            ),
            -9.0,
            20,
            1,
        ),
        46 => Piece(
            hit(
                &metal(1.5, 0.12, 0.11),
                Some(hiss(6500.0, 15_000.0, 1.2, 0.13)),
            ),
            -9.0,
            20,
            1,
        ),
        49 | 57 => {
            let size = if key == 49 { 1.0 } else { 0.86 };
            Piece(
                hit(
                    &metal(size, 0.16, 0.3),
                    Some(hiss(3500.0, 13_000.0, 1.2, 0.33)),
                ),
                -6.0,
                if key == 49 { -30 } else { 30 },
                0,
            )
        }
        51 | 59 => Piece(
            hit(
                &metal(if key == 51 { 1.1 } else { 1.0 }, 0.22, 0.28),
                Some(hiss(5500.0, 13_000.0, 0.45, 0.16)),
            ),
            -10.0,
            30,
            0,
        ),
        52 => Piece(
            hit(
                &metal(0.62, 0.3, 0.26),
                Some(hiss(2500.0, 10_000.0, 1.0, 0.28)),
            ),
            -7.0,
            -25,
            0,
        ),
        53 => Piece(
            hit(
                &[
                    ring(2640.0, 0.7, 0.2),
                    ring(4230.0, 0.5, 0.14),
                    ring(6300.0, 0.3, 0.08),
                ],
                None,
            ),
            -10.0,
            30,
            0,
        ),
        54 => Piece(
            hit(
                &metal(2.0, 0.2, 0.06),
                Some(hiss(6000.0, 14_000.0, 1.0, 0.05)),
            ),
            -9.0,
            10,
            0,
        ),
        55 => Piece(
            hit(
                &metal(1.25, 0.16, 0.13),
                Some(hiss(4500.0, 14_000.0, 1.2, 0.14)),
            ),
            -7.0,
            -15,
            0,
        ),
        56 => Piece(
            hit(
                &[
                    ring(562.0, 0.7, 0.07),
                    ring(845.0, 0.6, 0.07),
                    ring(1686.0, 0.25, 0.03),
                    ring(2535.0, 0.2, 0.03),
                ],
                None,
            ),
            -7.0,
            10,
            0,
        ),
        58 => Piece(
            hit(
                &metal(0.5, 0.35, 0.16),
                Some(hiss(2000.0, 6000.0, 0.7, 0.14)),
            ),
            -10.0,
            -20,
            0,
        ),
        60 => Piece(hand(420.0, 0.05), -5.0, -20, 0),
        61 => Piece(hand(300.0, 0.07), -5.0, -20, 0),
        62 => Piece(hand(370.0, 0.018), -5.0, 15, 0),
        63 => Piece(hand(340.0, 0.09), -5.0, 15, 0),
        64 => Piece(hand(215.0, 0.11), -4.0, 15, 0),
        65 => Piece(hand(520.0, 0.09), -5.0, 25, 0),
        66 => Piece(hand(350.0, 0.11), -5.0, 25, 0),
        67 | 68 => {
            let hz = if key == 67 { 1080.0 } else { 790.0 };
            Piece(
                hit(&[ring(hz, 0.8, 0.07), ring(hz * 2.72, 0.35, 0.03)], None),
                -8.0,
                -30,
                0,
            )
        }
        69 => Piece(shake(0.02, 0.03), -11.0, -30, 0),
        70 => Piece(shake(0.008, 0.015), -10.0, -30, 0),
        71 => Piece(
            hit(&[ring(2350.0, 0.8, 0.03), ring(2480.0, 0.5, 0.03)], None),
            -11.0,
            30,
            2,
        ),
        72 => Piece(
            hit(&[ring(2350.0, 0.8, 0.12), ring(2480.0, 0.5, 0.12)], None),
            -11.0,
            30,
            2,
        ),
        73 => Piece(shake(0.02, 0.02), -10.0, 25, 3),
        74 => Piece(shake(0.09, 0.05), -10.0, 25, 3),
        75 => Piece(hit(&[ring(2500.0, 1.0, 0.018)], None), -7.0, 10, 0),
        76 => Piece(
            hit(&[ring(980.0, 0.9, 0.022), ring(2450.0, 0.3, 0.01)], None),
            -6.0,
            20,
            0,
        ),
        77 => Piece(
            hit(&[ring(730.0, 0.9, 0.026), ring(1830.0, 0.3, 0.012)], None),
            -6.0,
            20,
            0,
        ),
        78 => Piece(
            hit(&[sweep(560.0, 690.0, 0.03, 1.0, 0.03)], None),
            -9.0,
            -20,
            4,
        ),
        79 => Piece(
            hit(&[sweep(690.0, 430.0, 0.08, 1.0, 0.09)], None),
            -9.0,
            -20,
            4,
        ),
        80 => Piece(
            hit(&[ring(5200.0, 0.8, 0.02), ring(8100.0, 0.4, 0.015)], None),
            -13.0,
            -30,
            5,
        ),
        _ => Piece(
            hit(&[ring(5200.0, 0.8, 0.3), ring(8100.0, 0.4, 0.2)], None),
            -13.0,
            -30,
            5,
        ),
    }
}

/// Builds the game instrument set. The output is the same on every call and
/// every platform.
pub(super) fn game_soundfont() -> Vec<u8> {
    let mut font = FontBuilder::default();
    let patches: Vec<Patch> = (0..128).map(patch).collect();
    let mut samples: Vec<(Tone, Vec<i16>)> = Vec::new();
    for layer in patches.iter().flat_map(|p| &p.layers) {
        if samples.iter().any(|(tone, _)| *tone == layer.tone) {
            continue;
        }
        if layer.tone == Tone::Noise {
            let mut noise = Noise(0x2545_F491_4F6C_DD1D);
            let points: Vec<i16> = (0..32_768)
                .map(|_| (noise.next() * PEAK).round() as i16)
                .collect();
            let id = font.sample("noise", &points, 8..points.len() - 8, KIT_RATE, 60);
            samples.push((layer.tone, vec![id]));
            continue;
        }
        let ids = ROOTS.map(|key| {
            let (points, rate) = layer.tone.points(key);
            let cycle = points.len() / 3;
            let name = format!("{} {key}", layer.tone.name());
            font.sample(&name, &points, cycle..2 * cycle, rate, key)
        });
        samples.push((layer.tone, ids.to_vec()));
    }
    for (program, patch) in patches.iter().enumerate() {
        let name = format!("program {program:03}");
        let instrument = font.instrument(&name, &patch.zones(&samples, TRIM_DB[program]));
        font.preset(&name, 0, program as u16, instrument);
    }

    let mut kit = Vec::new();
    for key in 35..=81u8 {
        let Piece(hit, level_db, pan, group) = piece(key);
        let peak = hit.iter().fold(0.0f64, |peak, v| peak.max(v.abs()));
        let points: Vec<i16> = hit
            .iter()
            .map(|v| (v / peak * PEAK).round() as i16)
            .collect();
        let sample = font.sample(
            &format!("kit {key}"),
            &points,
            0..points.len(),
            KIT_RATE,
            key,
        );
        let mut zone = vec![
            (KEY_RANGE, i16::from(key) | i16::from(key) << 8),
            (PAN, pan * 10),
            // A drum rings on after its key is released.
            (RELEASE, timecents(20.0).round() as i16),
            (ATTENUATION, (-level_db * 10.0) as i16),
            (SCALE_TUNING, 0),
        ];
        if group != 0 {
            zone.push((EXCLUSIVE_CLASS, group));
        }
        zone.push((SAMPLE_ID, sample));
        kit.push(zone);
    }
    let kit = font.instrument("percussion kit", &kit);
    font.preset("percussion kit", 128, 0, kit);
    font.finish("Tunemend game instruments")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::synth::SoundFont;

    #[test]
    fn every_program_covers_the_keyboard_and_the_kit_its_keys() {
        let bytes = game_soundfont();
        assert_eq!(bytes, game_soundfont());
        let font = SoundFont::parse(&bytes).unwrap();
        for program in 0..128 {
            let preset = font.preset_index(0, program).unwrap();
            for key in 0..128 {
                let regions = font.regions(preset, key, 100);
                // One region per layer: octave samples never overlap.
                let layers = patch(program as u8).layers.len();
                assert!(
                    (1..=layers).contains(&regions.len()),
                    "program {program} key {key}: {}",
                    regions.len()
                );
            }
        }
        let kit = font.preset_index(128, 0).unwrap();
        for key in 35..=81 {
            assert_eq!(font.regions(kit, key, 100).len(), 1, "kit key {key}");
        }
    }

    #[test]
    fn high_octaves_keep_only_harmonics_below_the_limit() {
        for tone in [Tone::Saw, Tone::Pulse(12), Tone::Brass] {
            for key in ROOTS {
                let (points, rate) = tone.points(key);
                let cycle = points.len() / 3;
                let hz = f64::from(rate) / cycle as f64;
                // Energy of the first harmonic that would pass the limit at
                // the top of the octave.
                let above = (TOP_HZ / (hz * exp2(0.5))) as usize + 1;
                if above >= cycle / 2 || above > 256 {
                    continue;
                }
                let (mut re, mut im) = (0.0, 0.0);
                for (i, &v) in points[..cycle].iter().enumerate() {
                    let phase = (i * above % cycle) as f64 / cycle as f64;
                    let (sin, cos) = sin_cos(std::f64::consts::TAU * phase);
                    re += f64::from(v) * cos;
                    im += f64::from(v) * sin;
                }
                let level = 2.0 * (re * re + im * im).sqrt() / cycle as f64;
                assert!(level < 4.0, "{} at {key}: {level}", tone.name());
            }
        }
    }
}
