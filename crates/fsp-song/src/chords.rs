//! Krumhansl-Schmuckler key estimation and `Song/song.xml` `ChordTrack` reader.

use fsp_core::error::{FspError, Result};
use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use serde::{Deserialize, Serialize};

const NOTE_NAMES: [&str; 12] = [
    "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
];

// Krumhansl-Schmuckler key profiles.
const KS_MAJOR: [f64; 12] = [
    6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88,
];
const KS_MINOR: [f64; 12] = [
    6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17,
];

const CHORD_TEMPLATES: &[(&[u8], &str)] = &[
    (&[0, 4, 7], ""),
    (&[0, 3, 7], "m"),
    (&[0, 7], "5"),
    (&[0, 3, 6], "dim"),
    (&[0, 4, 8], "aug"),
    (&[0, 5, 7], "sus4"),
    (&[0, 2, 7], "sus2"),
    (&[0, 4, 7, 10], "7"),
    (&[0, 4, 7, 11], "maj7"),
    (&[0, 3, 7, 10], "m7"),
    (&[0, 3, 7, 11], "mMaj7"),
    (&[0, 3, 6, 9], "dim7"),
    (&[0, 3, 6, 10], "m7b5"),
    (&[0, 4, 7, 9], "6"),
    (&[0, 3, 7, 9], "m6"),
    (&[0, 2, 4, 7], "add9"),
    (&[0, 2, 4, 7, 10], "9"),
    (&[0, 2, 3, 7, 10], "m9"),
];

/// Musical mode returned by [`estimate_key`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// Major mode.
    Major,
    /// Minor mode.
    Minor,
}

/// Duration-weighted MIDI note input for key estimation.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PitchNote {
    /// MIDI pitch (`0..=127`).
    pub pitch: u8,
    /// Duration in quarter-note beats.
    pub duration_beats: f64,
}

/// Result of Krumhansl-Schmuckler key estimation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KeyEstimate {
    /// Human-readable key name (e.g. `"C major"`, `"A minor"`).
    pub key: String,
    /// Tonic pitch class (`0 = C .. 11 = B`).
    pub root_pc: u8,
    /// Circle-of-fifths key signature (`0 = C major / A minor`, `1 = G major / E minor`, `-1 = F major / D minor`).
    pub fifths: i8,
    /// Major or minor mode.
    pub mode: Mode,
    /// Pearson correlation coefficient rounded to 3 decimal places.
    pub confidence: f64,
}

/// A decoded chord event from `Song/song.xml`'s `<ChordTrack>`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChordEvent {
    /// Display name (e.g. `"Cmaj7"`, `"Am"`, `"F"`).
    pub name: String,
    /// Root note spelling (e.g. `"C"`, `"Eb"`, `"F#"`).
    pub root: String,
    /// Studio Pro circle-of-fifths root index.
    pub root_fifths: i8,
    /// Chord tone intervals in semitones from the root (`0..12`).
    pub tones: Vec<u8>,
    /// Start position in quarter-note beats.
    pub start_beats: f64,
    /// Length in quarter-note beats.
    pub length_beats: f64,
}

fn mod12(n: i32) -> u8 {
    n.rem_euclid(12) as u8
}

/// Converts a Studio Pro circle-of-fifths index to a pitch class (`0..12`).
pub fn pc_of_fifths(fifths: i8) -> u8 {
    mod12(7 * i32::from(fifths))
}

/// Returns the enharmonic note spelling for a circle-of-fifths index.
pub fn fifths_name(fifths: i8) -> &'static str {
    match fifths {
        -7 => "Cb",
        -6 => "Gb",
        -5 => "Db",
        -4 => "Ab",
        -3 => "Eb",
        -2 => "Bb",
        -1 => "F",
        0 => "C",
        1 => "G",
        2 => "D",
        3 => "A",
        4 => "E",
        5 => "B",
        6 => "F#",
        7 => "C#",
        8 => "G#",
        9 => "D#",
        10 => "A#",
        11 => "E#",
        12 => "B#",
        _ => NOTE_NAMES[usize::from(pc_of_fifths(fifths))],
    }
}

/// Computes the circle-of-fifths index for a pitch class, spelled nearest to `key_fifths`.
pub fn fifths_of_pc(pc: u8, key_fifths: i8) -> i8 {
    let base = i32::from(mod12(7 * i32::from(pc)));
    let alt = base - 12;
    let key = i32::from(key_fifths);
    let d_base = (base - key).abs();
    let d_alt = (alt - key).abs();
    if d_alt < d_base {
        alt as i8
    } else {
        base as i8
    }
}

/// Formats a key signature name from circle-of-fifths and mode.
pub fn key_name(fifths: i8, mode: Mode) -> String {
    match mode {
        Mode::Minor => format!("{} minor", fifths_name(fifths.saturating_add(3))),
        Mode::Major => format!("{} major", fifths_name(fifths)),
    }
}

