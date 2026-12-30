//! Advice about a composition from its notes: holes, semitone clashes,
//! crowded low notes, silent or unset voices. Findings point out places worth
//! listening to; they are not errors, and a wanted effect can cause any.

use serde::Serialize;

use crate::composition::{Composition, ControlKind, Note, Timebase};
use crate::timeline::{Rational, seconds_at};

/// Findings of one kind listed with positions; `count` has the total.
pub const PLACES_LISTED: usize = 8;
/// Keys the percussion kit answers to.
const KIT_KEYS: std::ops::RangeInclusive<u8> = 35..=81;
/// Below this pitch (C3), close intervals sound muddy.
const LOW: u8 = 48;
/// A voice with at least this many equal velocities is reported.
const FLAT_NOTES: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Finding {
    pub kind: &'static str,
    pub message: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub voices: Vec<String>,
    /// Occurrences; `places` lists the first few.
    pub count: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub places: Vec<Place>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Place {
    pub start: u64,
    pub end: u64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    /// Bar and beat of `start`, filled in by the caller.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub position: String,
}

fn place(start: u64, end: u64, notes: &[&Note]) -> Place {
    Place {
        start,
        end,
        notes: notes.iter().map(|n| n.id.clone()).collect(),
        position: String::new(),
    }
}

/// Findings of `composition`; muted voices are left out.
pub fn review(timebase: Timebase, composition: &Composition) -> Vec<Finding> {
    let mut findings = Vec::new();
    let heard = |voice: &str| composition.mix.audible(voice);
    let percussion = |voice: &str| {
        composition
            .voices
            .iter()
            .any(|v| v.id == voice && v.percussion)
    };
    let mut notes: Vec<&Note> = composition
        .notes
        .iter()
        .filter(|n| heard(&n.voice))
        .collect();
    notes.sort_by_key(|n| (n.start, n.pitch));

    holes(timebase, composition, &notes, &mut findings);
    if let Timebase::Music { ppq } = timebase {
        let melodic: Vec<&Note> = notes
            .iter()
            .copied()
            .filter(|n| !percussion(&n.voice) && !plays_noise(composition, &n.voice))
            .collect();
        overlaps(u64::from(ppq) * 3 / 8, &melodic, &mut findings);
    }
    voices(composition, &notes, &percussion, &mut findings);
    console_channels(composition, &notes, &mut findings);
    console_tuning(composition, &notes, &mut findings);
    console_mix(composition, &notes, &mut findings);
    findings
}

fn psg<'a>(
    composition: &'a Composition,
    voice: &str,
) -> Option<&'a crate::psg_instrument::PsgInstrument> {
    use crate::voice_instruments::VoiceInstrument;
    composition
        .mix
        .instruments
        .iter()
        .find_map(|a| match &a.instrument {
            VoiceInstrument::Psg(psg) if a.voice == voice => Some(psg),
            _ => None,
        })
}

/// Keys of a noise channel choose a drum or a colour, not a pitch.
fn plays_noise(composition: &Composition, voice: &str) -> bool {
    psg(composition, voice).is_some_and(|psg| psg.is_noise())
}

/// High notes a channel can only play far from their pitch.
fn console_tuning(composition: &Composition, notes: &[&Note], findings: &mut Vec<Finding>) {
    /// Clearly out of tune against other parts.
    const CENTS: f64 = 30.0;
    let off: Vec<&&Note> = notes
        .iter()
        .filter(|n| {
            psg(composition, &n.voice)
                .and_then(|psg| psg.pitch_error(n.pitch))
                .is_some_and(|cents| cents.abs() > CENTS)
        })
        .collect();
    let mut voices: Vec<String> = off.iter().map(|n| n.voice.clone()).collect();
    voices.sort();
    voices.dedup();
    push(
        findings,
        "console_tuning",
        "the channel's coarse high periods play these notes more than 30 cents off; move them down an octave or use another channel",
        voices,
        off.iter()
            .map(|n| place(n.start, n.end().unwrap_or(n.start), &[n]))
            .collect(),
    );
}

