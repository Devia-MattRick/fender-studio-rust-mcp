//! Pure-Rust Standard MIDI File (SMF Type 1) writer with dynamic Tempo Map, Time Signatures,
//! and Toontrack EZdrummer 3 drum mapping.

use std::fs;
use std::path::Path;

use fsp_core::error::{ErrorKind, FspError, Result};

use crate::types::{MidiExportReport, MidiExportSpec};

/// Canonical Toontrack / EZdrummer 3 MIDI note numbers (Channel 10 / 0-indexed `9`).
pub mod ezdrummer3 {
    /// Kick drum (`C1`).
    pub const KICK: u8 = 36;
    /// Snare sidestick / ghost (`C#1`).
    pub const SNARE_SIDESTICK: u8 = 37;
    /// Snare center (`D1`).
    pub const SNARE_CENTER: u8 = 38;
    /// Snare rimshot (`E1`).
    pub const SNARE_RIMSHOT: u8 = 40;
    /// Hi-Hat closed tip (`F#1`).
    pub const HIHAT_CLOSED: u8 = 42;
    /// Hi-Hat pedal (`G#1`).
    pub const HIHAT_PEDAL: u8 = 44;
    /// Hi-Hat open (`A#1`).
    pub const HIHAT_OPEN: u8 = 46;
    /// Rack Tom 1 (`C2`).
    pub const TOM_HIGH: u8 = 48;
    /// Rack Tom 2 (`B1`).
    pub const TOM_MID: u8 = 47;
    /// Rack Tom 3 (`A1`).
    pub const TOM_LOW: u8 = 45;
    /// Floor Tom 1 (`G1`).
    pub const FLOOR_TOM_1: u8 = 43;
    /// Floor Tom 2 (`F1`).
    pub const FLOOR_TOM_2: u8 = 41;
    /// Crash 1 Left (`C#2`).
    pub const CRASH_1: u8 = 49;
    /// Crash 1 Choke (`D2` / Toontrack mute).
    pub const CRASH_1_CHOKE: u8 = 50;
    /// Ride Bow (`D#2`).
    pub const RIDE_BOW: u8 = 51;
    /// China (`E2`).
    pub const CHINA: u8 = 52;
    /// Ride Bell (`F2`).
    pub const RIDE_BELL: u8 = 53;
    /// Splash (`G2`).
    pub const SPLASH: u8 = 55;
    /// Crash 2 Right (`A2`).
    pub const CRASH_2: u8 = 57;
    /// Crash 2 Choke (`A#2`).
    pub const CRASH_2_CHOKE: u8 = 58;
}

/// Resolves a symbolic drum piece name (e.g. `"kick"`, `"snare"`, `"china"`) to an EZdrummer 3 MIDI pitch.
pub fn resolve_ezdrummer_piece(name: &str) -> Option<u8> {
    match name.trim().to_ascii_lowercase().as_str() {
        "kick" | "bd" => Some(ezdrummer3::KICK),
        "snare" | "snare_center" | "sd" => Some(ezdrummer3::SNARE_CENTER),
        "snare_rimshot" | "rimshot" => Some(ezdrummer3::SNARE_RIMSHOT),
        "snare_sidestick" | "sidestick" | "ghost" => Some(ezdrummer3::SNARE_SIDESTICK),
        "hihat_closed" | "hh_closed" | "chh" => Some(ezdrummer3::HIHAT_CLOSED),
        "hihat_pedal" | "hh_pedal" | "phh" => Some(ezdrummer3::HIHAT_PEDAL),
        "hihat_open" | "hh_open" | "ohh" => Some(ezdrummer3::HIHAT_OPEN),
        "tom_high" | "tom1" => Some(ezdrummer3::TOM_HIGH),
        "tom_mid" | "tom2" => Some(ezdrummer3::TOM_MID),
        "tom_low" | "tom3" => Some(ezdrummer3::TOM_LOW),
        "floor_tom_1" | "floor1" | "ft1" => Some(ezdrummer3::FLOOR_TOM_1),
        "floor_tom_2" | "floor2" | "ft2" => Some(ezdrummer3::FLOOR_TOM_2),
        "crash_1" | "crash1" | "crash" => Some(ezdrummer3::CRASH_1),
        "crash_1_choke" | "crash_choke" => Some(ezdrummer3::CRASH_1_CHOKE),
        "crash_2" | "crash2" => Some(ezdrummer3::CRASH_2),
        "crash_2_choke" => Some(ezdrummer3::CRASH_2_CHOKE),
        "china" => Some(ezdrummer3::CHINA),
        "ride" | "ride_bow" => Some(ezdrummer3::RIDE_BOW),
        "ride_bell" | "bell" => Some(ezdrummer3::RIDE_BELL),
        "splash" => Some(ezdrummer3::SPLASH),
        _ => None,
    }
}

