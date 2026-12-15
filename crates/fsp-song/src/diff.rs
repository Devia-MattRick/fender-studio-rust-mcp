//! Structural diff between two `.song` saves.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use fsp_core::error::Result;
use serde::{Deserialize, Serialize};

use crate::parser::{
    InsertInfo, MixerChannelSummary, SongSummary, TempoPoint, TimeSignaturePoint, TrackSummary,
    read_song,
};

/// Before/after pair for a changed field.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ValueChange<T> {
    /// Value in the older song.
    pub from: T,
    /// Value in the newer song.
    pub to: T,
}

/// Rename event for a track or mixer channel matched by stable ID.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenameChange {
    /// Stable track or channel identifier.
    pub id: String,
    /// Previous name.
    pub from: String,
    /// New name.
    pub to: String,
}

/// Structured change on a single mixer channel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum MixerChannelDiff {
    /// Channel added in the newer song.
    Added {
        /// Channel display label.
        label: String,
        /// Channel kind (`AudioTrack`, `AudioGroup`, etc.).
        kind: String,
    },
    /// Channel removed from the older song.
    Removed {
        /// Channel display label.
        label: String,
    },
    /// Channel renamed (same `uniqueID`).
    Renamed {
        /// Channel `uniqueID`.
        id: String,
        /// Previous label.
        from: String,
        /// New label.
        to: String,
    },
    /// Channel parameter changed (`volume_db`, `pan`, `mute`, `solo`, `output`).
    Modified {
        /// Channel display label.
        label: String,
        /// Volume change in dB.
        volume_db: Option<ValueChange<Option<f64>>>,
        /// Pan change in `[-1.0, +1.0]`.
        pan: Option<ValueChange<f64>>,
        /// Mute toggle change.
        mute: Option<ValueChange<bool>>,
        /// Solo toggle change.
        solo: Option<ValueChange<bool>>,
        /// Output bus routing change.
        output: Option<ValueChange<Option<String>>>,
    },
}

/// Structured change on a channel's insert rack.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum InsertDiff {
    /// Plug-in added to a slot.
    Added {
        /// Channel label.
        channel: String,
        /// 0-based slot index.
        slot: usize,
        /// Whether in post-fader rack.
        post_fader: bool,
        /// Plug-in name.
        plugin: String,
    },
    /// Plug-in removed from a slot.
    Removed {
        /// Channel label.
        channel: String,
        /// 0-based slot index.
        slot: usize,
        /// Whether in post-fader rack.
        post_fader: bool,
        /// Plug-in name.
        plugin: String,
    },
    /// Plug-in replaced in the same slot.
    Replaced {
        /// Channel label.
        channel: String,
        /// 0-based slot index.
        slot: usize,
        /// Whether in post-fader rack.
        post_fader: bool,
        /// Previous plug-in name.
        from: String,
        /// New plug-in name.
        to: String,
    },
    /// Plug-in bypass state changed.
    BypassChanged {
        /// Channel label.
        channel: String,
        /// 0-based slot index.
        slot: usize,
        /// Whether in post-fader rack.
        post_fader: bool,
        /// Plug-in name.
        plugin: String,
        /// Previous bypass state.
        from: bool,
        /// New bypass state.
        to: bool,
    },
}

/// Complete structured diff between an older and newer `.song`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct SongDiff {
    /// Tempo map change, if any.
    pub tempo_changed: Option<ValueChange<Vec<TempoPoint>>>,
    /// Time signature map change, if any.
    pub time_signatures_changed: Option<ValueChange<Vec<TimeSignaturePoint>>>,
    /// Names of tracks added in the newer song.
    pub tracks_added: Vec<String>,
    /// Names of tracks removed from the older song.
    pub tracks_removed: Vec<String>,
    /// Tracks renamed (matched by `track_id`).
    pub tracks_renamed: Vec<RenameChange>,
    /// Mixer channel additions, removals, renames, and parameter changes.
    pub mixer_changes: Vec<MixerChannelDiff>,
    /// Insert rack additions, removals, replacements, and bypass changes.
    pub insert_changes: Vec<InsertDiff>,
}

