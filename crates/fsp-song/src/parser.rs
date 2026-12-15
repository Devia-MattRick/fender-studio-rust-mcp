//! Offline `.song` discovery, history listing, and XML/UBJSON song parser.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use fsp_core::error::{FspError, Result};
use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use serde::{Deserialize, Serialize};

use crate::archive::SongArchive;
use crate::chords::{ChordEvent, read_chord_events};
use crate::ubjson::{UbValue, decode as decode_ubjson};

/// Entry returned by [`list_songs`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SongListing {
    /// Song title derived from filename or folder name.
    pub title: String,
    /// Full path to the `.song` file.
    pub path: PathBuf,
    /// Last modification time in milliseconds since UNIX epoch.
    pub modified_unix_ms: u64,
    /// Number of autosave snapshots in `History/`.
    pub autosaves: usize,
    /// `true` if the song only exists in `History/` (never manually saved).
    pub unsaved: bool,
}

/// Entry returned by [`song_history`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    /// Snapshot filename.
    pub name: String,
    /// Full path to the historical `.song` file.
    pub path: PathBuf,
    /// Last modification time in milliseconds since UNIX epoch.
    pub modified_unix_ms: u64,
}

/// A tempo map segment (`BPM = 60.0 / tempo`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TempoPoint {
    /// Position in quarter-note beats.
    pub at_beat: f64,
    /// Tempo in beats per minute (`60.0 / sec_per_beat`).
    pub bpm: f64,
    /// Whether this segment ramps smoothly (`curveType != 0`).
    pub ramp: bool,
}

/// A time signature map segment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimeSignaturePoint {
    /// Position in quarter-note beats.
    pub at_beat: i64,
    /// Numerator (e.g. `4`).
    pub numerator: u32,
    /// Denominator (e.g. `4`).
    pub denominator: u32,
    /// Formatted signature string (e.g. `"4/4"`).
    pub signature: String,
}

/// A marker from `MarkerTrack`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MarkerInfo {
    /// Marker name.
    pub name: String,
    /// Position in quarter-note beats.
    pub beat: f64,
    /// 1-based bar number.
    pub bar: u32,
    /// Position in seconds.
    pub seconds: f64,
}

/// An arranger section from `ArrangerTrack`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArrangerSection {
    /// Section name (e.g. `"Verse"`, `"Chorus"`).
    pub name: String,
    /// Start position in quarter-note beats.
    pub start_beat: f64,
    /// 1-based starting bar number.
    pub start_bar: u32,
    /// Length in quarter-note beats.
    pub length_beats: f64,
}

/// A MIDI note parsed from `Performances/*.musicx`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MidiNote {
    /// MIDI pitch (`0..=127`).
    pub pitch: u8,
    /// MIDI velocity (`0..=127`).
    pub velocity: u8,
    /// Song-relative start position in quarter-note beats.
    pub start_beats: f64,
    /// Duration in quarter-note beats.
    pub length_beats: f64,
}

/// A single MIDI CC / Pitch Bend point from `Performances/*.musicx`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct MidiCcPoint {
    /// Song-relative start position in quarter-note beats.
    pub start_beats: f64,
    /// Normalized `[0.0, 1.0]` controller value.
    pub value: f64,
}

/// A MIDI CC or Pitch Bend (`Control/128`) lane from `Performances/*.musicx`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MidiCcLane {
    /// Controller identity (e.g. `"Control/1"`, `"Control/128"`).
    pub identity: String,
    /// Human-readable title (e.g. `"Modulation"`, `"Pitch Bend"`).
    pub title: String,
    /// Controller points in the part window.
    pub points: Vec<MidiCcPoint>,
}

/// An event on an audio or instrument track.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrackEvent {
    /// XML event tag (e.g. `"AudioEvent"`, `"MusicPart"`).
    pub kind: String,
    /// Event display name.
    pub name: String,
    /// Start position in quarter-note beats.
    pub start_beats: f64,
    /// Duration in quarter-note beats.
    pub length_beats: f64,
    /// Media pool `clipID`, if linked.
    pub clip_id: Option<String>,
    /// Whether the event is muted.
    pub muted: bool,
    /// Parsed MIDI notes (populated when `detailed = true`).
    pub notes: Vec<MidiNote>,
    /// Parsed MIDI CC / Pitch Bend lanes (populated when `detailed = true`).
    pub controllers: Vec<MidiCcLane>,
}

/// Summary of a single track in `Song/song.xml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrackSummary {
    /// XML tag name (e.g. `"MediaTrack"`, `"AudioTrack"`, `"MusicTrack"`).
    pub kind: String,
    /// Track display name.
    pub name: String,
    /// Media type (`"Audio"`, `"Music"`, etc.).
    pub media_type: Option<String>,
    /// Stable track identifier (`trackID`).
    pub track_id: Option<String>,
    /// Linked mixer channel UID (`channelID`).
    pub channel_id: Option<String>,
    /// Total event count on the active layer.
    pub event_count: usize,
    /// Total MIDI note count across all events on the active layer.
    pub note_count: usize,
    /// Detailed event list (populated when `detailed = true`).
    pub events: Vec<TrackEvent>,
}

/// A plug-in insert slot on a mixer channel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InsertInfo {
    /// 0-based slot index within its rack.
    pub slot: usize,
    /// `true` if in `PostFaderInserts`.
    pub post_fader: bool,
    /// Plug-in display name.
    pub name: String,
    /// Plug-in category or sub-category.
    pub category: Option<String>,
    /// Whether the insert is bypassed.
    pub bypassed: bool,
    /// Archive path to the saved preset (e.g. `Presets/Inserts/...`).
    pub preset_path: Option<String>,
    /// VST3 / native `classID` GUID if present.
    pub class_id: Option<String>,
    /// Parsed JSON preset parameters if the preset is JSON-formatted.
    pub settings: Option<serde_json::Value>,
}

