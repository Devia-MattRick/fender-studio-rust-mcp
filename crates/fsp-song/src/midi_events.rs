//! Plane 2 offline MIDI note & event editor for Studio Pro `.song` archives (`Performances/*.musicx`).
//!
//! Uses surgical UBJSON encoding and 2PC Copy-on-Write [`SongArchive`] updates so edits never
//! depend on DAW UI focus or `Musical Functions`.

use std::path::Path;

use fsp_core::error::{ErrorKind, FspError, Result};
use serde::{Deserialize, Serialize};

use crate::archive::{SongArchive, WriteMode};
use crate::ubjson::{self, UbValue};

const NOTE_FLOAT_KEYS: &[&str] = &["start", "length", "velocity"];

/// A MIDI note in quarter-note beats for `.musicx` UBJSON encoding.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct MusicxNote {
    /// MIDI pitch (`0..=127`).
    pub pitch: u8,
    /// MIDI velocity (`1..=127`).
    pub velocity: u8,
    /// Start position in quarter-note beats.
    pub start_beats: f64,
    /// Duration in quarter-note beats (`> 0`).
    pub length_beats: f64,
}

/// Supported Plane 2 MIDI event operations on a `.song` archive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MidiEventAction {
    /// Replace all MIDI notes in the target `.musicx` performance.
    ReplaceNotes,
    /// Keep only notes inside `[start_beat, end_beat]` (trim / cut).
    Cut,
    /// Shift all notes by `delta_beats` (move).
    Move,
    /// Remove all notes in `[start_beat, end_beat]` (or all notes if unbounded).
    Delete,
}

/// Summary returned after a Plane 2 MIDI event edit on a `.song` file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MidiEventEditReport {
    /// Written `.song` path.
    pub output_path: String,
    /// Modified `Performances/*.musicx` archive entry.
    pub musicx_entry: String,
    /// Action applied.
    pub action: MidiEventAction,
    /// Note count before the edit.
    pub notes_before: usize,
    /// Note count after the edit.
    pub notes_after: usize,
}

/// Encodes a fresh `.musicx` UBJSON payload from a list of notes.
pub fn build_new_musicx(notes: &[MusicxNote]) -> Vec<u8> {
    let root = UbValue::Object(vec![("events".to_string(), notes_to_ubjson(notes))]);
    ubjson::encode(&root, NOTE_FLOAT_KEYS)
}

/// Decodes all note events from a `.musicx` UBJSON byte slice.
pub fn read_musicx_notes(raw: &[u8]) -> Result<Vec<MusicxNote>> {
    let val = ubjson::decode(raw)?;
    let mut out = Vec::new();
    if let Some(events) = val.get("events").and_then(UbValue::as_array) {
        for ev in events {
            let Some(pitch_raw) = ev.get("pitch").and_then(UbValue::as_i64) else {
                continue;
            };
            let start = ev.get("start").and_then(UbValue::as_f64).unwrap_or(0.0);
            let length = ev.get("length").and_then(UbValue::as_f64).unwrap_or(0.25);
            let vel_norm = ev.get("velocity").and_then(UbValue::as_f64).unwrap_or(0.8);
            out.push(MusicxNote {
                pitch: pitch_raw.clamp(0, 127) as u8,
                velocity: (vel_norm * 127.0).round().clamp(1.0, 127.0) as u8,
                start_beats: start,
                length_beats: length.max(0.01),
            });
        }
    }
    Ok(out)
}

/// Surgically replaces the `events` array inside a `.musicx` UBJSON buffer while preserving all
/// surrounding keys (including `Control/*` MIDI CC lanes and metadata).
pub fn replace_musicx_notes(raw: &[u8], notes: &[MusicxNote]) -> Result<Vec<u8>> {
    let mut root = ubjson::decode(raw)?;
    if let UbValue::Object(entries) = &mut root {
        let new_events = notes_to_ubjson(notes);
        if let Some((_, val)) = entries.iter_mut().find(|(k, _)| k == "events") {
            *val = new_events;
        } else {
            entries.push(("events".to_string(), new_events));
        }
        Ok(ubjson::encode(&root, NOTE_FLOAT_KEYS))
    } else {
        Ok(build_new_musicx(notes))
    }
}