/// Encodes a [`MidiExportSpec`] into raw SMF Type 1 bytes.
pub fn encode_smf_type1(spec: &MidiExportSpec) -> Result<Vec<u8>> {
    let ppqn = spec.ppqn.unwrap_or(480);
    if ppqn == 0 {
        return Err(FspError::new(
            ErrorKind::Validation,
            "ppqn must be greater than zero",
        ));
    }

    let conductor_track = build_conductor_track(spec, ppqn)?;
    let note_track = build_note_track(spec, ppqn)?;

    let mut out = Vec::with_capacity(14 + conductor_track.len() + note_track.len());
    // MThd header: format 1, 2 tracks, ppqn
    out.extend_from_slice(b"MThd");
    out.extend_from_slice(&6_u32.to_be_bytes());
    out.extend_from_slice(&1_u16.to_be_bytes());
    out.extend_from_slice(&2_u16.to_be_bytes());
    out.extend_from_slice(&ppqn.to_be_bytes());

    write_chunk(&mut out, *b"MTrk", &conductor_track);
    write_chunk(&mut out, *b"MTrk", &note_track);
    Ok(out)
}

/// Encodes and writes a [`MidiExportSpec`] to `output_path` on disk.
pub fn write_smf_file(output_path: &Path, spec: &MidiExportSpec) -> Result<MidiExportReport> {
    let bytes = encode_smf_type1(spec)?;
    if let Some(parent) = output_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|err| {
            FspError::new(
                ErrorKind::Io,
                format!("failed to create directory '{}': {err}", parent.display()),
            )
        })?;
    }
    fs::write(output_path, &bytes).map_err(|err| {
        FspError::new(
            ErrorKind::Io,
            format!(
                "failed to write MIDI file '{}': {err}",
                output_path.display()
            ),
        )
    })?;

    Ok(MidiExportReport {
        output_path: output_path.display().to_string(),
        bytes_written: bytes.len(),
        ppqn: spec.ppqn.unwrap_or(480),
        note_count: spec.notes.len(),
        tempo_event_count: spec.tempo_map.len().max(1),
        time_signature_count: spec.time_signatures.len().max(1),
    })
}

fn build_conductor_track(spec: &MidiExportSpec, ppqn: u16) -> Result<Vec<u8>> {
    let mut events: Vec<(u32, u8, Vec<u8>)> = Vec::new();

    // Track name
    let name = spec.track_name.as_deref().unwrap_or("Conductor");
    events.push((0, 0, meta_text(0x03, name)));

    // Time signatures (default 4/4 at tick 0)
    if spec.time_signatures.is_empty() {
        events.push((0, 1, meta_time_sig(4, 4)?));
    } else {
        for ts in &spec.time_signatures {
            let tick = beats_to_ticks(ts.beat, ppqn);
            events.push((tick, 1, meta_time_sig(ts.numerator, ts.denominator)?));
        }
    }

    // Tempo map (default 120 BPM at tick 0)
    if spec.tempo_map.is_empty() {
        events.push((0, 2, meta_tempo(120.0)?));
    } else {
        for tm in &spec.tempo_map {
            let tick = beats_to_ticks(tm.beat, ppqn);
            events.push((tick, 2, meta_tempo(tm.bpm)?));
        }
    }

    events.sort_by_key(|(tick, order, _)| (*tick, *order));
    Ok(serialize_track_events(&events))
}