impl SongDiff {
    /// Returns `true` if no structural differences were detected.
    pub fn is_empty(&self) -> bool {
        self.tempo_changed.is_none()
            && self.time_signatures_changed.is_none()
            && self.tracks_added.is_empty()
            && self.tracks_removed.is_empty()
            && self.tracks_renamed.is_empty()
            && self.mixer_changes.is_empty()
            && self.insert_changes.is_empty()
    }
}

fn track_key(tr: &TrackSummary, idx: usize) -> String {
    tr.track_id
        .clone()
        .unwrap_or_else(|| format!("{}#{idx}", tr.name))
}

fn channel_key(ch: &MixerChannelSummary, idx: usize) -> String {
    ch.id
        .clone()
        .unwrap_or_else(|| format!("{}#{idx}", ch.label))
}

fn diff_inserts(
    channel_label: &str,
    older: &[InsertInfo],
    newer: &[InsertInfo],
    out: &mut Vec<InsertDiff>,
) {
    let mut keys: BTreeSet<(bool, usize)> = BTreeSet::new();
    for ins in older {
        keys.insert((ins.post_fader, ins.slot));
    }
    for ins in newer {
        keys.insert((ins.post_fader, ins.slot));
    }

    for (post_fader, slot) in keys {
        let i1 = older
            .iter()
            .find(|i| i.post_fader == post_fader && i.slot == slot);
        let i2 = newer
            .iter()
            .find(|i| i.post_fader == post_fader && i.slot == slot);

        match (i1, i2) {
            (None, Some(n)) => out.push(InsertDiff::Added {
                channel: channel_label.to_owned(),
                slot,
                post_fader,
                plugin: n.name.clone(),
            }),
            (Some(o), None) => out.push(InsertDiff::Removed {
                channel: channel_label.to_owned(),
                slot,
                post_fader,
                plugin: o.name.clone(),
            }),
            (Some(o), Some(n)) => {
                if o.name != n.name {
                    out.push(InsertDiff::Replaced {
                        channel: channel_label.to_owned(),
                        slot,
                        post_fader,
                        from: o.name.clone(),
                        to: n.name.clone(),
                    });
                } else if o.bypassed != n.bypassed {
                    out.push(InsertDiff::BypassChanged {
                        channel: channel_label.to_owned(),
                        slot,
                        post_fader,
                        plugin: n.name.clone(),
                        from: o.bypassed,
                        to: n.bypassed,
                    });
                }
            }
            (None, None) => {}
        }
    }
}

fn diff_tracks(older: &[TrackSummary], newer: &[TrackSummary], diff: &mut SongDiff) {
    let old_tracks: HashMap<String, &TrackSummary> = older
        .iter()
        .enumerate()
        .map(|(i, t)| (track_key(t, i), t))
        .collect();
    let new_tracks: HashMap<String, &TrackSummary> = newer
        .iter()
        .enumerate()
        .map(|(i, t)| (track_key(t, i), t))
        .collect();

    for (i, t) in newer.iter().enumerate() {
        let key = track_key(t, i);
        match old_tracks.get(&key) {
            None => diff.tracks_added.push(t.name.clone()),
            Some(prev) if prev.name != t.name => diff.tracks_renamed.push(RenameChange {
                id: key,
                from: prev.name.clone(),
                to: t.name.clone(),
            }),
            Some(_) => {}
        }
    }
    for (i, t) in older.iter().enumerate() {
        let key = track_key(t, i);
        if !new_tracks.contains_key(&key) {
            diff.tracks_removed.push(t.name.clone());
        }
    }
}