/// Builds a 12-bin duration-weighted pitch-class histogram from MIDI notes.
pub fn pitch_class_histogram(notes: &[PitchNote]) -> [f64; 12] {
    let mut hist = [0.0_f64; 12];
    for note in notes {
        let pc = usize::from(note.pitch % 12);
        let weight = if note.duration_beats.is_finite() {
            note.duration_beats.max(0.1)
        } else {
            0.1
        };
        hist[pc] += weight;
    }
    hist
}

fn pearson_correlation(hist: &[f64; 12], profile: &[f64; 12], root: usize) -> f64 {
    let mut xs = [0.0_f64; 12];
    for (i, slot) in xs.iter_mut().enumerate() {
        *slot = hist[(root + i) % 12];
    }
    let mx = xs.iter().sum::<f64>() / 12.0;
    let my = profile.iter().sum::<f64>() / 12.0;
    let mut num = 0.0_f64;
    let mut dx = 0.0_f64;
    let mut dy = 0.0_f64;
    for i in 0..12 {
        let vx = xs[i] - mx;
        let vy = profile[i] - my;
        num += vx * vy;
        dx += vx * vx;
        dy += vy * vy;
    }
    if dx > 0.0 && dy > 0.0 {
        num / (dx * dy).sqrt()
    } else {
        0.0
    }
}

/// Estimates the musical key from a 12-bin pitch-class histogram using the
/// Krumhansl-Schmuckler key-finding algorithm.
pub fn estimate_key_from_histogram(hist: &[f64; 12]) -> Option<KeyEstimate> {
    let total: f64 = hist.iter().sum();
    if !total.is_finite() || total <= 0.0 {
        return None;
    }

    let mut best: Option<(u8, Mode, f64)> = None;
    for root in 0_usize..12 {
        for (mode, profile) in [(Mode::Major, &KS_MAJOR), (Mode::Minor, &KS_MINOR)] {
            let corr = pearson_correlation(hist, profile, root);
            if best.is_none_or(|(_, _, prev)| corr > prev) {
                best = Some((root as u8, mode, corr));
            }
        }
    }

    let (root_pc, mode, corr) = best?;
    let rel_major_pc = match mode {
        Mode::Minor => (root_pc + 3) % 12,
        Mode::Major => root_pc,
    };
    let fifths = fifths_of_pc(rel_major_pc, 0);
    let confidence = (corr * 1000.0).round() / 1000.0;
    Some(KeyEstimate {
        key: key_name(fifths, mode),
        root_pc,
        fifths,
        mode,
        confidence,
    })
}

/// Estimates the musical key from MIDI notes using Krumhansl-Schmuckler profiles.
pub fn estimate_key(notes: &[PitchNote]) -> Option<KeyEstimate> {
    if notes.is_empty() {
        return None;
    }
    let hist = pitch_class_histogram(notes);
    estimate_key_from_histogram(&hist)
}

/// Decodes a Studio Pro `ChordEvent`'s `(root_fifths, intervals)` into `(name, root, tones)`.
pub fn decode_chord(root_fifths: i8, intervals: &str) -> (String, String, Vec<u8>) {
    let slots: Vec<&str> = intervals.split_whitespace().collect();
    let degree_form = !slots.contains(&"FF");
    let mut tones = Vec::new();
    let mut has_sixth = false;

    for (idx, &val) in slots.iter().enumerate() {
        if idx >= 12 {
            break;
        }
        if val == "FF" || (degree_form && val != "0" && !val.is_empty()) {
            tones.push(idx as u8);
        } else if idx == 9 && val == "6" {
            has_sixth = true;
        }
    }

    let suffix = if tones.as_slice() == [0, 4, 7] && has_sixth {
        "6".to_owned()
    } else if let Some((_, sfx)) = CHORD_TEMPLATES
        .iter()
        .find(|(tpl, _)| *tpl == tones.as_slice())
    {
        (*sfx).to_owned()
    } else {
        let joined: Vec<String> = tones.iter().map(u8::to_string).collect();
        format!("({})", joined.join(","))
    };

    let root = fifths_name(root_fifths).to_owned();
    let name = format!("{root}{suffix}");
    (name, root, tones)
}

fn attr_value(e: &BytesStart<'_>, target: &str) -> Option<String> {
    for attr in e.attributes().flatten() {
        if attr.key.as_ref() == target {
            return Some(attr.value.into_owned());
        }
    }
    None
}

