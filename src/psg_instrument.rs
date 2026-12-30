//! NES and Game Boy sound channels as voice instruments. Each voice drives
//! one hardware channel of its own chip model through register writes, with
//! the frame-by-frame volume, duty and pitch changes a game's sound driver
//! makes 60 times a second.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::diagnostic::{DiagnosticCode as Code, Report};
use crate::gb_apu::{self, GbConfig};
use crate::mix::Tenths;
use crate::nes_apu::{self, NesConfig, NesRegion};
use crate::sound_chip::{ChipModel, ChipWrite, Target};
use crate::synth::math::{exp2, log2, sin_cos};
use crate::voice_instruments::ChannelControls;

/// Driver updates per second.
const FRAMES: u64 = 60;
/// Longest frame list an instrument may give.
const MAX_FRAMES: usize = 256;
/// Corner of the high-pass that stands for the console's output capacitor.
const HIGH_PASS_HZ: f64 = 20.0;

/// The hardware channel a voice plays. A channel plays one note at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PsgChannel {
    /// NES pulse, keys 33–119: volume, duty and pitch.
    NesPulse,
    /// NES triangle, keys 21–119: pitch only; volume switches it on or off.
    NesTriangle,
    /// NES noise: volume; the key chooses one of 16 periods.
    NesNoise,
    /// Game Boy pulse, keys 36–119: volume, duty and pitch.
    GbPulse,
    /// Game Boy wave, keys 24–107: a 32-sample waveform at four levels.
    GbWave,
    /// Game Boy noise: volume; the key chooses a period near the NES ones.
    GbNoise,
}

impl PsgChannel {
    /// Channels of this kind in one console.
    pub fn per_console(self) -> usize {
        match self {
            Self::NesPulse | Self::GbPulse => 2,
            _ => 1,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::NesPulse => "NES pulse channels",
            Self::NesTriangle => "NES triangle channel",
            Self::NesNoise => "NES noise channel",
            Self::GbPulse => "Game Boy pulse channels",
            Self::GbWave => "Game Boy wave channel",
            Self::GbNoise => "Game Boy noise channel",
        }
    }
}

/// Lists hold one value per frame (1/60 s) from the note start; the last
/// value holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PsgInstrument {
    pub channel: PsgChannel,
    /// Volumes 0–15, one per 1/60 s; the last holds until the note ends.
    /// Multiplied by velocity/127, so half the velocity is 6 dB quieter.
    /// Default a steady 15. A plucked sound: `[15, 13, 11, 10, 9, 8, 7, 6, 5]`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub volume: Vec<u8>,
    /// Volumes after the note ends, before silence. Default none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub release: Vec<u8>,
    /// Pulse duty 0–3 (12.5, 25, 50, 75%). Default a steady 2.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub duty: Vec<u8>,
    /// Semitones added to the key, one per frame, repeated in a cycle:
    /// `[0, 4, 7]` is a major chord on one channel.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub arpeggio: Vec<i8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vibrato: Option<PsgVibrato>,
    /// Game Boy wave only, and required there: 32 samples 0–15.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wave: Option<Vec<u8>>,
    /// Noise only: the short, metallic noise sequence.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub short_noise: bool,
    /// Noise only: General MIDI percussion keys play built-in noise drums
    /// (kick, snare, hats, toms, cymbals) that ring to their end.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub drums: bool,
    /// Whether the voice's CC7/CC11 and CC10 lanes shape the output. Default
    /// `level_and_pan`. Pitch bend always applies to pitched channels.
    #[serde(default = "level_and_pan")]
    pub channel_controls: ChannelControls,
}