fn build_note_track(spec: &MidiExportSpec, ppqn: u16) -> Result<Vec<u8>> {
    let channel = spec.channel.unwrap_or(9).min(15);
    let mut events: Vec<(u32, u8, Vec<u8>)> = Vec::with_capacity(spec.notes.len() * 2 + 1);
    let name = spec.track_name.as_deref().unwrap_or("EZdrummer 3 Drums");
    events.push((0, 0, meta_text(0x03, name)));

    for note in &spec.notes {
        let pitch = match (note.pitch, note.piece.as_deref()) {
            (Some(p), _) if p <= 127 => p,
            (Some(p), _) => {
                return Err(FspError::new(
                    ErrorKind::Validation,
                    format!("MIDI pitch {p} out of range 0..=127"),
                ));
            }
            (None, Some(piece)) => resolve_ezdrummer_piece(piece).ok_or_else(|| {
                FspError::new(
                    ErrorKind::Validation,
                    format!("unknown EZdrummer piece '{piece}'"),
                )
            })?,
            (None, None) => {
                return Err(FspError::new(
                    ErrorKind::Validation,
                    "each MIDI note must specify either 'pitch' or 'piece'",
                ));
            }
        };

        let velocity = note.velocity.clamp(1, 127);
        let start_tick = beats_to_ticks(note.start_beat, ppqn);
        let dur_ticks = beats_to_ticks(note.duration_beats.max(0.05), ppqn).max(1);
        let end_tick = start_tick.saturating_add(dur_ticks);

        // NoteOff before NoteOn at same tick (order 1 vs 2)
        events.push((start_tick, 2, vec![0x90 | channel, pitch, velocity]));
        events.push((end_tick, 1, vec![0x80 | channel, pitch, 0]));
    }

    events.sort_by_key(|(tick, order, _)| (*tick, *order));
    Ok(serialize_track_events(&events))
}

fn serialize_track_events(events: &[(u32, u8, Vec<u8>)]) -> Vec<u8> {
    let mut data = Vec::new();
    let mut last_tick = 0_u32;
    for (tick, _, payload) in events {
        let delta = tick.saturating_sub(last_tick);
        write_vlq(&mut data, delta);
        data.extend_from_slice(payload);
        last_tick = *tick;
    }
    // End of Track meta event
    write_vlq(&mut data, 0);
    data.extend_from_slice(&[0xFF, 0x2F, 0x00]);
    data
}

fn beats_to_ticks(beats: f64, ppqn: u16) -> u32 {
    if !beats.is_finite() || beats <= 0.0 {
        0
    } else {
        (beats * f64::from(ppqn)).round() as u32
    }
}

fn meta_text(meta_type: u8, text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    let mut v = Vec::with_capacity(3 + bytes.len());
    v.push(0xFF);
    v.push(meta_type);
    write_vlq(&mut v, bytes.len() as u32);
    v.extend_from_slice(bytes);
    v
}

fn meta_tempo(bpm: f64) -> Result<Vec<u8>> {
    if !bpm.is_finite() || bpm <= 10.0 || bpm > 400.0 {
        return Err(FspError::new(
            ErrorKind::Validation,
            format!("invalid BPM {bpm}; expected 10..=400"),
        ));
    }
    let us_per_quarter = (60_000_000.0 / bpm).round() as u32;
    let b = us_per_quarter.to_be_bytes();
    Ok(vec![0xFF, 0x51, 0x03, b[1], b[2], b[3]])
}

fn meta_time_sig(numerator: u8, denominator: u8) -> Result<Vec<u8>> {
    if numerator == 0 || !denominator.is_power_of_two() || denominator > 32 {
        return Err(FspError::new(
            ErrorKind::Validation,
            format!("invalid time signature {numerator}/{denominator}"),
        ));
    }
    let denom_pow = denominator.trailing_zeros() as u8;
    Ok(vec![0xFF, 0x58, 0x04, numerator, denom_pow, 24, 8])
}

fn write_vlq(out: &mut Vec<u8>, mut value: u32) {
    let mut buf = [0_u8; 5];
    let mut len = 0_usize;
    buf[len] = (value & 0x7F) as u8;
    len += 1;
    value >>= 7;
    while value > 0 {
        buf[len] = ((value & 0x7F) as u8) | 0x80;
        len += 1;
        value >>= 7;
    }
    for i in (0..len).rev() {
        out.push(buf[i]);
    }
}

