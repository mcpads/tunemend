//! Damaged input never panics a parser: every public parser that takes file
//! bytes reads truncated and byte-mutated copies of small original files. The
//! mutations come from a fixed seed, so a failure repeats.
use serde_json::json;
use std::panic::{AssertUnwindSafe, catch_unwind};
use tunemend::sample_codec::{self, LoopPolicy, PsxOptions, SampleRequest, WavOptions};
use tunemend::{
    adx, fm, instrument_source, instruments, md_dac, midi, nds_adpcm, nds_sound, psx_adpcm,
    psx_seq, sample_wav, spu_voice, vab, vgm, vgm_transform, vgm_usage, wav,
};

/// Mutated copies per file, besides the truncations.
const MUTATIONS: usize = 400;
/// Fewer where each copy is also converted, which costs milliseconds.
const CONVERTED: usize = 60;
const TRUNCATIONS: usize = 150;

/// A xorshift generator; its seed is the test's only source of variation.
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// One to four damaged places: a random byte, a flipped bit, or a 16- or
/// 32-bit field set to an extreme value.
fn mutate(original: &[u8], random: &mut Random) -> Vec<u8> {
    let mut bytes = original.to_vec();
    for _ in 0..=random.below(4) {
        // Half of the damage lands in the header.
        let reach = if random.below(2) == 0 {
            bytes.len().min(0x80)
        } else {
            bytes.len()
        };
        let at = random.below(reach);
        match random.below(4) {
            0 => bytes[at] = random.next() as u8,
            1 => bytes[at] ^= 1 << random.below(8),
            kind => {
                let width = if kind == 2 { 2 } else { 4 };
                let value = [0, 1, 0x7f, 0x80, 0xff][random.below(5)];
                for b in bytes[at..].iter_mut().take(width) {
                    *b = value;
                }
            }
        }
    }
    bytes
}

fn damage(name: &str, original: &[u8], read: &dyn Fn(&[u8])) {
    damage_times(name, original, MUTATIONS, read);
}

fn damage_times(name: &str, original: &[u8], mutations: usize, read: &dyn Fn(&[u8])) {
    let mut random = Random(0x2545_F491_4F6C_DD1D);
    let check = |case: &str, bytes: &[u8]| {
        assert!(
            catch_unwind(AssertUnwindSafe(|| read(bytes))).is_ok(),
            "{name} panicked on {case}"
        );
    };
    check("the original", original);
    let step = original.len().div_ceil(TRUNCATIONS);
    for length in (0..original.len()).step_by(step) {
        check(&format!("the first {length} bytes"), &original[..length]);
    }
    for i in 0..mutations {
        check(&format!("mutation {i}"), &mutate(original, &mut random));
    }
}