fn level_and_pan() -> ChannelControls {
    ChannelControls::LevelAndPan
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PsgVibrato {
    /// Depth to each side, 1–200.
    pub cents: u16,
    /// 0.5–15.0.
    pub hz: Tenths,
    #[serde(default)]
    pub delay_ms: u32,
}

impl PsgInstrument {
    pub(crate) fn check(&self, report: &mut Report) {
        use PsgChannel::*;
        for (name, list, highest) in [
            ("volume", &self.volume, 15),
            ("release", &self.release, 15),
            ("duty", &self.duty, 3),
        ] {
            if list.len() > MAX_FRAMES || list.iter().any(|v| *v > highest) {
                report.push(
                    Code::ValueOutOfRange,
                    name,
                    format!("{name} is at most {MAX_FRAMES} values of 0..{highest}"),
                );
            }
        }
        if self.arpeggio.len() > MAX_FRAMES || self.arpeggio.iter().any(|v| v.abs() > 48) {
            report.push(
                Code::ValueOutOfRange,
                "arpeggio",
                format!("arpeggio is at most {MAX_FRAMES} values of -48..48"),
            );
        }
        if self.vibrato.is_some_and(|v| {
            !(1..=200).contains(&v.cents)
                || !(0.5..=15.0).contains(&v.hz.value())
                || v.delay_ms > 10_000
        }) {
            report.push(
                Code::ValueOutOfRange,
                "vibrato",
                "vibrato takes cents 1..200, hz 0.5..15.0 and delay_ms up to 10000",
            );
        }
        let wave_fits = match (&self.wave, self.channel) {
            (Some(wave), GbWave) => wave.len() == 32 && wave.iter().all(|v| *v <= 15),
            (None, GbWave) | (Some(_), _) => false,
            (None, _) => true,
        };
        if !wave_fits {
            report.push(
                Code::InvalidRange,
                "wave",
                "gb_wave needs a wave of 32 samples 0..15, and no other channel takes one",
            );
        }
        let noise = self.is_noise();
        if !matches!(self.channel, NesPulse | GbPulse) && !self.duty.is_empty() {
            report.push(
                Code::InvalidRange,
                "duty",
                "only pulse channels have a duty",
            );
        }
        if !noise && (self.short_noise || self.drums) {
            report.push(
                Code::InvalidRange,
                if self.drums { "drums" } else { "short_noise" },
                "short_noise and drums belong to noise channels",
            );
        }
        if noise && (!self.arpeggio.is_empty() || self.vibrato.is_some()) {
            report.push(
                Code::InvalidRange,
                "channel",
                "a noise channel has no pitch for arpeggio or vibrato",
            );
        }
    }

    pub(crate) fn is_noise(&self) -> bool {
        matches!(self.channel, PsgChannel::NesNoise | PsgChannel::GbNoise)
    }

    pub(crate) fn is_nes(&self) -> bool {
        matches!(self.model().0, ChipModel::Nes(_))
    }

    /// Cents between `key` and the nearest pitch the channel plays; `None`
    /// for noise and for keys outside the channel's range.
    pub(crate) fn pitch_error(&self, key: u8) -> Option<f64> {
        use PsgChannel::*;
        let clock = f64::from(self.model().1);
        let highest = match self.channel {
            NesNoise | GbNoise => return None,
            GbWave => 107,
            _ => 119,
        };
        let (period, fits) = period(self.channel, clock, key.into());
        if !fits || key > highest {
            return None;
        }
        let hz = match self.channel {
            NesPulse => clock / (16.0 * (f64::from(period) + 1.0)),
            NesTriangle => clock / (32.0 * (f64::from(period) + 1.0)),
            GbWave => clock / (64.0 * (2048.0 - f64::from(period))),
            _ => clock / (32.0 * (2048.0 - f64::from(period))),
        };
        Some(1200.0 * log2(hz / 440.0) - 100.0 * (f64::from(key) - 69.0))
    }

    pub(crate) fn model(&self) -> (ChipModel, u32) {
        use PsgChannel::*;
        match self.channel {
            NesPulse | NesTriangle | NesNoise => (
                ChipModel::Nes(NesConfig::new(NesRegion::Ntsc)),
                nes_apu::NTSC_CLOCK_HZ,
            ),
            GbPulse | GbWave | GbNoise => (ChipModel::Gb(GbConfig::dmg()), gb_apu::DMG_CLOCK_HZ),
        }
    }

    /// Linear gain from the model's PCM to the mixer, one per chip so its
    /// channels keep their balance: a full pulse is near ±0.22.
    fn gain(&self) -> f64 {
        match self.model().0 {
            ChipModel::Nes(_) => 3.0,
            _ => 0.9,
        }
    }

    /// Seconds the sound can last after a note ends.
    pub(crate) fn release_frames(&self) -> u64 {
        let drum = if self.drums { LONGEST_DRUM as u64 } else { 0 };
        drum.max(self.release.len() as u64)
    }
}

/// A note at native frames of the chip; `stop` is `u64::MAX` when held.
pub(crate) struct PsgNote {
    pub key: u8,
    pub velocity: u8,
    pub start: u64,
    pub stop: u64,
}

/// What a channel plays during one driver frame.
#[derive(Clone, Copy, PartialEq)]
struct Frame {
    volume: u8,
    duty: u8,
    period: u16,
}

/// NES noise periods in CPU cycles (NTSC), which also order the drums.
const NOISE_CYCLES: [f64; 16] = [
    4.0, 8.0, 16.0, 32.0, 64.0, 96.0, 128.0, 160.0, 202.0, 254.0, 380.0, 508.0, 762.0, 1016.0,
    2034.0, 4068.0,
];

/// Period indexes and volumes per frame of a noise drum.
fn drum(key: u8) -> (&'static [u8], &'static [u8]) {
    match key {
        35 | 36 => (&[12, 14, 15], &[15, 13, 10, 6, 3, 1]),
        38 | 40 => (&[5, 6, 7], &[15, 12, 10, 8, 6, 4, 3, 2, 1]),
        37 | 39 => (&[4, 5], &[13, 3, 12, 8, 5, 3, 1]),
        42 | 44 => (&[1], &[10, 5, 2]),
        46 => (&[1], &[10, 9, 8, 7, 6, 5, 4, 3, 3, 2, 2, 1, 1]),
        41 | 43 | 45 => (&[10, 11, 12, 13], &[14, 12, 10, 8, 6, 4, 2, 1]),
        47 | 48 | 50 => (&[8, 9, 10, 11], &[14, 12, 10, 8, 6, 4, 2, 1]),
        49 | 52 | 55 | 57 => (&[2, 3], &CRASH),
        51 | 53 | 59 => (&[0], &[9, 7, 6, 5, 4, 4, 3, 3, 2, 2, 1, 1]),
        _ => (&[3], &[10, 6, 3, 1]),
    }
}

const CRASH: [u8; 36] = [
    14, 13, 12, 11, 10, 10, 9, 9, 8, 8, 7, 7, 6, 6, 5, 5, 5, 4, 4, 4, 4, 3, 3, 3, 3, 3, 2, 2, 2, 2,
    2, 1, 1, 1, 1, 1,
];
const LONGEST_DRUM: usize = CRASH.len();

fn at(list: &[u8], frame: u64, default: u8) -> u8 {
    let last = list.last().copied().unwrap_or(default);
    list.get(frame as usize).copied().unwrap_or(last)
}

fn scaled(volume: u8, velocity: u8) -> u8 {
    let level = (u32::from(volume) * u32::from(velocity) * 2 + 127) / 254;
    (level as u8).max(u8::from(volume > 0))
}

/// The Game Boy noise register whose rate is nearest to a NES period's.
fn gb_noise(index: u16) -> u8 {
    let wanted = f64::from(nes_apu::NTSC_CLOCK_HZ) / NOISE_CYCLES[usize::from(index)];
    let distance = |register: u8| {
        let divisor = f64::from(register & 7).max(0.5);
        let rate = 262_144.0 / (divisor * exp2(f64::from(register >> 4)));
        log2(rate / wanted).abs()
    };
    (0..14u8)
        .flat_map(|shift| (0..8).map(move |divisor| shift << 4 | divisor))
        .min_by(|a, b| distance(*a).total_cmp(&distance(*b)))
        .expect("registers exist")
}

/// The period register of `channel` for a pitch in semitones, and whether the
/// channel can play it.
fn period(channel: PsgChannel, clock: f64, semitones: f64) -> (u16, bool) {
    use PsgChannel::*;
    let hz = 440.0 * exp2((semitones - 69.0) / 12.0);
    let (value, lowest) = match channel {
        NesPulse => (clock / (16.0 * hz) - 1.0, 8.0),
        NesTriangle => (clock / (32.0 * hz) - 1.0, 2.0),
        GbWave => (2048.0 - clock / (64.0 * hz), 0.0),
        _ => (2048.0 - clock / (32.0 * hz), 0.0),
    };
    let fits = (lowest..=2047.0).contains(&value.round());
    (value.round().clamp(lowest, 2047.0) as u16, fits)
}

/// The falling volume envelope a Game Boy noise trigger started.
#[derive(Clone, Copy)]
struct Envelope {
    /// Native frame of the trigger.
    since: u64,
    volume: u8,
    /// 64 Hz ticks per step down; 0 holds the volume.
    pace: u8,
}

struct Player<'a> {
    instrument: &'a PsgInstrument,
    clock: f64,
    /// Native frames per second.
    rate: f64,
    envelope: Option<Envelope>,
    /// Pitch bend in semitones from a native frame on.
    bends: &'a [(u64, f64)],
    writes: Vec<ChipWrite>,
    largest_error: f64,
}