/// A send slot on a mixer channel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SendInfo {
    /// Send slot name (`Send01`, etc.).
    pub name: String,
    /// Friendly name of the destination bus/FX channel.
    pub target: Option<String>,
    /// Send level in dB (`20 * log10(level)`), or `None` when `-inf`.
    pub level_db: Option<f64>,
    /// `true` if pre-fader.
    pub prefader: bool,
    /// `true` if bypassed.
    pub bypassed: bool,
}

/// A mixer channel parsed from `Devices/audiomixer.xml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MixerChannelSummary {
    /// Stable channel UID (`uniqueID`).
    pub id: Option<String>,
    /// Parent `ChannelGroup` name (`AudioTrack`, `AudioSynth`, `AudioGroup`, etc.).
    pub group: String,
    /// Channel kind (`AudioTrack`, `AudioGroup`, `AudioOutput`, etc.).
    pub kind: String,
    /// Channel display label.
    pub label: String,
    /// Fader gain in dB (`20 * log10(gain)`), or `None` when `-inf`.
    pub volume_db: Option<f64>,
    /// Pan in `[-1.0, +1.0]` (`0.0` = center).
    pub pan: f64,
    /// Mute state.
    pub mute: bool,
    /// Solo state.
    pub solo: bool,
    /// Friendly name of output destination bus/output.
    pub output: Option<String>,
    /// Pre- and post-fader inserts.
    pub inserts: Vec<InsertInfo>,
    /// Auxiliary sends.
    pub sends: Vec<SendInfo>,
}

/// Parsed representation of a `.song` file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SongSummary {
    /// Source `.song` file path.
    pub file: PathBuf,
    /// Song title.
    pub title: String,
    /// Artist metadata if present.
    pub artist: Option<String>,
    /// DAW generator string if present.
    pub generator: Option<String>,
    /// Project sample rate in Hz.
    pub sample_rate: Option<u32>,
    /// Project bit depth.
    pub bit_depth: Option<u32>,
    /// Project length in seconds.
    pub length_seconds: Option<f64>,
    /// Tempo map segments.
    pub tempo: Vec<TempoPoint>,
    /// Time signature segments.
    pub time_signatures: Vec<TimeSignaturePoint>,
    /// Timeline markers.
    pub markers: Vec<MarkerInfo>,
    /// Arranger sections.
    pub sections: Vec<ArrangerSection>,
    /// Chord track events.
    pub chords: Vec<ChordEvent>,
    /// Audio and instrument tracks.
    pub tracks: Vec<TrackSummary>,
    /// Mixer channels.
    pub mixer: Vec<MixerChannelSummary>,
}

// ---- filesystem discovery ----------------------------------------------------

fn modified_ms(path: &Path) -> u64 {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_millis() as u64)
}

fn is_song_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("song"))
}

fn scan_song_folder(path: &Path, query_lower: Option<&str>, out: &mut Vec<SongListing>) {
    let folder_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_owned();

    let mut song_files: Vec<PathBuf> = fs::read_dir(path)
        .ok()
        .into_iter()
        .flatten()
        .filter_map(std::result::Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_file() && is_song_file(p))
        .collect();
    song_files.sort();

    let history_dir = path.join("History");
    let mut autosaves: Vec<PathBuf> = if history_dir.is_dir() {
        fs::read_dir(&history_dir)
            .ok()
            .into_iter()
            .flatten()
            .filter_map(std::result::Result::ok)
            .map(|e| e.path())
            .filter(|p| p.is_file() && is_song_file(p))
            .collect()
    } else {
        Vec::new()
    };
    autosaves.sort_by_key(|p| modified_ms(p));

    if song_files.is_empty() {
        if let Some(latest) = autosaves.last() {
            if let Some(q) = query_lower
                && !folder_name.to_lowercase().contains(q)
            {
                return;
            }
            out.push(SongListing {
                title: folder_name,
                modified_unix_ms: modified_ms(latest),
                path: latest.clone(),
                autosaves: autosaves.len(),
                unsaved: true,
            });
        }
        return;
    }

    for sf in song_files {
        let title = sf
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(&folder_name)
            .to_owned();
        if let Some(q) = query_lower
            && !title.to_lowercase().contains(q)
        {
            continue;
        }
        out.push(SongListing {
            title,
            modified_unix_ms: modified_ms(&sf),
            path: sf,
            autosaves: autosaves.len(),
            unsaved: false,
        });
    }
}

/// Scans `roots` for Studio Pro `.song` files (both root-level and inside song folders + `History/`),
/// optionally filtering by case-insensitive title substring `query`, returning newest-first up to `limit`.
pub fn list_songs(
    roots: &[PathBuf],
    query: Option<&str>,
    limit: usize,
) -> Result<Vec<SongListing>> {
    let query_lower = query.map(str::to_lowercase);
    let mut out = Vec::new();

    for root in roots {
        if !root.exists() {
            continue;
        }
        let entries = fs::read_dir(root).map_err(|err| {
            FspError::io(
                format!("failed to read song root directory '{}'", root.display()),
                err,
            )
        })?;

        for entry_res in entries {
            let Ok(entry) = entry_res else {
                continue;
            };
            let path = entry.path();
            if path.is_file() && is_song_file(&path) {
                let title = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or_default()
                    .to_owned();
                if let Some(q) = query_lower.as_deref()
                    && !title.to_lowercase().contains(q)
                {
                    continue;
                }
                out.push(SongListing {
                    title,
                    modified_unix_ms: modified_ms(&path),
                    path,
                    autosaves: 0,
                    unsaved: false,
                });
            } else if path.is_dir() {
                scan_song_folder(&path, query_lower.as_deref(), &mut out);
            }
        }
    }

    out.sort_by_key(|a| std::cmp::Reverse(a.modified_unix_ms));
    out.truncate(limit);
    Ok(out)
}