/// Notes of NES or Game Boy instruments beyond the channels one console has.
fn console_channels(composition: &Composition, notes: &[&Note], findings: &mut Vec<Finding>) {
    use crate::psg_instrument::PsgChannel;
    use crate::voice_instruments::VoiceInstrument;
    let mut by_channel: Vec<(PsgChannel, Vec<&str>)> = Vec::new();
    for assignment in &composition.mix.instruments {
        if let VoiceInstrument::Psg(psg) = &assignment.instrument
            && notes.iter().any(|n| n.voice == assignment.voice)
        {
            match by_channel.iter_mut().find(|(c, _)| *c == psg.channel) {
                Some((_, voices)) => voices.push(&assignment.voice),
                None => by_channel.push((psg.channel, vec![&assignment.voice])),
            }
        }
    }
    for (channel, voices) in by_channel {
        let available = channel.per_console();
        let mut sounding: Vec<&Note> = Vec::new();
        let mut places = Vec::new();
        let (mut chords, mut chord_voices) = (Vec::new(), Vec::new());
        let mut count = 0;
        for note in notes.iter().filter(|n| voices.contains(&n.voice.as_str())) {
            sounding.retain(|n| n.end().is_none_or(|end| end > note.start));
            if let Some(held) = sounding.iter().find(|n| n.voice == note.voice) {
                chords.push(place(
                    note.start,
                    held.end().unwrap_or(note.start),
                    &[held, note],
                ));
                if !chord_voices.contains(&note.voice) {
                    chord_voices.push(note.voice.clone());
                }
            }
            sounding.push(note);
            if sounding.len() > available {
                count += 1;
                if places.len() < PLACES_LISTED {
                    let end = sounding.iter().filter_map(|n| n.end()).min();
                    places.push(place(note.start, end.unwrap_or(note.start), &sounding));
                }
            }
        }
        push(
            findings,
            "channel_overlap",
            "a channel plays one note at a time, so a voice that overlaps itself refuses to render: end its notes sooner, split them over voices or use an arpeggio",
            chord_voices,
            chords,
        );
        if count > 0 {
            findings.push(Finding {
                kind: "console_channels",
                message: format!(
                    "more notes sound at once than the {available} {} one console has; Tunemend renders one note of each voice, a console cannot play them all",
                    channel.label(),
                ),
                voices: voices.iter().map(|v| (*v).to_owned()).collect(),
                count,
                places,
            });
        }
    }
}

/// NES and Game Boy voices whose mix uses what no console has: effects, or
/// places between left, centre and right.
fn console_mix(composition: &Composition, notes: &[&Note], findings: &mut Vec<Finding>) {
    use crate::composition::ControlKind;
    use crate::mix::MixParameter;
    use crate::mix::MixTarget;
    use crate::voice_instruments::{ChannelControls, VoiceInstrument};
    let mix = &composition.mix;
    let processed = |target: &MixTarget| mix.effects.iter().any(|chain| chain.target == *target);
    let beyond = |voice: &str| {
        let Some(psg) = psg(composition, voice) else {
            return false;
        };
        // A Game Boy channel plays left, right or both; an NES has one side.
        let sides = |pan: f64| pan == 0.0 || !psg.is_nes() && pan.abs() == 100.0;
        let placed = |target: &MixTarget, pan: f64| {
            !sides(pan)
                || mix.automation.iter().any(|lane| {
                    lane.target == *target
                        && lane.parameter == MixParameter::Pan
                        && lane.points.iter().any(|p| !sides(p.value.value()))
                })
        };
        let own = MixTarget::Voice { id: voice.into() };
        let strip = mix.voices.iter().find(|strip| strip.voice == voice);
        let sends = mix.sends.iter().any(|send| send.voice == voice);
        let bus = strip
            .and_then(|strip| {
                mix.buses
                    .iter()
                    .find(|bus| strip.output.as_ref() == Some(&bus.id))
            })
            .is_some_and(|bus| {
                let target = MixTarget::Bus { id: bus.id.clone() };
                processed(&target) || placed(&target, bus.pan.value())
            });
        let lanes = psg.channel_controls == ChannelControls::LevelAndPan
            && composition.control_lanes.iter().any(|lane| {
                lane.voice == voice
                    && lane.kind == ControlKind::Pan
                    && lane
                        .points
                        .iter()
                        .any(|p| !(p.value == 64 || !psg.is_nes() && matches!(p.value, 0 | 127)))
            });
        processed(&own)
            || sends
            || bus
            || lanes
            || placed(&own, strip.map_or(0.0, |strip| strip.pan.value()))
    };
    let voices: Vec<String> = mix
        .instruments
        .iter()
        .filter(|a| matches!(a.instrument, VoiceInstrument::Psg(_)))
        .map(|a| a.voice.clone())
        .filter(|v| notes.iter().any(|n| n.voice == *v) && beyond(v))
        .collect();
    if !voices.is_empty() {
        findings.push(Finding {
            kind: "console_mix",
            message: "these NES or Game Boy voices use effects, sends or panning, which a console does not have: a Game Boy channel plays left, right or both, an NES is mono; keep them only if a console-like sound is enough".into(),
            count: voices.len(),
            voices,
            places: vec![],
        });
    }
}