fn write_chunk(out: &mut Vec<u8>, tag: [u8; 4], body: &[u8]) {
    out.extend_from_slice(&tag);
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    out.extend_from_slice(body);
}

/// Reads and decodes note events from a Standard MIDI File (`.mid`) on disk.
pub fn read_smf_file(path: &Path) -> Result<Vec<crate::types::MidiNoteSpec>> {
    let bytes = fs::read(path).map_err(|err| {
        FspError::new(
            ErrorKind::Io,
            format!("failed to read MIDI file '{}': {err}", path.display()),
        )
    })?;
    decode_smf_notes(&bytes)
}

/// Decodes note events from raw SMF bytes (Type 0 or Type 1) into quarter-note beat coordinates.
pub fn decode_smf_notes(bytes: &[u8]) -> Result<Vec<crate::types::MidiNoteSpec>> {
    if bytes.len() < 14 || &bytes[0..4] != b"MThd" {
        return Err(FspError::new(
            ErrorKind::Validation,
            "invalid MIDI file: missing MThd header",
        ));
    }
    let header_len = u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    if header_len < 6 || bytes.len() < 8 + header_len {
        return Err(FspError::new(
            ErrorKind::Validation,
            "invalid MIDI file: truncated MThd header",
        ));
    }
    let ppqn = u16::from_be_bytes([bytes[12], bytes[13]]);
    if ppqn == 0 || (ppqn & 0x8000) != 0 {
        return Err(FspError::new(
            ErrorKind::Validation,
            "unsupported MIDI time division (expected positive PPQN)",
        ));
    }

    let mut pos = 8 + header_len;
    let mut notes = Vec::new();

    while pos + 8 <= bytes.len() {
        let tag = &bytes[pos..pos + 4];
        let len = u32::from_be_bytes([
            bytes[pos + 4],
            bytes[pos + 5],
            bytes[pos + 6],
            bytes[pos + 7],
        ]) as usize;
        pos += 8;
        if pos + len > bytes.len() {
            return Err(FspError::new(
                ErrorKind::Validation,
                "invalid MIDI file: truncated MTrk chunk",
            ));
        }
        if tag == b"MTrk" {
            parse_track_notes(&bytes[pos..pos + len], ppqn, &mut notes)?;
        }
        pos += len;
    }

    notes.sort_by(|a, b| {
        a.start_beat
            .total_cmp(&b.start_beat)
            .then_with(|| a.pitch.cmp(&b.pitch))
    });
    Ok(notes)
}

fn parse_track_notes(
    track: &[u8],
    ppqn: u16,
    out: &mut Vec<crate::types::MidiNoteSpec>,
) -> Result<()> {
    let mut i = 0_usize;
    let mut tick = 0_u64;
    let mut running_status: u8 = 0;
    // Active NoteOn per (channel, pitch) -> (start_tick, velocity)
    let mut active: Vec<((u8, u8), u64, u8)> = Vec::new();
    let inv_ppqn = 1.0 / f64::from(ppqn);

    while i < track.len() {
        let delta = read_vlq(track, &mut i)?;
        tick = tick.saturating_add(u64::from(delta));
        if i >= track.len() {
            break;
        }

        let status = if track[i] & 0x80 != 0 {
            let s = track[i];
            i += 1;
            if s < 0xF0 {
                running_status = s;
            }
            s
        } else {
            if running_status == 0 {
                return Err(FspError::new(
                    ErrorKind::Validation,
                    "invalid MIDI stream: missing status byte",
                ));
            }
            running_status
        };

        match status {
            0xFF => {
                if i >= track.len() {
                    break;
                }
                i += 1; // skip meta type byte
                let meta_len = read_vlq(track, &mut i)? as usize;
                i = i.saturating_add(meta_len).min(track.len());
            }
            0xF0 | 0xF7 => {
                let sysex_len = read_vlq(track, &mut i)? as usize;
                i = i.saturating_add(sysex_len).min(track.len());
            }
            _ => {
                let kind = status & 0xF0;
                let ch = status & 0x0F;
                match kind {
                    0x80 | 0x90 => {
                        if i + 2 > track.len() {
                            break;
                        }
                        let pitch = track[i] & 0x7F;
                        let vel = track[i + 1] & 0x7F;
                        i += 2;
                        if kind == 0x90 && vel > 0 {
                            active.push(((ch, pitch), tick, vel));
                        } else if let Some(idx) =
                            active.iter().position(|(k, _, _)| *k == (ch, pitch))
                        {
                            let (_, start_tick, on_vel) = active.remove(idx);
                            let dur_ticks = tick.saturating_sub(start_tick).max(1);
                            out.push(crate::types::MidiNoteSpec {
                                pitch: Some(pitch),
                                piece: None,
                                start_beat: (start_tick as f64) * inv_ppqn,
                                duration_beats: (dur_ticks as f64) * inv_ppqn,
                                velocity: on_vel,
                            });
                        }
                    }
                    0xA0 | 0xB0 | 0xE0 => {
                        i = i.saturating_add(2).min(track.len());
                    }
                    0xC0 | 0xD0 => {
                        i = i.saturating_add(1).min(track.len());
                    }
                    _ => break,
                }
            }
        }
    }
    Ok(())
}