fn diff_mixer(older: &[MixerChannelSummary], newer: &[MixerChannelSummary], diff: &mut SongDiff) {
    let old_channels: HashMap<String, &MixerChannelSummary> = older
        .iter()
        .enumerate()
        .map(|(i, c)| (channel_key(c, i), c))
        .collect();
    let new_channels: HashMap<String, &MixerChannelSummary> = newer
        .iter()
        .enumerate()
        .map(|(i, c)| (channel_key(c, i), c))
        .collect();

    for (i, c) in newer.iter().enumerate() {
        let key = channel_key(c, i);
        match old_channels.get(&key) {
            None => diff.mixer_changes.push(MixerChannelDiff::Added {
                label: c.label.clone(),
                kind: c.kind.clone(),
            }),
            Some(prev) => {
                if prev.label != c.label {
                    diff.mixer_changes.push(MixerChannelDiff::Renamed {
                        id: key,
                        from: prev.label.clone(),
                        to: c.label.clone(),
                    });
                }
                let vol_chg = (prev.volume_db != c.volume_db).then_some(ValueChange {
                    from: prev.volume_db,
                    to: c.volume_db,
                });
                let pan_chg = ((prev.pan - c.pan).abs() > 1e-6).then_some(ValueChange {
                    from: prev.pan,
                    to: c.pan,
                });
                let mute_chg = (prev.mute != c.mute).then_some(ValueChange {
                    from: prev.mute,
                    to: c.mute,
                });
                let solo_chg = (prev.solo != c.solo).then_some(ValueChange {
                    from: prev.solo,
                    to: c.solo,
                });
                let out_chg = (prev.output != c.output).then_some(ValueChange {
                    from: prev.output.clone(),
                    to: c.output.clone(),
                });

                if vol_chg.is_some()
                    || pan_chg.is_some()
                    || mute_chg.is_some()
                    || solo_chg.is_some()
                    || out_chg.is_some()
                {
                    diff.mixer_changes.push(MixerChannelDiff::Modified {
                        label: c.label.clone(),
                        volume_db: vol_chg,
                        pan: pan_chg,
                        mute: mute_chg,
                        solo: solo_chg,
                        output: out_chg,
                    });
                }

                diff_inserts(
                    &c.label,
                    &prev.inserts,
                    &c.inserts,
                    &mut diff.insert_changes,
                );
            }
        }
    }

    for (i, c) in older.iter().enumerate() {
        let key = channel_key(c, i);
        if !new_channels.contains_key(&key) {
            diff.mixer_changes.push(MixerChannelDiff::Removed {
                label: c.label.clone(),
            });
        }
    }
}

/// Computes a structured [`SongDiff`] between two already-parsed [`SongSummary`] values.
pub fn diff_parsed_songs(older: &SongSummary, newer: &SongSummary) -> SongDiff {
    let mut diff = SongDiff::default();

    if older.tempo != newer.tempo {
        diff.tempo_changed = Some(ValueChange {
            from: older.tempo.clone(),
            to: newer.tempo.clone(),
        });
    }
    if older.time_signatures != newer.time_signatures {
        diff.time_signatures_changed = Some(ValueChange {
            from: older.time_signatures.clone(),
            to: newer.time_signatures.clone(),
        });
    }

    diff_tracks(&older.tracks, &newer.tracks, &mut diff);
    diff_mixer(&older.mixer, &newer.mixer, &mut diff);
    diff
}

/// Loads two `.song` archives from disk and computes their structural [`SongDiff`].
pub fn diff_songs(older_path: &Path, newer_path: &Path) -> Result<SongDiff> {
    let older = read_song(older_path, true)?;
    let newer = read_song(newer_path, true)?;
    Ok(diff_parsed_songs(&older, &newer))
}

#[cfg(test)]
mod tests {
    use zip::CompressionMethod;

    use super::{InsertDiff, MixerChannelDiff, diff_songs};
    use crate::archive::{SongArchive, WriteMode};

    fn write_song(path: &std::path::Path, song_xml: &str, mixer_xml: &str) {
        let mut archive = SongArchive::default();
        archive.upsert_entry(
            "Song/song.xml",
            song_xml.as_bytes().to_vec(),
            CompressionMethod::Deflated,
        );
        archive.upsert_entry(
            "Devices/audiomixer.xml",
            mixer_xml.as_bytes().to_vec(),
            CompressionMethod::Deflated,
        );
        archive.write_to(path, WriteMode::CreateNew).unwrap();
    }