/// Stretches where nothing starts or sounds for a bar and at least a second.
fn holes(
    timebase: Timebase,
    composition: &Composition,
    notes: &[&Note],
    findings: &mut Vec<Finding>,
) {
    let end = composition.playback.end;
    let clips = composition
        .mix
        .clips
        .iter()
        .filter(|c| composition.mix.audible(&c.voice))
        .map(|c| (c.start, c.end().unwrap_or(end)));
    let mut spans: Vec<(u64, u64)> = notes
        .iter()
        .map(|n| (n.start, n.end().unwrap_or(end)))
        .chain(clips)
        .chain([(end, end)])
        .collect();
    spans.sort_unstable();
    let bar = |at: u64| match timebase {
        Timebase::Music { ppq } => {
            let (numerator, denominator) = composition
                .time_signatures
                .iter()
                .take_while(|s| s.tick <= at)
                .last()
                .map_or((4, 4), |s| (s.numerator, s.denominator));
            u64::from(ppq) * 4 * u64::from(numerator) / u64::from(denominator).max(1)
        }
        Timebase::Effect => 0,
    };
    let seconds = |at: u64| seconds_at(timebase, composition, Rational::from_integer(at.into()));
    let mut places = Vec::new();
    let mut sounded = 0;
    for (start, stop) in spans {
        let start = start.min(end);
        if start > sounded
            && start - sounded >= bar(sounded)
            && seconds(start) - seconds(sounded) >= Rational::from_integer(1)
        {
            places.push(place(sounded, start, &[]));
        }
        sounded = sounded.max(stop);
    }
    push(
        findings,
        "nothing_sounds",
        "no voice has a note here for a bar or more; if it is not a planned rest, a part is missing",
        vec![],
        places,
    );
}

/// Pairs of notes that sound together for at least `least` ticks and lie a
/// semitone or minor ninth apart, or close together in the bass.
fn overlaps(least: u64, notes: &[&Note], findings: &mut Vec<Finding>) {
    let (mut clashes, mut low) = (Vec::new(), Vec::new());
    let (mut clash_voices, mut low_voices) = (Vec::new(), Vec::new());
    let mut sounding: Vec<&Note> = Vec::new();
    for &note in notes {
        let ends = |n: &Note| n.end().unwrap_or(u64::MAX);
        sounding.retain(|other| ends(other) > note.start);
        for other in &sounding {
            let end = ends(other).min(ends(note));
            if end - note.start < least {
                continue;
            }
            let interval = note.pitch.abs_diff(other.pitch);
            let (places, voices) = if matches!(interval, 1 | 13) {
                (&mut clashes, &mut clash_voices)
            } else if (2..=4).contains(&interval) && note.pitch.max(other.pitch) < LOW {
                (&mut low, &mut low_voices)
            } else {
                continue;
            };
            places.push(place(note.start, end, &[other, note]));
            voices.extend([other.voice.clone(), note.voice.clone()]);
        }
        sounding.push(note);
    }
    for voices in [&mut clash_voices, &mut low_voices] {
        voices.sort_unstable();
        voices.dedup();
    }
    push(
        findings,
        "semitone_clash",
        "two notes a semitone or minor ninth apart sound together for most of an eighth note or longer; check that the harmony means it",
        clash_voices,
        clashes,
    );
    push(
        findings,
        "crowded_bass",
        "two notes below C3 sound within a major third of each other, which is muddy on most speakers",
        low_voices,
        low,
    );
}

fn voices(
    composition: &Composition,
    notes: &[&Note],
    percussion: &dyn Fn(&str) -> bool,
    findings: &mut Vec<Finding>,
) {
    let (mut empty, mut unset, mut flat) = (Vec::new(), Vec::new(), Vec::new());
    let (mut off_kit, mut off_kit_voices) = (Vec::new(), Vec::new());
    for voice in &composition.voices {
        let id = &voice.id;
        let own: Vec<&&Note> = notes.iter().filter(|n| &n.voice == id).collect();
        let has_clip = composition.mix.clips.iter().any(|c| &c.voice == id);
        if own.is_empty() {
            if !has_clip && composition.mix.audible(id) {
                empty.push(id.clone());
            }
            continue;
        }
        let instrument = composition.mix.instruments.iter().any(|i| &i.voice == id);
        if percussion(id) && !instrument {
            let outside: Vec<&&Note> = own
                .iter()
                .copied()
                .filter(|n| !KIT_KEYS.contains(&n.pitch))
                .collect();
            if !outside.is_empty() {
                off_kit_voices.push(id.clone());
                off_kit.extend(
                    outside
                        .iter()
                        .map(|n| place(n.start, n.end().unwrap_or(n.start), &[n])),
                );
            }
        } else if !instrument {
            let program = composition
                .control_lanes
                .iter()
                .any(|l| &l.voice == id && l.kind == ControlKind::Program && !l.points.is_empty());
            if !program {
                unset.push(id.clone());
            }
        }
        if own.len() >= FLAT_NOTES && own.iter().all(|n| n.velocity == own[0].velocity) {
            flat.push(id.clone());
        }
    }
    push(
        findings,
        "outside_percussion_kit",
        "percussion keys outside 35–81 make no sound",
        off_kit_voices,
        off_kit,
    );
    for (kind, message, voices) in [
        ("empty_voice", "these voices have no notes or clips", empty),
        (
            "no_program",
            "no program lane or chip instrument chooses a sound, so these voices play program 0 (piano)",
            unset,
        ),
        (
            "flat_velocity",
            "every note has the same velocity; accents or phrasing may help unless the part is meant to be mechanical",
            flat,
        ),
    ] {
        if !voices.is_empty() {
            findings.push(Finding {
                kind,
                message: message.into(),
                count: voices.len(),
                voices,
                places: vec![],
            });
        }
    }
}