fn read_vlq(data: &[u8], idx: &mut usize) -> Result<u32> {
    let mut val = 0_u32;
    for _ in 0..4 {
        if *idx >= data.len() {
            return Err(FspError::new(
                ErrorKind::Validation,
                "truncated VLQ in MIDI track",
            ));
        }
        let b = data[*idx];
        *idx += 1;
        val = (val << 7) | u32::from(b & 0x7F);
        if b & 0x80 == 0 {
            return Ok(val);
        }
    }
    Err(FspError::new(
        ErrorKind::Validation,
        "VLQ overflow in MIDI track",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{MidiNoteSpec, MidiTempoEvent, MidiTimeSignatureEvent};

    #[test]
    fn encodes_valid_smf_type1_with_tempo_and_time_sig() {
        let spec = MidiExportSpec {
            track_name: Some("EZ3 Metal".to_string()),
            ppqn: Some(480),
            channel: Some(9),
            tempo_map: vec![
                MidiTempoEvent {
                    beat: 0.0,
                    bpm: 105.0,
                },
                MidiTempoEvent {
                    beat: 4.0,
                    bpm: 108.5,
                },
            ],
            time_signatures: vec![
                MidiTimeSignatureEvent {
                    beat: 0.0,
                    numerator: 4,
                    denominator: 4,
                },
                MidiTimeSignatureEvent {
                    beat: 4.0,
                    numerator: 7,
                    denominator: 8,
                },
            ],
            notes: vec![
                MidiNoteSpec {
                    pitch: None,
                    piece: Some("kick".to_string()),
                    start_beat: 0.0,
                    duration_beats: 0.25,
                    velocity: 120,
                },
                MidiNoteSpec {
                    pitch: None,
                    piece: Some("snare_rimshot".to_string()),
                    start_beat: 2.0,
                    duration_beats: 0.25,
                    velocity: 124,
                },
            ],
        };

        let bytes = encode_smf_type1(&spec).expect("encode");
        assert_eq!(&bytes[0..4], b"MThd");
        assert_eq!(u16::from_be_bytes([bytes[8], bytes[9]]), 1);
        assert_eq!(u16::from_be_bytes([bytes[10], bytes[11]]), 2);
        assert_eq!(u16::from_be_bytes([bytes[12], bytes[13]]), 480);
        assert_eq!(&bytes[14..18], b"MTrk");
    }

    #[test]
    fn rejects_unknown_ezdrummer_piece() {
        let spec = MidiExportSpec {
            track_name: None,
            ppqn: Some(480),
            channel: Some(9),
            tempo_map: vec![],
            time_signatures: vec![],
            notes: vec![MidiNoteSpec {
                pitch: None,
                piece: Some("cowbell_nonexistent".to_string()),
                start_beat: 0.0,
                duration_beats: 0.25,
                velocity: 100,
            }],
        };
        let err = encode_smf_type1(&spec).unwrap_err();
        assert!(err.to_string().contains("unknown EZdrummer piece"));
    }
}