/// Lists historical autosave `.song` snapshots in the `History/` folder associated with `song_path`,
/// ordered oldest-to-newest.
pub fn song_history(song_path: &Path) -> Result<Vec<HistoryEntry>> {
    let parent = song_path.parent().ok_or_else(|| {
        FspError::validation(format!(
            "song path '{}' has no parent folder",
            song_path.display()
        ))
    })?;
    let song_folder = if parent
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("History"))
    {
        parent.parent().unwrap_or(parent)
    } else {
        parent
    };

    let history_dir = song_folder.join("History");
    if !history_dir.is_dir() {
        return Ok(Vec::new());
    }

    let entries = fs::read_dir(&history_dir).map_err(|err| {
        FspError::io(
            format!(
                "failed to read History directory '{}'",
                history_dir.display()
            ),
            err,
        )
    })?;

    let mut out = Vec::new();
    for entry_res in entries {
        let Ok(entry) = entry_res else {
            continue;
        };
        let path = entry.path();
        if path.is_file() && is_song_file(&path) {
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default()
                .to_owned();
            out.push(HistoryEntry {
                name,
                modified_unix_ms: modified_ms(&path),
                path,
            });
        }
    }

    out.sort_by_key(|e| e.modified_unix_ms);
    Ok(out)
}

// ---- lightweight XML DOM -----------------------------------------------------

#[derive(Debug, Clone)]
struct XmlNode {
    tag: String,
    attrs: HashMap<String, String>,
    children: Vec<XmlNode>,
}

impl XmlNode {
    fn attr(&self, key: &str) -> Option<&str> {
        self.attrs.get(key).map(String::as_str)
    }

    fn attr_f64(&self, key: &str, default: f64) -> f64 {
        self.attr(key)
            .and_then(|v| v.parse::<f64>().ok())
            .filter(|v| v.is_finite())
            .unwrap_or(default)
    }

    fn by_xid(&self, xid: &str) -> Option<&XmlNode> {
        self.children.iter().find(|c| c.attr("x:id") == Some(xid))
    }

    fn child_tag(&self, tag: &str) -> Option<&XmlNode> {
        self.children.iter().find(|c| c.tag == tag)
    }

    fn kids_tag<'a>(&'a self, tag: &'a str) -> impl Iterator<Item = &'a XmlNode> {
        self.children.iter().filter(move |c| c.tag == tag)
    }

    fn walk<'a>(&'a self, out: &mut Vec<&'a XmlNode>) {
        out.push(self);
        for c in &self.children {
            c.walk(out);
        }
    }
}

fn extract_attrs(e: &BytesStart<'_>) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for attr in e.attributes().flatten() {
        let key = attr.key.as_ref().to_owned();
        let val = attr
            .normalized_value(quick_xml::XmlVersion::Implicit1_0)
            .map_or_else(|_| attr.value.into_owned(), std::borrow::Cow::into_owned);
        map.insert(key, val);
    }
    map
}

fn parse_xml_dom(xml: &str) -> Result<XmlNode> {
    let body = xml.trim_start_matches('\u{FEFF}');
    let mut reader = Reader::from_str(body);
    let mut stack: Vec<XmlNode> = vec![XmlNode {
        tag: "__root__".to_owned(),
        attrs: HashMap::new(),
        children: Vec::new(),
    }];

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let tag = e.name().as_ref().to_owned();
                let attrs = extract_attrs(&e);
                stack.push(XmlNode {
                    tag,
                    attrs,
                    children: Vec::new(),
                });
            }
            Ok(Event::Empty(e)) => {
                let tag = e.name().as_ref().to_owned();
                let attrs = extract_attrs(&e);
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(XmlNode {
                        tag,
                        attrs,
                        children: Vec::new(),
                    });
                }
            }
            Ok(Event::End(_)) => {
                if stack.len() > 1
                    && let Some(node) = stack.pop()
                    && let Some(parent) = stack.last_mut()
                {
                    parent.children.push(node);
                }
            }
            Ok(Event::Eof) => break,
            Err(err) => {
                return Err(
                    FspError::validation(format!("xml parse error: {err}")).with_source(err)
                );
            }
            _ => {}
        }
    }

    stack
        .into_iter()
        .next()
        .ok_or_else(|| FspError::internal("xml parser stack unexpectedly empty"))
}

// ---- timeline math -----------------------------------------------------------

#[derive(Debug, Clone)]
struct Timeline {
    tempos: Vec<(f64, f64, bool)>,
    sigs: Vec<(f64, u32, u32)>,
}