impl Player<'_> {
    fn write(&mut self, tick: u64, register: u8, data: u8) {
        self.writes.push(ChipWrite {
            tick,
            target: Target::Register(register),
            data,
        });
    }

    /// The level the running noise envelope has reached.
    fn envelope_level(&self, now: u64) -> u8 {
        self.envelope.map_or(0, |e| {
            let ticks = (now - e.since) as f64 / self.rate * 64.0;
            match e.pace {
                0 => e.volume,
                pace => e.volume.saturating_sub((ticks / f64::from(pace)) as u8),
            }
        })
    }

    /// Game Boy noise. A trigger restarts the noise sequence, which then stays
    /// silent for 15 of its clocks, so a volume list is followed with the
    /// channel's own falling envelope and triggered again only where the
    /// envelope strays from it. `ahead` gives the volumes of coming frames.
    fn noise_step(
        &mut self,
        now: u64,
        per: u64,
        before: Option<Frame>,
        frame: Frame,
        ahead: impl Fn(u64) -> u8,
    ) {
        let tick = now * per;
        let register = gb_noise(frame.period) | u8::from(self.instrument.short_noise) << 3;
        if before.is_none_or(|b| b.period != frame.period) {
            self.write(tick, 0x12, register);
        }
        let (level, wanted) = (self.envelope_level(now), frame.volume);
        let divisor = f64::from(register & 7).max(0.5);
        let clock = 262_144.0 / (divisor * exp2(f64::from(register >> 4)));
        let settled = self
            .envelope
            .is_none_or(|e| (now - e.since) as f64 / self.rate * clock >= 40.0);
        let falls_fast = self.envelope.is_some_and(|e| e.pace == 1);
        let again = match before {
            None => true,
            Some(_) if wanted == 0 => level > 0,
            Some(b) if wanted > b.volume => wanted > level,
            Some(_) => {
                settled && (wanted >= level + 3 || level == 0 || level >= wanted + 3 && !falls_fast)
            }
        };
        if !again {
            return;
        }
        // Fit the fall to half the volume, or to where the list stops falling.
        let mut pace = 0;
        let (mut last, mut fall) = (wanted, None);
        for j in 1..=MAX_FRAMES as u64 {
            let next = ahead(j);
            if next > last {
                break;
            }
            if next < last {
                fall = Some((j, next));
            }
            last = next;
            if next <= wanted / 2 {
                break;
            }
        }
        if let Some((frames, to)) = fall {
            let ticks = frames as f64 / FRAMES as f64 * 64.0 / f64::from(wanted - to);
            // Slower than the envelope can fall: hold, and trigger again later.
            pace = if ticks > 10.0 {
                0
            } else {
                ticks.round().clamp(1.0, 7.0) as u8
            };
        }
        // Bit 3 keeps the converter on at volume 0.
        let register = if wanted == 0 {
            0x08
        } else {
            wanted << 4 | pace
        };
        self.write(tick, 0x11, register);
        self.write(tick, 0x13, 0x80);
        self.envelope = Some(Envelope {
            since: now,
            volume: wanted,
            pace,
        });
    }

    /// Frame `k` of a note, or `None` when it has fallen silent. `ended`
    /// counts the frames since its release.
    fn frame(&self, note: &PsgNote, k: u64, ended: Option<u64>, native: u64) -> Option<Frame> {
        let i = self.instrument;
        if i.drums {
            let (periods, volumes) = drum(note.key);
            return Some(Frame {
                volume: scaled(*volumes.get(k as usize)?, note.velocity),
                duty: 0,
                period: u16::from(at(periods, k, 0)),
            });
        }
        let volume = match ended {
            None => at(&i.volume, k, 15),
            Some(after) => *i.release.get(after as usize)?,
        };
        let period = if i.is_noise() {
            15 - u16::from(note.key.saturating_sub(36) / 4).min(15)
        } else {
            let mut semitones = f64::from(note.key);
            if !i.arpeggio.is_empty() {
                semitones += f64::from(i.arpeggio[(k % i.arpeggio.len() as u64) as usize]);
            }
            if let Some(v) = &i.vibrato {
                let seconds = k as f64 / FRAMES as f64 - f64::from(v.delay_ms) / 1000.0;
                if seconds > 0.0 {
                    let turn = std::f64::consts::TAU * v.hz.value() * seconds;
                    semitones += f64::from(v.cents) / 100.0 * sin_cos(turn).0;
                }
            }
            let bend = self.bends.partition_point(|(from, _)| *from <= native);
            semitones += bend.checked_sub(1).map_or(0.0, |b| self.bends[b].1);
            period(i.channel, self.clock, semitones).0
        };
        Some(Frame {
            volume: scaled(volume, note.velocity),
            duty: at(&i.duty, k, 2),
            period,
        })
    }

    /// Writes the registers that change between two frames; `before` is
    /// `None` at a note start, which writes all of them.
    fn step(&mut self, tick: u64, before: Option<Frame>, now: Frame) {
        use PsgChannel::*;
        let (low, high) = ((now.period & 0xff) as u8, (now.period >> 8) as u8);
        let changed = |part: fn(&Frame) -> u16| before.is_none_or(|b| part(&b) != part(&now));
        let volume = changed(|f| f.volume.into());
        let duty = changed(|f| f.duty.into());
        let (period, page) = (changed(|f| f.period), changed(|f| f.period >> 8));
        let short = u8::from(self.instrument.short_noise);
        match self.instrument.channel {
            NesPulse => {
                if volume || duty {
                    self.write(tick, 0x00, now.duty << 6 | 0x30 | now.volume);
                }
                if before.is_none() {
                    self.write(tick, 0x01, 0x08);
                }
                if period {
                    self.write(tick, 0x02, low);
                }
                // This write restarts the pulse, so only when it changes.
                if page {
                    self.write(tick, 0x03, 0x08 | high);
                }
            }
            NesTriangle => {
                let sounds = |f: &Frame| u16::from(f.volume > 0);
                let switched = changed(sounds);
                if switched {
                    self.write(tick, 0x08, if now.volume > 0 { 0xff } else { 0x80 });
                }
                if period {
                    self.write(tick, 0x0a, low);
                }
                if page || switched {
                    self.write(tick, 0x0b, 0x08 | high);
                }
            }
            NesNoise => {
                if volume {
                    self.write(tick, 0x0c, 0x30 | now.volume);
                }
                if period {
                    self.write(tick, 0x0e, short << 7 | low);
                }
                if before.is_none() {
                    self.write(tick, 0x0f, 0x08);
                }
            }
            GbPulse => {
                if duty {
                    self.write(tick, 0x06, now.duty << 6);
                }
                if period {
                    self.write(tick, 0x08, low);
                }
                // A new volume takes effect with a trigger. Bit 3 keeps the
                // converter on at volume 0.
                if volume {
                    self.write(tick, 0x07, now.volume << 4 | 0x08);
                }
                if volume || page {
                    self.write(tick, 0x09, u8::from(volume) << 7 | high);
                }
            }
            GbWave => {
                let level = |f: &Frame| match f.volume {
                    0 => 0,
                    1..=5 => 3,
                    6..=11 => 2,
                    _ => 1,
                };
                if before.is_none() {
                    self.write(tick, 0x0a, 0x80);
                    self.write(tick, 0x0b, 0x00);
                }
                if changed(level) {
                    self.write(tick, 0x0c, (level(&now) as u8) << 5);
                }
                if period {
                    self.write(tick, 0x0d, low);
                }
                if before.is_none() || page {
                    self.write(tick, 0x0e, u8::from(before.is_none()) << 7 | high);
                }
            }
            // Played by `noise_step`.
            GbNoise => {}
        }
    }
}