/// Applies a Plane 2 MIDI event edit (`replace_notes`, `cut`, `move`, `delete`) to a `.song` file
/// using 2PC Copy-on-Write (`SongArchive::write_copy_on_write`).
#[expect(
    clippy::too_many_arguments,
    reason = "explicit typed parameters keep Plane 2 MIDI edit calls auditable"
)]
pub fn edit_song_midi_notes(
    song_path: &Path,
    output_path: &Path,
    overwrite_with_backup: bool,
    musicx_entry: Option<&str>,
    track_name: Option<&str>,
    part_start_beats: Option<f64>,
    action: MidiEventAction,
    replacement_notes: &[MusicxNote],
    start_beat: Option<f64>,
    end_beat: Option<f64>,
    delta_beats: Option<f64>,
) -> Result<MidiEventEditReport> {
    let mut archive = SongArchive::open(song_path)?;
    let target_entry = match resolve_musicx_entry(&archive, musicx_entry) {
        Ok(entry) => entry,
        Err(_) if action == MidiEventAction::ReplaceNotes => {
            return create_midi_event_in_song(
                &mut archive,
                output_path,
                overwrite_with_backup,
                track_name.unwrap_or("EZdrummer 3"),
                part_start_beats.unwrap_or(0.0),
                replacement_notes,
            );
        }
        Err(err) => return Err(err),
    };

    let raw_before = archive.raw(&target_entry).unwrap_or(&[]);
    let existing = if raw_before.is_empty() {
        Vec::new()
    } else {
        read_musicx_notes(raw_before)?
    };
    let notes_before = existing.len();

    let updated: Vec<MusicxNote> = match action {
        MidiEventAction::ReplaceNotes => replacement_notes.to_vec(),
        MidiEventAction::Cut => {
            let lo = start_beat.unwrap_or(0.0);
            let hi = end_beat.unwrap_or(f64::INFINITY);
            existing
                .into_iter()
                .filter(|n| n.start_beats >= lo && n.start_beats <= hi)
                .collect()
        }
        MidiEventAction::Move => {
            let delta = delta_beats.unwrap_or(0.0);
            existing
                .into_iter()
                .map(|mut n| {
                    n.start_beats = (n.start_beats + delta).max(0.0);
                    n
                })
                .collect()
        }
        MidiEventAction::Delete => {
            let lo = start_beat.unwrap_or(0.0);
            let hi = end_beat.unwrap_or(f64::INFINITY);
            existing
                .into_iter()
                .filter(|n| n.start_beats < lo || n.start_beats > hi)
                .collect()
        }
    };

    let notes_after = updated.len();
    let patched_bytes = if raw_before.is_empty() {
        build_new_musicx(&updated)
    } else {
        replace_musicx_notes(raw_before, &updated)?
    };

    archive.upsert_deflated(target_entry.clone(), patched_bytes);
    let mode = if overwrite_with_backup {
        WriteMode::OverwriteWithBackup
    } else {
        WriteMode::CreateNew
    };
    archive.write_to(output_path, mode)?;

    Ok(MidiEventEditReport {
        output_path: output_path.display().to_string(),
        musicx_entry: target_entry,
        action,
        notes_before,
        notes_after,
    })
}

fn create_midi_event_in_song(
    archive: &mut SongArchive,
    output_path: &Path,
    overwrite_with_backup: bool,
    track_name: &str,
    part_start_beats: f64,
    notes: &[MusicxNote],
) -> Result<MidiEventEditReport> {
    let clip_id = format!("{{{}}}", uuid::Uuid::new_v4().to_string().to_uppercase());
    let safe_name: String = track_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == ' ' || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let clip_name = format!("{safe_name} MIDI");
    let musicx_entry = format!("Performances/{clip_name}.musicx");

    let part_length = notes
        .iter()
        .map(|n| n.start_beats + n.length_beats)
        .fold(4.0_f64, f64::max)
        .ceil();

    // 1. Write Performances/<clip_name>.musicx (UBJSON)
    let musicx_bytes = build_new_musicx(notes);
    archive.upsert_deflated(musicx_entry.clone(), musicx_bytes);

    // 2. Splice <MusicClip> with <Url x:id="dataPath" url="media:///..."/> into Song/mediapool.xml
    if let Some(mp_xml) = archive.text("Song/mediapool.xml")? {
        let clip_tag = format!(
            "\t\t\t<MusicClip mediaID=\"{clip_id}\" name=\"{clip_name}\">\n\t\t\t\t<Url x:id=\"dataPath\" type=\"1\" url=\"media:///{musicx_entry}\"/>\n\t\t\t</MusicClip>\n"
        );
        let patched_mp = if mp_xml.contains("<MediaFolder name=\"Music\"/>") {
            mp_xml.replacen(
                "<MediaFolder name=\"Music\"/>",
                &format!("<MediaFolder name=\"Music\">\n{clip_tag}\t\t</MediaFolder>"),
                1,
            )
        } else if let Some(idx) = mp_xml.find("<MediaFolder name=\"Music\">") {
            let after = idx + "<MediaFolder name=\"Music\">".len();
            format!("{}\n{clip_tag}{}", &mp_xml[..after], &mp_xml[after..])
        } else {
            mp_xml
        };
        archive.set_text("Song/mediapool.xml", &patched_mp)?;
    }

    // 3. Splice <MusicEvent> into target <MediaTrack> inside Song/song.xml
    if let Some(song_xml) = archive.text("Song/song.xml")? {
        let patched_song = splice_music_event_into_track(
            &song_xml,
            track_name,
            &clip_name,
            &clip_id,
            part_start_beats,
            part_length,
        )?;
        archive.set_text("Song/song.xml", &patched_song)?;
    }

    let mode = if overwrite_with_backup {
        WriteMode::OverwriteWithBackup
    } else {
        WriteMode::CreateNew
    };
    archive.write_to(output_path, mode)?;

    Ok(MidiEventEditReport {
        output_path: output_path.display().to_string(),
        musicx_entry,
        action: MidiEventAction::ReplaceNotes,
        notes_before: 0,
        notes_after: notes.len(),
    })
}