fn push(
    findings: &mut Vec<Finding>,
    kind: &'static str,
    message: &str,
    voices: Vec<String>,
    mut places: Vec<Place>,
) {
    if places.is_empty() {
        return;
    }
    let count = places.len();
    places.sort_by_key(|p| p.start);
    places.truncate(PLACES_LISTED);
    findings.push(Finding {
        kind,
        message: message.into(),
        voices,
        count,
        places,
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn findings(voices: Value, notes: &[(&str, u64, u64, u8, u8)], end: u64) -> Vec<Finding> {
        let notes: Vec<Value> = notes
            .iter()
            .enumerate()
            .map(|(i, (voice, start, duration, pitch, velocity))| {
                json!({"id": format!("n{i}"), "voice": voice, "start": start,
                    "duration": duration, "pitch": pitch, "velocity": velocity})
            })
            .collect();
        let composition = serde_json::from_value(json!({
            "tempo_map": [{"tick": 0, "microseconds_per_quarter": 500_000}],
            "voices": voices, "notes": notes,
            "control_lanes": [{"voice": "a", "kind": "program", "points": [{"at": 0, "value": 80}]}],
            "playback": {"end": end}}))
        .unwrap();
        review(Timebase::Music { ppq: 480 }, &composition)
    }

    fn kinds(findings: &[Finding]) -> Vec<&str> {
        findings.iter().map(|f| f.kind).collect()
    }

    #[test]
    fn a_bar_of_rest_is_a_hole_and_a_beat_is_not() {
        let voices = json!([{"id": "a"}]);
        let found = findings(
            voices.clone(),
            &[("a", 0, 480, 60, 90), ("a", 960, 960, 62, 91)],
            1920,
        );
        assert_eq!(kinds(&found), Vec::<&str>::new());
        let found = findings(
            voices,
            &[("a", 0, 480, 60, 90), ("a", 5760, 480, 62, 91)],
            9600,
        );
        assert_eq!(kinds(&found), ["nothing_sounds"]);
        let spans: Vec<_> = found[0].places.iter().map(|p| (p.start, p.end)).collect();
        assert_eq!(spans, [(480, 5760), (6240, 9600)]);
    }

    #[test]
    fn clashes_need_time_together_and_melodic_voices() {
        let voices = json!([{"id": "a"}, {"id": "drums", "percussion": true}]);
        // A held C against B a semitone below, then one passing tone, then a
        // drum key next to it.
        let found = findings(
            voices.clone(),
            &[
                ("a", 0, 1920, 60, 90),
                ("a", 480, 480, 59, 91),
                ("a", 1200, 60, 61, 92),
                ("drums", 960, 480, 61, 93),
            ],
            1920,
        );
        assert_eq!(kinds(&found), ["semitone_clash"]);
        assert_eq!(found[0].count, 1);
        assert_eq!(found[0].places[0].notes, ["n0", "n1"]);
        // Detached eighth notes a semitone apart are heard as a clash too.
        let eighths = [("a", 0, 220, 60, 90), ("a", 0, 220, 61, 91)];
        let found_short = findings(voices.clone(), &eighths, 1920);
        assert!(kinds(&found_short).contains(&"semitone_clash"));
        let found = findings(
            voices,
            &[
                ("a", 0, 1920, 36, 90),
                ("a", 0, 1920, 40, 91),
                ("drums", 0, 60, 20, 92),
            ],
            1920,
        );
        assert_eq!(kinds(&found), ["crowded_bass", "outside_percussion_kit"]);
    }

    #[test]
    fn voices_without_notes_sound_or_accents_are_named() {
        let notes: Vec<_> = (0..16).map(|i| ("b", i * 120, 120, 60, 90)).collect();
        let found = findings(json!([{"id": "a"}, {"id": "b"}]), &notes, 1920);
        assert_eq!(
            kinds(&found),
            ["empty_voice", "no_program", "flat_velocity"]
        );
        assert_eq!(found[1].voices, ["b"]);
    }
}