/// Plays `notes`, in time order and one at a time, for `length` native
/// frames. Returns each side at mixer scale without the chip's DC level.
pub(crate) fn render(
    instrument: &PsgInstrument,
    notes: &[PsgNote],
    bends: &[(u64, f64)],
    length: usize,
) -> Result<([Vec<f64>; 2], Value), String> {
    use PsgChannel::*;
    let (model, clock) = instrument.model();
    let per = u64::from(model.ticks_per_frame());
    let ticks_per_second = u64::from(clock / model.tick_divider());
    let mut player = Player {
        instrument,
        clock: clock.into(),
        rate: ticks_per_second as f64 / per as f64,
        envelope: None,
        bends,
        writes: Vec::new(),
        largest_error: 0.0,
    };
    let setup: &[(u8, u8)] = match model {
        ChipModel::Nes(_) => &nes_apu::NOTE_SETUP,
        _ => &gb_apu::NOTE_SETUP,
    };
    for &(register, data) in setup {
        player.write(0, register, data);
    }
    if let Some(wave) = &instrument.wave {
        for (i, pair) in wave.chunks(2).enumerate() {
            player.write(0, 0x20 + i as u8, pair[0] << 4 | pair[1]);
        }
    }
    let end = length as u64;
    for (i, note) in notes.iter().enumerate() {
        if !instrument.is_noise() {
            let Some(cents) = instrument.pitch_error(note.key) else {
                return Err(format!(
                    "key {} is outside the range of {:?}; transpose the part or use another channel",
                    note.key, instrument.channel
                ));
            };
            player.largest_error = player.largest_error.max(cents.abs());
        }
        let until = notes.get(i + 1).map_or(end, |next| next.start).min(end);
        let native = |frame: u64| frame * ticks_per_second / (FRAMES * per);
        let mut before: Option<Frame> = None;
        let mut sounding = false;
        // Two clocks: frames from the start, then frames from the release.
        let mut k = 0;
        let mut after = None;
        loop {
            let now = match after {
                None => note.start + native(k),
                Some(j) => note.stop + native(j),
            };
            if after.is_none() && !instrument.drums && now >= note.stop {
                after = Some(0);
                continue;
            }
            if now >= until {
                break;
            }
            let noise = instrument.channel == GbNoise;
            let mut playing = player.frame(note, k, after, now);
            if noise && playing.is_none() && instrument.drums {
                // A drum's envelope may still be falling after its list ends,
                // but a closed hat must stay shorter than an open one.
                playing = before
                    .filter(|_| {
                        let listed = drum(note.key).1.len() as u64;
                        player.envelope_level(now) > 0 && k < 2 * listed
                    })
                    .map(|last| Frame {
                        volume: player.envelope_level(now),
                        ..last
                    });
            }
            match playing {
                Some(frame) => {
                    if noise {
                        let coming: Vec<u8> = (1..=MAX_FRAMES as u64)
                            .map_while(|j| {
                                let next = after.map(|a| a + j);
                                player.frame(note, k + j, next, now).map(|f| f.volume)
                            })
                            .collect();
                        player.noise_step(now, per, before, frame, |j| {
                            coming.get(j as usize - 1).copied().unwrap_or(0)
                        });
                    } else if before != Some(frame) {
                        player.step(now * per, before, frame);
                    }
                    before = Some(frame);
                    sounding = true;
                }
                None => {
                    if noise {
                        if let Some(last) = before {
                            let silent = Frame { volume: 0, ..last };
                            player.noise_step(now, per, before, silent, |_| 0);
                        }
                    } else if let Some(last) = before.filter(|_| sounding) {
                        player.step(now * per, before, Frame { volume: 0, ..last });
                    }
                    break;
                }
            }
            k += 1;
            after = after.map(|j| j + 1);
        }
    }
    let writes = std::mem::take(&mut player.writes);
    let rendered = model.render(&writes, 0, end)?;
    let rate = f64::from(clock) / f64::from(model.frame_divider());
    let gain = instrument.gain();
    let mut sides = [0, 1].map(|side| {
        rendered
            .frames
            .iter()
            .map(|f| f64::from(f[side]) * gain)
            .collect::<Vec<f64>>()
    });
    for side in &mut sides {
        high_pass(side, rate);
    }
    let report = json!({
        "model": model.label(),
        "clock_hz": clock,
        "channel": instrument.channel,
        "driver_frames_per_second": FRAMES,
        "register_writes": writes.len(),
        "largest_pitch_error_cents": (player.largest_error * 100.0).round() / 100.0,
        "output": {"gain": gain, "high_pass_hz": HIGH_PASS_HZ,
            "note": "the chip's DC level is removed by a first-order high-pass and its output scaled by one gain per chip"},
        "scope": model.model_scope(),
    });
    Ok((sides, report))
}

/// First-order high-pass that starts at rest on the first sample's level.
fn high_pass(samples: &mut [f64], rate: f64) {
    let keep = exp2(-std::f64::consts::TAU * HIGH_PASS_HZ / rate * std::f64::consts::LOG2_E);
    let mut last = samples.first().copied().unwrap_or(0.0);
    let mut out = 0.0;
    for sample in samples {
        out = keep * (out + *sample - last);
        last = *sample;
        *sample = out;
    }
}