fn splice_music_event_into_track(
    song_xml: &str,
    track_name: &str,
    event_name: &str,
    clip_id: &str,
    start_beats: f64,
    length_beats: f64,
) -> Result<String> {
    let needle = format!("name=\"{track_name}\"");
    let track_attr_pos = song_xml.find(&needle).ok_or_else(|| {
        FspError::new(
            ErrorKind::NotFound,
            format!("track '{track_name}' not found in Song/song.xml"),
        )
    })?;
    let close_rel = song_xml[track_attr_pos..]
        .find("</MediaTrack>")
        .ok_or_else(|| {
            FspError::new(
                ErrorKind::Internal,
                format!("malformed <MediaTrack> for '{track_name}' in Song/song.xml"),
            )
        })?;
    let insert_at = track_attr_pos + close_rel;
    let event_xml = format!(
        "\t\t\t\t<List x:id=\"Events\">\n\t\t\t\t\t<MusicPart clipID=\"{clip_id}\" timeFormat=\"2\" start=\"{start_beats}\" length=\"{length_beats}\" name=\"{event_name}\"/>\n\t\t\t\t</List>\n\t\t\t"
    );
    Ok(format!(
        "{}{event_xml}{}",
        &song_xml[..insert_at],
        &song_xml[insert_at..]
    ))
}

fn resolve_musicx_entry(archive: &SongArchive, explicit: Option<&str>) -> Result<String> {
    if let Some(name) = explicit {
        return Ok(name.to_string());
    }
    archive
        .names()
        .find(|n| n.starts_with("Performances/") && n.ends_with(".musicx"))
        .map(str::to_string)
        .ok_or_else(|| {
            FspError::new(
                ErrorKind::NotFound,
                "no Performances/*.musicx entry found in .song archive",
            )
        })
}

fn notes_to_ubjson(notes: &[MusicxNote]) -> UbValue {
    let items: Vec<UbValue> = notes
        .iter()
        .map(|n| {
            UbValue::Object(vec![
                (
                    "pitch".to_string(),
                    UbValue::Int(i64::from(n.pitch.min(127))),
                ),
                ("start".to_string(), UbValue::Float(n.start_beats.max(0.0))),
                (
                    "length".to_string(),
                    UbValue::Float(n.length_beats.max(0.01)),
                ),
                (
                    "velocity".to_string(),
                    UbValue::Float(f64::from(n.velocity.clamp(1, 127)) / 127.0),
                ),
            ])
        })
        .collect();
    UbValue::Array(items)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_musicx_notes_and_preserves_cc_lanes() {
        let initial = UbValue::Object(vec![
            (
                "Control/1".to_string(),
                UbValue::Array(vec![UbValue::Object(vec![
                    ("start".to_string(), UbValue::Float(0.0)),
                    ("value".to_string(), UbValue::Float(0.5)),
                ])]),
            ),
            (
                "events".to_string(),
                notes_to_ubjson(&[MusicxNote {
                    pitch: 36,
                    velocity: 100,
                    start_beats: 0.0,
                    length_beats: 0.25,
                }]),
            ),
        ]);
        let raw = ubjson::encode(&initial, &["start", "length", "velocity", "value"]);

        let new_notes = vec![
            MusicxNote {
                pitch: 36,
                velocity: 124,
                start_beats: 0.0,
                length_beats: 0.25,
            },
            MusicxNote {
                pitch: 40,
                velocity: 127,
                start_beats: 2.0,
                length_beats: 0.5,
            },
        ];

        let patched = replace_musicx_notes(&raw, &new_notes).expect("patch musicx");
        let decoded_root = ubjson::decode(&patched).expect("decode root");
        assert!(decoded_root.get("Control/1").is_some());

        let read_back = read_musicx_notes(&patched).expect("read notes");
        assert_eq!(read_back.len(), 2);
        assert_eq!(read_back[0].pitch, 36);
        assert_eq!(read_back[0].velocity, 124);
        assert_eq!(read_back[1].pitch, 40);
        assert_eq!(read_back[1].velocity, 127);
    }
}