fn u16s(values: &[u16]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn u32s(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn put32(bytes: &mut [u8], at: usize, value: usize) {
    bytes[at..at + 4].copy_from_slice(&(value as u32).to_le_bytes());
}

fn wave(frames: usize) -> Vec<i16> {
    (0..frames)
        .map(|i| ((i as f64 / 5.0).sin() * 9000.0) as i16)
        .collect()
}

// VGM

/// Every modelled chip declared, with writes, a DMC block, a DAC stream, a
/// loop and a GD3 tag.
fn vgm_file() -> Vec<u8> {
    let mut b = vec![0u8; 0x100];
    b[..4].copy_from_slice(b"Vgm ");
    put32(&mut b, 0x08, 0x171);
    put32(&mut b, 0x34, 0x100 - 0x34);
    b[0x28] = 9;
    b[0x2a] = 16;
    for (at, clock) in [
        (0x0c, 3_579_545),
        (0x2c, 7_670_454),
        (0x74, 1_789_773),
        (0x80, 4_194_304),
        (0x84, 1_789_773),
        (0xa4, 3_579_545),
        (0xc0, 3_072_000),
    ] {
        put32(&mut b, at, clock);
    }
    b.extend([0x67, 0x66, 0xc2]);
    b.extend(u32s(&[10]));
    b.extend([0x00, 0xc0, 1, 2, 3, 4, 5, 6, 7, 8]);
    b.extend([0x67, 0x66, 0x00]);
    b.extend(u32s(&[4]));
    b.extend([10, 20, 30, 40]);
    let loop_start = b.len() - 0x1c;
    put32(&mut b, 0x1c, loop_start);
    put32(&mut b, 0x20, 735 + 10);
    b.extend([0x50, 0x8e, 0x50, 0x0f, 0x50, 0x90, 0x50, 0xe4]);
    b.extend([0xa0, 0x07, 0x3e, 0xa0, 0x00, 0x80, 0xa0, 0x08, 0x0f]);
    b.extend([0xb3, 0x16, 0x80, 0xb3, 0x15, 0xff, 0xb3, 0x04, 0x86]);
    b.extend([0xb4, 0x15, 0x1f, 0xb4, 0x11, 0x40, 0xb4, 0x02, 0xfd]);
    b.extend([0xb9, 0x00, 0x00, 0xb9, 0x04, 0x9f]);
    b.extend([0xbc, 0x10, 0x01, 0xc6, 0x00, 0x10, 0x55]);
    b.extend([0x52, 0x28, 0xf0, 0x90, 0, 2, 0, 0x2a, 0x91, 0, 0, 1, 0]);
    b.extend([0x62, 0x61, 10, 0, 0x66]);
    put32(&mut b, 0x18, 735 + 10);
    let gd3 = b.len();
    put32(&mut b, 0x14, gd3 - 0x14);
    b.extend(b"Gd3 ");
    b.extend(u32s(&[0x100, 28]));
    b.extend(
        "Song\0\0\0\0\0\0\0\0\0\0"
            .encode_utf16()
            .flat_map(u16::to_le_bytes),
    );
    let length = b.len() - 4;
    put32(&mut b, 4, length);
    b
}

fn read_vgm(bytes: &[u8]) {
    let Ok(file) = vgm::Vgm::parse(bytes) else {
        return;
    };
    file.summary();
    file.header_rows();
    file.layout();
    file.kinds();
    file.gd3_json();
    let _ = file.psg_config();
    let _ = file.ay_config();
    file.gb_config();
    file.nes_config();
    file.pce_config();
    file.ws_config();
    for i in 0..file.commands.len().min(64) {
        file.command_json(i, None);
        file.data_block(i);
    }
    vgm_usage::usage(&file);
}

fn transform_vgm(bytes: &[u8]) {
    let Ok(file) = vgm::Vgm::parse(bytes) else {
        return;
    };
    for family in ["sn76489", "ay8910", "gb_dmg", "nes_apu"] {
        let changes = serde_json::from_value(
            json!({"family": family, "transpose_semitones": 3, "mute_channels": [0]}),
        )
        .unwrap();
        let _ = vgm_transform::transform(&file, vgm_transform::Request::Copy(&changes));
    }
    let map = serde_json::from_value(json!({"variant": "ay8910", "clock_hz": 1_789_773})).unwrap();
    let _ = vgm_transform::transform(&file, vgm_transform::Request::Map(&map));
}

#[test]
fn damaged_vgm_files_never_panic() {
    let file = vgm_file();
    assert!(vgm::Vgm::parse(&file).is_ok());
    damage("vgm", &file, &read_vgm);
    damage("vgm transformation", &file, &transform_vgm);
}

// PlayStation

fn psx_stream() -> Vec<u8> {
    let mut b = Vec::new();
    for (header, flags) in [(0x08, 0), (0x18, 4), (0x29, 0), (0x07, 3)] {
        b.extend([header, flags]);
        b.extend((0..14).map(|i| i * 17));
    }
    b
}

fn vab_file() -> Vec<u8> {
    let mut region = vec![0u8; 16];
    region.extend(psx_stream());
    let table = 0x820 + 0x200;
    let mut b = vec![0u8; table + 0x200];
    b[..4].copy_from_slice(b"pBAV");
    b[4] = 7;
    b[0x12] = 1;
    b[0x14] = 1;
    b[0x16] = 1;
    b[0x18] = 127;
    b[0x19] = 64;
    b[0x20] = 1;
    b[0x21] = 127;
    b[0x24] = 64;
    let tone = 0x820;
    b[tone + 2..tone + 8].copy_from_slice(&[127, 64, 60, 0, 0, 127]);
    b[tone + 0x10..tone + 0x14].copy_from_slice(&[0xff, 0x80, 0xc0, 0x5f]);
    b[tone + 0x16] = 1;
    b[table + 2] = (region.len() / 8) as u8;
    b.extend(region);
    let length = b.len();
    put32(&mut b, 0x0c, length);
    b
}

fn read_vab(bytes: &[u8]) {
    let _ = vab::header_length(bytes);
    let _ = vab::header_facts(bytes);
    vab::discovery_hint(bytes);
    let split = bytes.len().min(0x820 + 0x400);
    let _ = vab::Vab::parse(bytes[..split].to_vec(), bytes[split..].to_vec());
    let Ok(bank) = vab::Vab::parse_combined(bytes) else {
        return;
    };
    bank.summary();
    for program in 0..vab::PROGRAMS {
        bank.program(program);
    }
    for block in 0..bank.tone_programs.len() {
        bank.tone_block(block);
    }
    for vag in 0..=bank.vag_count.min(8) {
        let _ = bank.sample(vag);
        if let Ok(region) = bank.region_bytes(vag) {
            let _ = vab::read_region(
                region,
                &vab::RegionReading {
                    vag,
                    loop_offset: Some(16),
                    reserved_shift_as_9: true,
                },
            );
        }
    }
}

fn sep_file() -> Vec<u8> {
    let score = [
        0x00, 0xc0, 0x00, 0x00, 0xb0, 99, 20, 0x00, 6, 2, 0x00, 0x90, 60, 100, 0x18, 60, 0, 0x00,
        0xe0, 0x00, 0x50, 0x00, 0xb0, 99, 30, 0x00, 0xff, 0x51, 0x07, 0xa1, 0x20, 0x00, 0xff, 0x2f,
        0x00,
    ];
    let mut b = b"pQES\0\0".to_vec();
    for id in 0..2 {
        b.extend([0, id, 0, 48, 0x07, 0xa1, 0x20, 4, 2]);
        b.extend((score.len() as u32).to_be_bytes());
        b.extend(score);
    }
    b
}

fn seq_file() -> Vec<u8> {
    let sep = sep_file();
    let mut b = b"pQES\0\0\0\x01\0\x30\x07\xa1\x20\x04\x02".to_vec();
    b.extend(&sep[19..19 + 35]);
    b
}

fn read_sequence(bytes: &[u8]) {
    psx_seq::discovery_hint(bytes);
    // The same bytes as a container member.
    psx_seq::discovery_hint(&[&[0xee; 4], bytes].concat());
    for container in [
        psx_seq::Container::Detect,
        psx_seq::Container::Seq,
        psx_seq::Container::Sep,
    ] {
        let Ok(file) = psx_seq::parse(bytes, container) else {
            continue;
        };
        file.summary();
        for sequence in &file.sequences {
            for i in 0..sequence.events.len().min(64) {
                sequence.event_json(i);
            }
            let _ = psx_seq::to_smf(sequence, psx_seq::SmfOptions { loop_markers: true });
        }
    }
}

fn read_psx_adpcm(bytes: &[u8]) {
    for (loop_offset, as_9) in [(None, false), (Some(16), true)] {
        if let Ok(stream) = psx_adpcm::Stream::parse(bytes, 0, loop_offset, as_9, 100_000) {
            stream.first_pass();
            stream.with_traversals(2);
        }
    }
    if let Ok(header) = psx_adpcm::Vag::parse(bytes) {
        header.report();
    }
    if vab::stream_of(bytes, 0).is_ok() {
        let _ = spu_voice::render(&spu_voice::VoiceSetup {
            region: bytes,
            pitch: 0x1000,
            adsr1: 0x80ff,
            adsr2: 0x5fc0,
            key_on_samples: 500,
            release_samples: 100,
        });
    }
}

#[test]
fn damaged_playstation_files_never_panic() {
    let bank = vab_file();
    assert!(vab::Vab::parse_combined(&bank).is_ok());
    damage("vab", &bank, &read_vab);
    for (name, file) in [("seq", seq_file()), ("sep", sep_file())] {
        assert!(psx_seq::parse(&file, psx_seq::Container::Detect).is_ok());
        damage(name, &file, &read_sequence);
    }
    let stream = psx_stream();
    assert!(psx_adpcm::Stream::parse(&stream, 0, None, false, 1000).is_ok());
    damage("psx adpcm", &stream, &read_psx_adpcm);
    let (header, _) = psx_adpcm::build_header(None, stream.len(), 22050, Some("name")).unwrap();
    let vag = [&header[..], &stream].concat();
    assert!(psx_adpcm::Vag::parse(&vag).is_ok());
    damage("vag", &vag, &read_psx_adpcm);
}

// Nintendo DS

fn nds_file(id: &[u8; 4], blocks: u16, payload: &[u8]) -> Vec<u8> {
    let mut b = id.to_vec();
    b.extend([0xff, 0xfe, 0, 1]);
    b.extend(u32s(&[16 + payload.len() as u32]));
    b.extend(u16s(&[16, blocks]));
    b.extend(payload);
    b
}

fn data_block(payload: &[u8]) -> Vec<u8> {
    let mut b = b"DATA".to_vec();
    b.extend(u32s(&[8 + payload.len() as u32]));
    b.extend(payload);
    b
}

fn nds_wave(kind: u8, looped: u8, loop_words: u16, data: &[u8]) -> Vec<u8> {
    let mut b = vec![kind, looped];
    b.extend(u16s(&[16000, 1047, loop_words]));
    b.extend(u32s(&[(data.len() / 4) as u32 - u32::from(loop_words)]));
    b.extend(data);
    b
}

fn ima(samples: usize) -> Vec<u8> {
    let pcm: Vec<i32> = wave(samples).into_iter().map(i32::from).collect();
    nds_adpcm::encode(&pcm).bytes
}

fn swav_file() -> Vec<u8> {
    nds_file(b"SWAV", 1, &data_block(&nds_wave(2, 1, 5, &ima(120))))
}

fn swar_file() -> Vec<u8> {
    let waves = [
        nds_wave(2, 1, 5, &ima(120)),
        nds_wave(1, 0, 0, &[7; 64]),
        nds_wave(0, 1, 4, &[9; 32]),
    ];
    let mut payload = vec![0u8; 32];
    payload.extend(u32s(&[3]));
    let mut at = 0x3c + 12;
    for w in &waves {
        payload.extend(u32s(&[at as u32]));
        at += w.len();
    }
    payload.extend(waves.concat());
    nds_file(b"SWAR", 1, &data_block(&payload))
}

fn sbnk_file() -> Vec<u8> {
    let definition = |swav: u16| [u16s(&[swav, 0]), vec![60, 127, 100, 120, 127, 64]].concat();
    let drums = [
        vec![36, 37],
        u16s(&[1]),
        definition(1),
        u16s(&[1]),
        definition(2),
    ]
    .concat();
    let split = [
        vec![50, 127, 0, 0, 0, 0, 0, 0],
        u16s(&[1]),
        definition(1),
        u16s(&[1]),
        definition(2),
    ]
    .concat();
    let mut payload = vec![0u8; 32];
    payload.extend(u32s(&[4]));
    let base = 0x3c + 16;
    for (kind, at) in [
        (1u8, base),
        (16, base + 10),
        (17, base + 10 + drums.len()),
        (0, 0),
    ] {
        payload.push(kind);
        payload.extend(u16s(&[at as u16]));
        payload.push(0);
    }
    payload.extend([definition(0), drums, split].concat());
    nds_file(b"SBNK", 1, &data_block(&payload))
}

fn strm_file() -> Vec<u8> {
    let mut payload = b"HEAD".to_vec();
    payload.extend(u32s(&[0x50]));
    payload.extend([2, 1, 2, 0]);
    payload.extend(u16s(&[16000, 1047]));
    payload.extend(u32s(&[24, 64, 0x68, 3, 16, 24, 12, 16]));
    payload.extend([0u8; 32]);
    let data = [ima(24), ima(24), ima(24), ima(24), ima(16), ima(16)].concat();
    payload.extend(data_block(&data));
    nds_file(b"STRM", 2, &payload)
}

fn sdat_file() -> Vec<u8> {
    let members = [sbnk_file(), swar_file(), strm_file()];
    let mut info = b"INFO".to_vec();
    info.extend([0u8; 0x3c]);
    let bank = [u16s(&[0, 0, 0]), vec![0xff; 6]].concat();
    let group = [u32s(&[1]), vec![1, 0, 0, 0], u32s(&[0])].concat();
    let stream = [u16s(&[2, 0]), vec![127, 64, 0, 0, 0, 0, 0, 0]].concat();
    for (list, entry) in [(2, bank), (3, u16s(&[1, 0])), (5, group), (7, stream)] {
        let at = info.len();
        put32(&mut info, 8 + 4 * list, at);
        info.extend(u32s(&[2, at as u32 + 12, at as u32 + 12]));
        info.extend(entry);
    }
    let length = info.len();
    put32(&mut info, 4, length);
    let fat_at = 0x40 + info.len();
    let file_at = fat_at + 12 + 16 * members.len();
    let mut fat = b"FAT ".to_vec();
    fat.extend(u32s(&[
        12 + 16 * members.len() as u32,
        members.len() as u32,
    ]));
    let mut at = file_at + 16;
    for m in &members {
        fat.extend(u32s(&[at as u32, m.len() as u32, 0, 0]));
        at += m.len();
    }
    let mut file = b"FILE".to_vec();
    file.extend(u32s(&[(at - file_at) as u32, members.len() as u32, 0]));
    file.extend(members.concat());
    let mut b = b"SDAT\xff\xfe\0\x01".to_vec();
    b.extend(u32s(&[at as u32]));
    b.extend(u16s(&[0x40, 3]));
    for (offset, size) in [
        (0, 0),
        (0x40, info.len()),
        (fat_at, fat.len()),
        (file_at, file.len()),
    ] {
        b.extend(u32s(&[offset as u32, size as u32]));
    }
    b.extend([0u8; 16]);
    b.extend([info, fat, file].concat());
    b
}

fn read_nds(bytes: &[u8]) {
    if let Ok(h) = nds_sound::FileHeader::parse(bytes) {
        h.report();
    }
    if let Ok(f) = nds_sound::Swav::parse(bytes) {
        f.report();
        let _ = f.wave.decode(bytes);
    }
    if let Ok(f) = nds_sound::Swar::parse(bytes) {
        f.report();
        f.layout();
        for w in f.waves.iter().flatten() {
            w.report();
            let _ = w.decode(bytes);
        }
    }
    if let Ok(f) = nds_sound::Sbnk::parse(bytes) {
        f.report();
        f.coverage();
        for instrument in &f.instruments {
            instrument.report();
        }
    }
    if let Ok(f) = nds_sound::Strm::parse(bytes) {
        f.report();
        for channel in 0..usize::from(f.channels) {
            let _ = f.decode_channel(bytes, channel);
        }
    }
    if let Ok(f) = nds_sound::Sdat::parse(bytes) {
        f.report();
        for (l, list) in f.info.iter().flatten().enumerate() {
            for (i, entry) in list.entries.iter().enumerate().take(16) {
                f.name(l, i);
                if let Some(entry) = entry {
                    f.info_entry_report(l, i, entry);
                }
            }
        }
        for i in 0..f.fat.len().min(8) {
            f.references(i);
            f.bank_wave_archives(i);
            if let Ok(member) = f.member(bytes, i)
                && !member.starts_with(b"SDAT")
            {
                read_nds(member);
            }
        }
    }
}

#[test]
fn damaged_nintendo_ds_files_never_panic() {
    assert!(nds_sound::Swav::parse(&swav_file()).is_ok());
    assert!(nds_sound::Swar::parse(&swar_file()).is_ok());
    assert!(nds_sound::Sbnk::parse(&sbnk_file()).is_ok());
    assert!(nds_sound::Strm::parse(&strm_file()).is_ok());
    assert!(nds_sound::Sdat::parse(&sdat_file()).unwrap().info.is_ok());
    for (name, file) in [
        ("swav", swav_file()),
        ("swar", swar_file()),
        ("sbnk", sbnk_file()),
        ("strm", strm_file()),
        ("sdat", sdat_file()),
    ] {
        damage(name, &file, &read_nds);
    }
}

// Samples and streams

fn read_adx(bytes: &[u8]) {
    let Ok(file) = adx::Adx::parse(bytes) else {
        return;
    };
    let arithmetic = adx::Arithmetic::default();
    file.report(arithmetic);
    if file.decoded_samples() < 100_000 {
        let _ = adx::decode_stream(&file, arithmetic);
    }
}

fn read_wav(bytes: &[u8]) {
    if let Ok(file) = wav::parse(bytes) {
        file.report();
        file.smpl_report();
        let _ = sample_wav::channel_values(&file);
    }
    sample_codec::wav_facts(bytes);
}

/// Converts one encoding to several sample targets; returns how many accept it.
fn convert(data: &[u8], encoding: &str) -> usize {
    let mut converted = 0;
    for (target, loop_policy) in [
        ("brr", LoopPolicy::Finite),
        ("psx_adpcm", LoopPolicy::Preserve),
        ("s16le", LoopPolicy::Finite),
    ] {
        let result = sample_codec::convert(&SampleRequest {
            data,
            encoding,
            target,
            sample_rate: 16000,
            loop_offset: (encoding == "brr").then_some(9),
            loop_repeats: 0,
            loop_policy,
            wav: (encoding == "wav").then(|| WavOptions {
                channel: Some(0),
                smpl_loop: Some(0),
                ..Default::default()
            }),
            target_sample_rate: None,
            root: None,
            psx: (encoding == "psx_adpcm").then(PsxOptions::default),
            md_dac: (encoding == "md_dac4").then_some(md_dac::NibbleOrder::HighFirst),
            gain_db: None,
        });
        converted += usize::from(result.is_ok());
    }
    converted
}

#[test]
fn damaged_sample_files_never_panic() {
    let stream = adx::encode(
        &[wave(200), wave(200)],
        adx::EncodeParams {
            sample_rate: 22050,
            highpass: 500,
            looping: Some((32, 192)),
            sector_bytes: None,
            alignment_samples: 0,
        },
    )
    .unwrap();
    assert!(adx::Adx::parse(&stream).is_ok());
    damage("adx", &stream, &read_adx);

    let pcm: Vec<u8> = wave(224).iter().flat_map(|v| v.to_le_bytes()).collect();
    let smpl = wav::smpl_body(60, 0, &[(0, 112, 223, 0)]);
    let file = wav::build(1, 1, 16000, 16, None, &pcm, &[(b"smpl", smpl)]);
    assert!(wav::parse(&file).is_ok());
    damage("wav", &file, &read_wav);
    let extensible = wav::build(0xfffe, 2, 16000, 24, Some(1), &pcm[..444], &[]);
    assert!(wav::parse(&extensible).is_ok());
    damage("extensible wav", &extensible, &read_wav);

    let brr = [
        [0x80, 1, 2, 3, 4, 5, 6, 7, 8],
        [0x84, 9, 10, 11, 12, 13, 14, 15, 16],
        [0x73, 0x72, 0x14, 0x72, 0x14, 0x72, 0x14, 0x72, 0x14],
    ]
    .concat();
    for (encoding, original) in [
        ("wav", file),
        ("brr", brr),
        ("md_dac4", pcm[..64].to_vec()),
        ("psx_adpcm", psx_stream()),
    ] {
        assert!(convert(&original, encoding) > 0, "{encoding}");
        damage_times(encoding, &original, CONVERTED, &|bytes| {
            convert(bytes, encoding);
        });
    }
}

// MIDI and native banks

fn midi_file() -> Vec<u8> {
    let track = [
        0x00, 0xff, 0x03, 4, b'L', b'e', b'a', b'd', 0x00, 0xff, 0x51, 3, 0x07, 0xa1, 0x20, 0x00,
        0xf0, 5, 0x7e, 0x7f, 0x09, 0x01, 0xf7, 0x00, 0xc0, 5, 0x00, 0xb0, 7, 100, 0x00, 0x90, 60,
        100, 0x60, 60, 0, 0x81, 0x00, 0xe0, 0, 0x40, 0x00, 0xff, 0x2f, 0,
    ];
    let mut b = b"MThd\0\0\0\x06\0\x01\0\x02\0\x60".to_vec();
    for _ in 0..2 {
        b.extend(b"MTrk");
        b.extend((track.len() as u32).to_be_bytes());
        b.extend(track);
    }
    b
}

fn read_midi(bytes: &[u8]) {
    // The MIDI library negates the SMPTE frame-rate byte 0x80 with an overflow
    // check in debug builds only; release builds refuse the header.
    if cfg!(debug_assertions)
        && bytes
            .windows(13)
            .any(|w| w.starts_with(b"MThd") && w[12] == 0x80)
    {
        return;
    }
    let _ = midi::read_smf(bytes);
    let _ = midi::read_smf_preserving(bytes);
    let _ = midi::source_layout(bytes);
    let _ = midi::source_summary(bytes);
    midi::analyze_smf(bytes);
    midi::preview_blockers(bytes);
    midi::compare_midi(&midi_file(), bytes);
    let children = midi::embedded_midi(bytes);
    midi::container_summary(bytes, &children);
}

/// A driver module: blocks of (length, address, data), ended by length 0.
fn module_file() -> Vec<u8> {
    let mut b = Vec::new();
    for (address, length) in [(0x0800u16, 24usize), (0x3c00, 40)] {
        b.extend(u16s(&[length as u16, address]));
        b.extend((0..length).map(|i| i as u8));
    }
    b.extend(u16s(&[0, 0x0800]));
    b
}

fn read_module(bytes: &[u8]) {
    for offset in [0, 1, bytes.len()] {
        let _ = instrument_source::module_at(bytes, offset);
    }
    instrument_source::discover_compile_sources(bytes);
    let _ = instruments::module_blocks(bytes);
}

fn read_fm_bank(bytes: &[u8]) {
    for packing in ["operator_rows", "register_columns"] {
        let layout: fm::FmLayout = serde_json::from_value(json!({
            "record_offsets": [0, 32], "record_size": 29, "algorithm_offset": 0,
            "operators_offset": 1, "packing": packing}))
        .unwrap();
        if let Ok(bank) = fm::FmBank::new(bytes.to_vec(), layout, fm::OpnChip::Ym2612) {
            for index in 0..3 {
                let _ = bank.patch(index);
                let _ = bank.inspect(index);
            }
        }
    }
}

#[test]
fn damaged_midi_and_bank_files_never_panic() {
    let file = midi_file();
    assert!(midi::source_summary(&file).is_ok());
    damage("midi", &file, &read_midi);
    let rmid = [
        b"RIFF".to_vec(),
        u32s(&[12 + file.len() as u32]),
        b"RMIDdata".to_vec(),
        u32s(&[file.len() as u32]),
        file,
    ]
    .concat();
    damage("rmid", &rmid, &read_midi);
    damage("driver module", &module_file(), &read_module);
    damage("fm bank", &[0x35; 64], &read_fm_bank);
}