/// Reads all `<ChordEvent>` items from `<ChordTrack>` inside `Song/song.xml`,
/// sorted in ascending order of `start_beats`.
pub fn read_chord_events(song_xml: &str) -> Result<Vec<ChordEvent>> {
    let body = song_xml.trim_start_matches('\u{FEFF}');
    let mut reader = Reader::from_str(body);
    let mut in_chord_track = false;
    let mut current_event: Option<(f64, f64)> = None;
    let mut events = Vec::new();

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let tag = e.name();
                if tag.as_ref() == "ChordTrack" {
                    in_chord_track = true;
                } else if in_chord_track && tag.as_ref() == "ChordEvent" {
                    let start = attr_value(&e, "start")
                        .and_then(|s| s.parse::<f64>().ok())
                        .unwrap_or(0.0);
                    let length = attr_value(&e, "length")
                        .and_then(|s| s.parse::<f64>().ok())
                        .unwrap_or(0.0);
                    current_event = Some((start, length));
                } else if in_chord_track
                    && let Some((start, length)) = current_event
                    && let Some(root_str) = attr_value(&e, "root")
                    && let Ok(root_fifths) = root_str.parse::<i8>()
                {
                    let intervals = attr_value(&e, "intervals").unwrap_or_default();
                    let (name, root, tones) = decode_chord(root_fifths, &intervals);
                    events.push(ChordEvent {
                        name,
                        root,
                        root_fifths,
                        tones,
                        start_beats: start,
                        length_beats: length,
                    });
                }
            }
            Ok(Event::Empty(e)) => {
                if in_chord_track
                    && let Some((start, length)) = current_event
                    && let Some(root_str) = attr_value(&e, "root")
                    && let Ok(root_fifths) = root_str.parse::<i8>()
                {
                    let intervals = attr_value(&e, "intervals").unwrap_or_default();
                    let (name, root, tones) = decode_chord(root_fifths, &intervals);
                    events.push(ChordEvent {
                        name,
                        root,
                        root_fifths,
                        tones,
                        start_beats: start,
                        length_beats: length,
                    });
                }
            }
            Ok(Event::End(e)) => {
                let tag = e.name();
                if tag.as_ref() == "ChordEvent" {
                    current_event = None;
                } else if tag.as_ref() == "ChordTrack" {
                    in_chord_track = false;
                }
            }
            Ok(Event::Eof) => break,
            Err(err) => {
                return Err(FspError::validation(format!(
                    "failed to parse ChordTrack in song.xml: {err}"
                ))
                .with_source(err));
            }
            _ => {}
        }
    }

    events.sort_by(|a, b| a.start_beats.total_cmp(&b.start_beats));
    Ok(events)
}

#[cfg(test)]
mod tests {
    use super::{Mode, PitchNote, estimate_key, read_chord_events};

    #[test]
    fn krumhansl_schmuckler_detects_c_major_and_a_minor() {
        // Strong C major cadence: C - F - G - C
        let c_major_notes = [
            (60, 2.0),
            (64, 1.5),
            (67, 2.0),
            (65, 1.0),
            (69, 1.0),
            (72, 2.0),
            (67, 1.5),
            (71, 1.0),
            (62, 1.0),
            (60, 2.0),
        ]
        .map(|(pitch, duration_beats)| PitchNote {
            pitch,
            duration_beats,
        });
        let est_c = estimate_key(&c_major_notes).unwrap();
        assert_eq!(est_c.key, "C major");
        assert_eq!(est_c.mode, Mode::Major);
        assert_eq!(est_c.root_pc, 0);
        assert!(est_c.confidence > 0.7);

        // Strong A minor cadence: Am - Dm - E7 - Am
        let a_minor_notes = [
            (57, 2.0),
            (60, 2.0),
            (64, 2.0),
            (62, 1.0),
            (65, 1.5),
            (69, 2.0),
            (64, 1.5),
            (68, 1.0),
            (59, 1.0),
            (57, 2.0),
        ]
        .map(|(pitch, duration_beats)| PitchNote {
            pitch,
            duration_beats,
        });
        let est_am = estimate_key(&a_minor_notes).unwrap();
        assert_eq!(est_am.key, "A minor");
        assert_eq!(est_am.mode, Mode::Minor);
        assert_eq!(est_am.root_pc, 9);
        assert!(est_am.confidence > 0.7);
    }

    #[test]
    fn reads_chord_track_in_ascending_beat_order() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<Song>
  <ChordTrack version="1" timeFormat="2" followEnabled="1">
    <ChordEvent start="4" timeFormat="2" length="4">
      <Attributes x:id="chord" root="3" intervals="FF 0 0 FF 0 0 0 FF 0 0 0 0" type="1"/>
    </ChordEvent>
    <ChordEvent start="0" timeFormat="2" length="4">
      <Attributes x:id="chord" root="0" intervals="FF 0 0 0 FF 0 0 FF 0 0 0 0" type="0"/>
    </ChordEvent>
  </ChordTrack>
</Song>"#;

        let chords = read_chord_events(xml).unwrap();
        assert_eq!(chords.len(), 2);
        assert_eq!(chords[0].name, "C");
        assert!((chords[0].start_beats - 0.0).abs() < 1e-6);
        assert_eq!(chords[1].name, "Am");
        assert!((chords[1].start_beats - 4.0).abs() < 1e-6);
    }
}