impl Timeline {
    fn from_song_dom(song_root: &XmlNode) -> Self {
        let root_attr = song_root
            .children
            .first()
            .and_then(|s| s.by_xid("Root").or_else(|| s.child_tag("Attributes")))
            .or_else(|| song_root.by_xid("Root"))
            .or_else(|| song_root.child_tag("Attributes"));

        let ctx = root_attr.and_then(|r| r.by_xid("timeContext"));

        let mut tempos: Vec<(f64, f64, bool)> = ctx
            .and_then(|c| c.by_xid("tempoMap"))
            .map(|m| {
                m.kids_tag("TempoMapSegment")
                    .map(|s| {
                        let start = s.attr_f64("start", 0.0);
                        let sec_per_beat = s.attr_f64("tempo", 0.5);
                        let ramp = s.attr("curveType").is_some_and(|v| v != "0");
                        (
                            start,
                            if sec_per_beat > 0.0 {
                                sec_per_beat
                            } else {
                                0.5
                            },
                            ramp,
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        tempos.sort_by(|a, b| a.0.total_cmp(&b.0));
        if tempos.is_empty() {
            tempos.push((0.0, 0.5, false));
        }

        let mut sigs: Vec<(f64, u32, u32)> = ctx
            .and_then(|c| c.by_xid("timeSignatureMap"))
            .map(|m| {
                m.kids_tag("TimeSignatureMapSegment")
                    .map(|s| {
                        let start = s.attr_f64("start", 0.0);
                        let num = s
                            .attr("numerator")
                            .and_then(|v| v.parse::<u32>().ok())
                            .filter(|&v| v > 0)
                            .unwrap_or(4);
                        let den = s
                            .attr("denominator")
                            .and_then(|v| v.parse::<u32>().ok())
                            .filter(|&v| v > 0)
                            .unwrap_or(4);
                        (start, num, den)
                    })
                    .collect()
            })
            .unwrap_or_default();
        sigs.sort_by(|a, b| a.0.total_cmp(&b.0));
        if sigs.is_empty() {
            sigs.push((0.0, 4, 4));
        }

        Self { tempos, sigs }
    }

    fn beats_to_seconds(&self, beats: f64) -> f64 {
        let mut secs = 0.0;
        for (i, &(start, sec_per_beat, _)) in self.tempos.iter().enumerate() {
            let end = self.tempos.get(i + 1).map_or(f64::INFINITY, |next| next.0);
            if beats <= start {
                break;
            }
            secs += (beats.min(end) - start) * sec_per_beat;
        }
        round3(secs)
    }

    fn beats_to_bar(&self, beats: f64) -> u32 {
        let mut bar: i64 = 1;
        for (i, &(start, num, den)) in self.sigs.iter().enumerate() {
            let bar_len = (f64::from(num) * 4.0) / f64::from(den);
            let end = self.sigs.get(i + 1).map_or(f64::INFINITY, |next| next.0);
            if beats < end {
                let into = (beats - start).max(0.0);
                let whole = (into / bar_len + 1e-9).floor() as i64;
                return (bar + whole).max(1) as u32;
            }
            bar += ((end - start) / bar_len).round() as i64;
        }
        bar.max(1) as u32
    }

    fn tempo_points(&self) -> Vec<TempoPoint> {
        self.tempos
            .iter()
            .map(|&(at_beat, sec_per_beat, ramp)| TempoPoint {
                at_beat: round3(at_beat),
                bpm: ((60.0 / sec_per_beat) * 100.0).round() / 100.0,
                ramp,
            })
            .collect()
    }

    fn time_sig_points(&self) -> Vec<TimeSignaturePoint> {
        self.sigs
            .iter()
            .map(|&(at_beat, numerator, denominator)| TimeSignaturePoint {
                at_beat: at_beat.round() as i64,
                numerator,
                denominator,
                signature: format!("{numerator}/{denominator}"),
            })
            .collect()
    }
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

fn gain_to_db(gain: f64) -> Option<f64> {
    if gain > 0.0 && gain.is_finite() {
        Some(round2(20.0 * gain.log10()))
    } else {
        None
    }
}

// ---- media pool & performances ----------------------------------------------

#[derive(Debug, Clone)]
struct MediaClip {
    performance: Option<UbValue>,
}

fn read_media_pool(archive: &SongArchive) -> HashMap<String, MediaClip> {
    let mut clips = HashMap::new();
    let Ok(Some(xml)) = archive.text("Song/mediapool.xml") else {
        return clips;
    };
    let Ok(dom) = parse_xml_dom(&xml) else {
        return clips;
    };

    let mut nodes = Vec::new();
    dom.walk(&mut nodes);
    for node in nodes {
        let Some(media_id) = node.attr("mediaID") else {
            continue;
        };
        let performance = node
            .by_xid("dataPath")
            .and_then(|dp| dp.attr("url"))
            .and_then(|url| url.strip_prefix("media:///"))
            .and_then(|entry_name| archive.raw(entry_name))
            .and_then(|bytes| decode_ubjson(bytes).ok());

        clips.insert(media_id.to_owned(), MediaClip { performance });
    }
    clips
}

fn extract_performance_notes_and_ccs(
    perf: &UbValue,
    part_start: f64,
    part_length: f64,
    offset: f64,
) -> (Vec<MidiNote>, Vec<MidiCcLane>) {
    let mut notes = Vec::new();
    if let Some(events) = perf.get("events").and_then(UbValue::as_array) {
        for ev in events {
            let Some(pitch_raw) = ev.get("pitch").and_then(UbValue::as_i64) else {
                continue;
            };
            let ev_start = ev.get("start").and_then(UbValue::as_f64).unwrap_or(0.0);
            if ev_start < offset - 1e-6 || ev_start >= offset + part_length - 1e-6 {
                continue;
            }
            let ev_len = ev.get("length").and_then(UbValue::as_f64).unwrap_or(0.0);
            let vel_norm = ev.get("velocity").and_then(UbValue::as_f64).unwrap_or(0.8);
            notes.push(MidiNote {
                pitch: pitch_raw.clamp(0, 127) as u8,
                velocity: (vel_norm * 127.0).round().clamp(0.0, 127.0) as u8,
                start_beats: round3(part_start + ev_start - offset),
                length_beats: round3(ev_len),
            });
        }
    }

    let mut lanes = Vec::new();
    if let Some(envelopes) = perf.get("envelopes").and_then(UbValue::as_array) {
        for env in envelopes {
            let Some(identity) = env.get("identity").and_then(UbValue::as_str) else {
                continue;
            };
            let title = env
                .get("title")
                .and_then(UbValue::as_str)
                .unwrap_or(identity)
                .to_owned();
            let mut points = Vec::new();
            if let Some(cc_events) = env.get("events").and_then(UbValue::as_array) {
                for pt in cc_events {
                    let pt_start = pt.get("start").and_then(UbValue::as_f64).unwrap_or(0.0);
                    if pt_start < offset - 0.001 || pt_start > offset + part_length + 1e-6 {
                        continue;
                    }
                    let val = pt.get("value").and_then(UbValue::as_f64).unwrap_or(0.0);
                    points.push(MidiCcPoint {
                        start_beats: round3(part_start + pt_start - offset),
                        value: val.clamp(0.0, 1.0),
                    });
                }
            }
            lanes.push(MidiCcLane {
                identity: identity.to_owned(),
                title,
                points,
            });
        }
    }

    (notes, lanes)
}

// ---- mixer -------------------------------------------------------------------

fn read_insert_settings(archive: &SongArchive, preset_path: &str) -> Option<serde_json::Value> {
    let text = archive.text(preset_path).ok().flatten()?;
    let trimmed = text.trim_start_matches('\u{FEFF}').trim_start();
    if trimmed.starts_with('{') {
        serde_json::from_str::<serde_json::Value>(trimmed).ok()
    } else {
        None
    }
}

fn read_inserts_rack(
    rack: Option<&XmlNode>,
    post_fader: bool,
    archive: &SongArchive,
) -> Vec<InsertInfo> {
    let Some(rack) = rack else {
        return Vec::new();
    };
    rack.kids_tag("Attributes")
        .filter(|slot| slot.attr("x:id").is_none())
        .enumerate()
        .map(|(idx, slot)| {
            let class_info = slot.by_xid("ghostData").and_then(|g| g.by_xid("classInfo"));
            let name = slot
                .by_xid("deviceData")
                .and_then(|d| d.attr("name"))
                .or_else(|| class_info.and_then(|c| c.attr("name")))
                .or_else(|| slot.attr("name"))
                .unwrap_or_default()
                .to_owned();
            let category = class_info
                .and_then(|c| c.attr("subCategory").or_else(|| c.attr("category")))
                .map(str::to_owned);
            let class_id = class_info
                .and_then(|c| c.attr("classID"))
                .map(str::to_owned);
            let preset_path = slot
                .by_xid("presetPath")
                .and_then(|p| p.attr("text"))
                .map(str::to_owned);
            let settings = preset_path
                .as_deref()
                .and_then(|p| read_insert_settings(archive, p));

            InsertInfo {
                slot: idx,
                post_fader,
                name,
                category,
                bypassed: slot.attr("bypass") == Some("1"),
                preset_path,
                class_id,
                settings,
            }
        })
        .collect()
}

fn read_sends(ch: &XmlNode) -> Vec<SendInfo> {
    let Some(sends_node) = ch.by_xid("Sends") else {
        return Vec::new();
    };
    sends_node
        .kids_tag("Attributes")
        .filter(|s| s.attr("x:id").is_none())
        .map(|s| {
            let conn = s.child_tag("Connection");
            let level = s.attr_f64("level", 0.0);
            SendInfo {
                name: s.attr("name").unwrap_or_default().to_owned(),
                target: conn.and_then(|c| c.attr("friendlyName")).map(str::to_owned),
                level_db: gain_to_db(level),
                prefader: s.attr("prefader") == Some("1"),
                bypassed: s.attr("bypass") == Some("1"),
            }
        })
        .collect()
}

fn read_mixer(archive: &SongArchive) -> Result<Vec<MixerChannelSummary>> {
    let Some(xml) = archive.text("Devices/audiomixer.xml")? else {
        return Ok(Vec::new());
    };
    let dom = parse_xml_dom(&xml)?;
    let mut nodes = Vec::new();
    dom.walk(&mut nodes);

    let mut channels = Vec::new();
    for group in nodes.into_iter().filter(|n| n.tag == "ChannelGroup") {
        let group_name = group.attr("name").unwrap_or_default().to_owned();
        for ch in &group.children {
            if !ch.tag.ends_with("Channel") {
                continue;
            }
            let kind = ch.tag.trim_end_matches("Channel").to_owned();
            let label = ch
                .attr("label")
                .or_else(|| ch.attr("name"))
                .unwrap_or_default()
                .to_owned();
            let id = ch
                .by_xid("uniqueID")
                .and_then(|u| u.attr("uid"))
                .map(str::to_owned);
            let gain = ch.attr_f64("gain", 1.0);
            let pan_raw = ch.attr_f64("pan", 0.5);
            let pan = round2((pan_raw - 0.5) * 2.0);
            let output = ch
                .by_xid("destination")
                .and_then(|d| d.attr("friendlyName"))
                .map(str::to_owned);

            let mut inserts = read_inserts_rack(ch.by_xid("Inserts"), false, archive);
            inserts.extend(read_inserts_rack(
                ch.by_xid("PostFaderInserts"),
                true,
                archive,
            ));

            channels.push(MixerChannelSummary {
                id,
                group: group_name.clone(),
                kind,
                label,
                volume_db: gain_to_db(gain),
                pan,
                mute: ch.attr("mute") == Some("1"),
                solo: ch.attr("solo") == Some("1"),
                output,
                inserts,
                sends: read_sends(ch),
            });
        }
    }
    Ok(channels)
}

// ---- tracks ------------------------------------------------------------------

fn is_event_tag(tag: &str) -> bool {
    tag.ends_with("Event") || matches!(tag, "MusicPart" | "AudioPart" | "Part")
}

fn collect_track_events(tr: &XmlNode) -> Vec<&XmlNode> {
    if let Some(layers) = tr.by_xid("Layers") {
        let active_id = tr
            .attr("activeLayer")
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(0);
        let chosen = layers
            .children
            .iter()
            .enumerate()
            .find(|(idx, layer)| {
                layer
                    .attr("id")
                    .and_then(|v| v.parse::<usize>().ok())
                    .unwrap_or(*idx)
                    == active_id
            })
            .or_else(|| layers.children.first().map(|l| (0, l)));
        if let Some((_, layer)) = chosen
            && let Some(events) = layer.by_xid("Events")
        {
            return events.children.iter().collect();
        }
        return Vec::new();
    }

    let mut out = Vec::new();
    for child in &tr.children {
        if is_event_tag(&child.tag) {
            out.push(child);
        } else if child.tag == "List" {
            for item in &child.children {
                if is_event_tag(&item.tag) {
                    out.push(item);
                }
            }
        }
    }
    out
}

/// Parses a `.song` file from disk into a structured [`SongSummary`].
pub fn read_song(song_path: &Path, detailed: bool) -> Result<SongSummary> {
    let archive = SongArchive::open(song_path)?;
    read_song_from_archive(&archive, song_path, detailed)
}

fn read_metainfo(archive: &SongArchive) -> Result<HashMap<String, String>> {
    let mut meta = HashMap::new();
    if let Some(meta_xml) = archive.text("metainfo.xml")?
        && let Ok(meta_dom) = parse_xml_dom(&meta_xml)
    {
        let mut nodes = Vec::new();
        meta_dom.walk(&mut nodes);
        for n in nodes {
            if n.tag == "Attribute"
                && let (Some(id), Some(val)) = (n.attr("id"), n.attr("value"))
            {
                meta.insert(id.to_owned(), val.to_owned());
            }
        }
    }
    Ok(meta)
}

fn parse_tracks_and_markers(
    tracks_node: &XmlNode,
    timeline: &Timeline,
    media: &HashMap<String, MediaClip>,
    detailed: bool,
) -> (Vec<MarkerInfo>, Vec<ArrangerSection>, Vec<TrackSummary>) {
    let mut markers = Vec::new();
    let mut sections = Vec::new();
    let mut tracks = Vec::new();

    for tr in &tracks_node.children {
        match tr.tag.as_str() {
            "MarkerTrack" => {
                for ev in collect_track_events(tr) {
                    let beat = ev.attr_f64("start", 0.0);
                    markers.push(MarkerInfo {
                        name: ev.attr("name").unwrap_or_default().to_owned(),
                        beat: round3(beat),
                        bar: timeline.beats_to_bar(beat),
                        seconds: timeline.beats_to_seconds(beat),
                    });
                }
            }
            "ArrangerTrack" => {
                for ev in collect_track_events(tr) {
                    let start = ev.attr_f64("start", 0.0);
                    let length = ev.attr_f64("length", 0.0);
                    sections.push(ArrangerSection {
                        name: ev.attr("name").unwrap_or_default().to_owned(),
                        start_beat: round3(start),
                        start_bar: timeline.beats_to_bar(start),
                        length_beats: round3(length),
                    });
                }
            }
            "ChordTrack" => {}
            _ => {
                let raw_events = collect_track_events(tr);
                let mut parsed_events = Vec::new();
                let mut total_notes = 0_usize;

                for ev in &raw_events {
                    let start = ev.attr_f64("start", 0.0);
                    let length = ev.attr_f64("length", 0.0);
                    let offset = ev.attr_f64("offset", 0.0);
                    let clip_id = ev.attr("clipID").map(str::to_owned);

                    let (notes, controllers) = clip_id
                        .as_deref()
                        .and_then(|cid| media.get(cid))
                        .and_then(|clip| clip.performance.as_ref())
                        .map(|perf| extract_performance_notes_and_ccs(perf, start, length, offset))
                        .unwrap_or_default();

                    total_notes += notes.len();
                    if detailed {
                        parsed_events.push(TrackEvent {
                            kind: ev.tag.clone(),
                            name: ev.attr("name").unwrap_or_default().to_owned(),
                            start_beats: round3(start),
                            length_beats: round3(length),
                            clip_id,
                            muted: ev.attr("mute") == Some("1"),
                            notes,
                            controllers,
                        });
                    }
                }

                tracks.push(TrackSummary {
                    kind: tr.tag.clone(),
                    name: tr.attr("name").unwrap_or_default().to_owned(),
                    media_type: tr.attr("mediaType").map(str::to_owned),
                    track_id: tr.attr("trackID").map(str::to_owned),
                    channel_id: tr
                        .by_xid("channelID")
                        .and_then(|c| c.attr("uid"))
                        .map(str::to_owned),
                    event_count: raw_events.len(),
                    note_count: total_notes,
                    events: parsed_events,
                });
            }
        }
    }

    (markers, sections, tracks)
}

/// Parses an already-opened [`SongArchive`] into a structured [`SongSummary`].
pub fn read_song_from_archive(
    archive: &SongArchive,
    song_path: &Path,
    detailed: bool,
) -> Result<SongSummary> {
    let song_xml = archive.text("Song/song.xml")?.ok_or_else(|| {
        FspError::not_found(format!(
            "'{}' does not contain Song/song.xml",
            song_path.display()
        ))
    })?;

    let song_dom = parse_xml_dom(&song_xml)?;
    let timeline = Timeline::from_song_dom(&song_dom);
    let media = read_media_pool(archive);
    let chords = read_chord_events(&song_xml)?;
    let mixer = read_mixer(archive)?;
    let meta = read_metainfo(archive)?;

    let root_attr = song_dom
        .children
        .first()
        .and_then(|s| s.by_xid("Root").or_else(|| s.child_tag("Attributes")))
        .or_else(|| song_dom.by_xid("Root"))
        .or_else(|| song_dom.child_tag("Attributes"));

    let (markers, sections, tracks) = root_attr
        .and_then(|r| r.by_xid("Tracks"))
        .map(|tn| parse_tracks_and_markers(tn, &timeline, &media, detailed))
        .unwrap_or_default();

    let default_title = song_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Untitled")
        .to_owned();
    let title = meta
        .get("Document:Title")
        .filter(|s| !s.is_empty())
        .cloned()
        .unwrap_or(default_title);

    let length_seconds = meta
        .get("Media:Length")
        .and_then(|v| v.parse::<f64>().ok())
        .or_else(|| root_attr.and_then(|r| r.attr("length").and_then(|v| v.parse::<f64>().ok())));

    tracing::debug!(
        title = %title,
        tracks = tracks.len(),
        mixer_channels = mixer.len(),
        detailed,
        "parsed song archive"
    );

    Ok(SongSummary {
        file: song_path.to_path_buf(),
        title,
        artist: meta.get("Media:Artist").cloned(),
        generator: meta.get("Document:Generator").cloned(),
        sample_rate: meta
            .get("Media:SampleRate")
            .and_then(|v| v.parse::<u32>().ok()),
        bit_depth: meta
            .get("Media:BitDepth")
            .and_then(|v| v.parse::<u32>().ok()),
        length_seconds,
        tempo: timeline.tempo_points(),
        time_signatures: timeline.time_sig_points(),
        markers,
        sections,
        chords,
        tracks,
        mixer,
    })
}

#[cfg(test)]
mod tests {
    use std::fs;

    use zip::CompressionMethod;

    use super::{list_songs, read_song, song_history};
    use crate::archive::{SongArchive, WriteMode};
    use crate::ubjson::{UbValue, encode as encode_ubjson};

    fn make_synthetic_perf() -> Vec<u8> {
        let perf = UbValue::Object(vec![
            ("timeFormat".to_owned(), UbValue::Int(2)),
            (
                "events".to_owned(),
                UbValue::Array(vec![
                    UbValue::Object(vec![
                        ("pitch".to_owned(), UbValue::Int(60)),
                        ("start".to_owned(), UbValue::Float(0.0)),
                        ("length".to_owned(), UbValue::Float(2.0)),
                        ("velocity".to_owned(), UbValue::Float(0.8)),
                    ]),
                    UbValue::Object(vec![
                        ("pitch".to_owned(), UbValue::Int(64)),
                        ("start".to_owned(), UbValue::Float(2.0)),
                        ("length".to_owned(), UbValue::Float(2.0)),
                        ("velocity".to_owned(), UbValue::Float(0.9)),
                    ]),
                ]),
            ),
            (
                "envelopes".to_owned(),
                UbValue::Array(vec![UbValue::Object(vec![
                    (
                        "identity".to_owned(),
                        UbValue::String("Control/1".to_owned()),
                    ),
                    ("title".to_owned(), UbValue::String("Modulation".to_owned())),
                    (
                        "events".to_owned(),
                        UbValue::Array(vec![UbValue::Object(vec![
                            ("start".to_owned(), UbValue::Float(1.0)),
                            ("value".to_owned(), UbValue::Float(0.5)),
                        ])]),
                    ),
                ])]),
            ),
        ]);
        encode_ubjson(&perf, &["start", "length", "velocity", "value"])
    }

    fn make_synthetic_song(tempo_sec_per_beat: f64, track_name: &str, gain: f64) -> SongArchive {
        let mut archive = SongArchive::default();

        let metainfo = r#"<?xml version="1.0" encoding="UTF-8"?>
<MetaInformation>
  <Attribute id="Document:Title" value="Synthetic Song"/>
  <Attribute id="Media:SampleRate" value="48000"/>
  <Attribute id="Media:BitDepth" value="24"/>
</MetaInformation>"#;

        let song_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<Song>
  <Attributes x:id="Root" length="60.0">
    <Attributes x:id="timeContext">
      <List x:id="tempoMap">
        <TempoMapSegment start="0" tempo="{tempo_sec_per_beat}" curveType="0"/>
      </List>
      <List x:id="timeSignatureMap">
        <TimeSignatureMapSegment start="0" numerator="4" denominator="4"/>
      </List>
    </Attributes>
    <List x:id="Tracks">
      <MarkerTrack name="Markers">
        <MarkerEvent name="Intro" start="0" length="0"/>
        <MarkerEvent name="Chorus" start="16" length="0"/>
      </MarkerTrack>
      <ArrangerTrack name="Arranger">
        <ArrangerEvent name="Verse" start="0" length="16"/>
      </ArrangerTrack>
      <MediaTrack name="{track_name}" mediaType="Music" trackID="trk-1" activeLayer="0">
        <UID x:id="channelID" uid="{{1111}}"/>
        <List x:id="Layers">
          <Layer id="0" layerName="Main">
            <List x:id="Events">
              <MusicPart name="Lead Part" start="0" length="8" clipID="clip-1"/>
            </List>
          </Layer>
        </List>
      </MediaTrack>
    </List>
  </Attributes>
</Song>"#
        );

        let mediapool = r#"<?xml version="1.0" encoding="UTF-8"?>
<MediaPool>
  <MusicClip mediaID="clip-1">
    <Url x:id="dataPath" url="media:///Performances/Lead/Part1.musicx"/>
  </MusicClip>
</MediaPool>"#;

        let mixer_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<AudioMixer>
  <ChannelGroup name="AudioSynth">
    <AudioSynthChannel label="{track_name}" gain="{gain}" pan="0.75" mute="0" solo="0">
      <UID x:id="uniqueID" uid="{{1111}}"/>
      <Connection x:id="destination" objectID="{{9999}}/Input" friendlyName="Main"/>
      <Attributes x:id="Inserts">
        <Attributes name="FX01" bypass="0">
          <Attributes x:id="deviceData" name="Pro EQ"/>
          <String x:id="presetPath" text="Presets/Inserts/ProEQ.json"/>
        </Attributes>
      </Attributes>
      <Attributes x:id="Sends">
        <Attributes name="Send01" bypass="0" prefader="0" level="0.5" pan="0.5">
          <Connection x:id="destination" objectID="{{3333}}/Input" friendlyName="Reverb"/>
        </Attributes>
      </Attributes>
    </AudioSynthChannel>
  </ChannelGroup>
</AudioMixer>"#
        );

        archive.upsert_entry(
            "metainfo.xml",
            metainfo.as_bytes().to_vec(),
            CompressionMethod::Deflated,
        );
        archive.upsert_entry(
            "Song/song.xml",
            song_xml.as_bytes().to_vec(),
            CompressionMethod::Deflated,
        );
        archive.upsert_entry(
            "Song/mediapool.xml",
            mediapool.as_bytes().to_vec(),
            CompressionMethod::Deflated,
        );
        archive.upsert_entry(
            "Devices/audiomixer.xml",
            mixer_xml.as_bytes().to_vec(),
            CompressionMethod::Deflated,
        );
        archive.upsert_entry(
            "Performances/Lead/Part1.musicx",
            make_synthetic_perf(),
            CompressionMethod::Stored,
        );
        archive.upsert_entry(
            "Presets/Inserts/ProEQ.json",
            br#"{"parameters":{"gain":3.5}}"#.to_vec(),
            CompressionMethod::Deflated,
        );
        archive
    }

    #[test]
    fn reads_synthetic_song_with_tempo_mixer_notes_and_ccs() {
        let dir = tempfile::tempdir().unwrap();
        let song_path = dir.path().join("Synthetic.song");
        make_synthetic_song(0.5, "Lead Synth", 0.5)
            .write_to(&song_path, WriteMode::CreateNew)
            .unwrap();

        let summary = read_song(&song_path, true).unwrap();
        assert_eq!(summary.title, "Synthetic Song");
        assert_eq!(summary.sample_rate, Some(48000));
        assert!((summary.tempo[0].bpm - 120.0).abs() < 1e-6);
        assert_eq!(summary.time_signatures[0].signature, "4/4");
        assert_eq!(summary.markers.len(), 2);
        assert_eq!(summary.markers[1].bar, 5);
        assert_eq!(summary.sections.len(), 1);
        assert_eq!(summary.tracks.len(), 1);
        assert_eq!(summary.tracks[0].note_count, 2);
        assert_eq!(summary.tracks[0].events[0].notes.len(), 2);
        assert_eq!(summary.tracks[0].events[0].notes[0].pitch, 60);
        assert_eq!(summary.tracks[0].events[0].controllers.len(), 1);
        assert_eq!(
            summary.tracks[0].events[0].controllers[0].identity,
            "Control/1"
        );

        assert_eq!(summary.mixer.len(), 1);
        let ch = &summary.mixer[0];
        assert!((ch.volume_db.unwrap() - (-6.02)).abs() < 0.05);
        assert!((ch.pan - 0.5).abs() < 1e-6);
        assert_eq!(ch.inserts.len(), 1);
        assert_eq!(ch.inserts[0].name, "Pro EQ");
        assert!(ch.inserts[0].settings.is_some());
        assert_eq!(ch.sends.len(), 1);
        assert_eq!(ch.sends[0].target.as_deref(), Some("Reverb"));
    }

    #[test]
    fn lists_songs_and_history_snapshots() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("MyTrack");
        let history = folder.join("History");
        fs::create_dir_all(&history).unwrap();

        let main_song = folder.join("MyTrack.song");
        make_synthetic_song(0.5, "Lead", 1.0)
            .write_to(&main_song, WriteMode::CreateNew)
            .unwrap();
        let hist_song = history.join("MyTrack.autosave.song");
        make_synthetic_song(0.5, "Lead", 1.0)
            .write_to(&hist_song, WriteMode::CreateNew)
            .unwrap();

        let found = list_songs(&[dir.path().to_path_buf()], Some("mytrack"), 10).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].title, "MyTrack");
        assert_eq!(found[0].autosaves, 1);

        let hist = song_history(&main_song).unwrap();
        assert_eq!(hist.len(), 1);
        assert_eq!(hist[0].name, "MyTrack.autosave.song");
    }
}