    #[test]
    fn detects_tempo_track_mixer_and_insert_changes() {
        let dir = tempfile::tempdir().unwrap();
        let v1 = dir.path().join("v1.song");
        let v2 = dir.path().join("v2.song");

        let song_v1 = r#"<?xml version="1.0"?><Song><Attributes x:id="Root">
          <Attributes x:id="timeContext"><List x:id="tempoMap"><TempoMapSegment start="0" tempo="0.5"/></List></Attributes>
          <List x:id="Tracks">
            <MediaTrack name="Bass" mediaType="Audio" trackID="t1"/>
            <MediaTrack name="Scratch" mediaType="Audio" trackID="t2"/>
          </List>
        </Attributes></Song>"#;

        let song_v2 = r#"<?xml version="1.0"?><Song><Attributes x:id="Root">
          <Attributes x:id="timeContext"><List x:id="tempoMap"><TempoMapSegment start="0" tempo="0.4"/></List></Attributes>
          <List x:id="Tracks">
            <MediaTrack name="Sub Bass" mediaType="Audio" trackID="t1"/>
            <MediaTrack name="Lead Vox" mediaType="Audio" trackID="t3"/>
          </List>
        </Attributes></Song>"#;

        let mixer_v1 = r#"<?xml version="1.0"?><AudioMixer><ChannelGroup name="AudioTrack">
          <AudioTrackChannel label="Bass" gain="1.0" pan="0.5" mute="0" solo="0">
            <UID x:id="uniqueID" uid="{1111}"/>
            <Attributes x:id="Inserts">
              <Attributes name="FX01" bypass="0"><Attributes x:id="deviceData" name="Pro EQ"/></Attributes>
            </Attributes>
          </AudioTrackChannel>
        </ChannelGroup></AudioMixer>"#;

        let mixer_v2 = r#"<?xml version="1.0"?><AudioMixer><ChannelGroup name="AudioTrack">
          <AudioTrackChannel label="Sub Bass" gain="0.5" pan="0.5" mute="1" solo="0">
            <UID x:id="uniqueID" uid="{1111}"/>
            <Attributes x:id="Inserts">
              <Attributes name="FX01" bypass="1"><Attributes x:id="deviceData" name="Pro EQ"/></Attributes>
              <Attributes name="FX02" bypass="0"><Attributes x:id="deviceData" name="Compressor"/></Attributes>
            </Attributes>
          </AudioTrackChannel>
        </ChannelGroup></AudioMixer>"#;

        write_song(&v1, song_v1, mixer_v1);
        write_song(&v2, song_v2, mixer_v2);

        let diff = diff_songs(&v1, &v2).unwrap();
        assert!(!diff.is_empty());
        assert!(diff.tempo_changed.is_some());
        assert_eq!(diff.tracks_added, vec!["Lead Vox"]);
        assert_eq!(diff.tracks_removed, vec!["Scratch"]);
        assert_eq!(diff.tracks_renamed.len(), 1);
        assert_eq!(diff.tracks_renamed[0].from, "Bass");
        assert_eq!(diff.tracks_renamed[0].to, "Sub Bass");

        assert!(diff
            .mixer_changes
            .iter()
            .any(|c| matches!(c, MixerChannelDiff::Renamed { from, to, .. } if from == "Bass" && to == "Sub Bass")));
        assert!(diff.mixer_changes.iter().any(|c| matches!(
            c,
            MixerChannelDiff::Modified {
                mute: Some(_),
                volume_db: Some(_),
                ..
            }
        )));
        assert!(diff
            .insert_changes
            .iter()
            .any(|c| matches!(c, InsertDiff::BypassChanged { plugin, from: false, to: true, .. } if plugin == "Pro EQ")));
        assert!(diff.insert_changes.iter().any(
            |c| matches!(c, InsertDiff::Added { plugin, slot: 1, .. } if plugin == "Compressor")
        ));
    }
}
