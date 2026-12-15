//! Preset inspection and classID-validated Copy-on-Write preset transplanting between `.song` files.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use fsp_core::error::{FspError, Result};
use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use serde::{Deserialize, Serialize};

use crate::archive::{SongArchive, WriteMode};

/// Metadata about a saved plug-in or instrument preset inside a `.song` archive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PresetInfo {
    /// Archive entry path (e.g. `Presets/Inserts/01 - Pro EQ.fxpreset`).
    pub path: String,
    /// Resolved VST3 / native `classID` GUID (e.g. `{B625F134-4485-4A50-A3C8-C9CF0C5495E1}`).
    pub class_id: Option<String>,
    /// Plug-in or preset display name if available.
    pub name: Option<String>,
    /// Uncompressed payload size in bytes.
    pub size_bytes: usize,
}

/// Result of a validated preset transplant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransplantOutcome {
    /// Committed output `.song` path.
    pub output_path: PathBuf,
    /// Backup `.song.bak` path if an existing file was overwritten.
    pub backup_path: Option<PathBuf>,
    /// Verified matching `classID`.
    pub class_id: String,
    /// Source preset entry path.
    pub src_preset: String,
    /// Destination preset entry path.
    pub dst_preset: String,
}

fn attr_val(e: &BytesStart<'_>, name: &str) -> Option<String> {
    for attr in e.attributes().flatten() {
        if attr.key.as_ref() == name {
            return attr
                .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                .ok()
                .map(std::borrow::Cow::into_owned)
                .or_else(|| Some(attr.value.into_owned()));
        }
    }
    None
}

/// Extracts `(class_id, preset_name)` from an XML preset payload (e.g. `<AudioEffectPreset cid="..."/>`).
fn extract_from_preset_bytes(bytes: &[u8]) -> (Option<String>, Option<String>) {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return (None, None);
    };
    let trimmed = text.trim_start_matches('\u{FEFF}').trim_start();
    if !trimmed.starts_with('<') {
        return (None, None);
    }

    let mut reader = Reader::from_str(trimmed);
    let mut class_id = None;
    let mut name = None;

    loop {
        match reader.read_event() {
            Ok(Event::Start(e) | Event::Empty(e)) => {
                let tag = e.name();
                if tag.as_ref() == "AudioEffectPreset" {
                    if class_id.is_none() {
                        class_id = attr_val(&e, "cid").or_else(|| attr_val(&e, "classID"));
                    }
                    if name.is_none() {
                        name = attr_val(&e, "name");
                    }
                } else if attr_val(&e, "x:id").as_deref() == Some("programData") && name.is_none() {
                    name = attr_val(&e, "preset");
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }

    (class_id, name)
}

#[derive(Debug, Default)]
struct SlotFrame {
    depth: usize,
    class_id: Option<String>,
    device_name: Option<String>,
    preset_path: Option<String>,
}

/// Scans `Devices/audiomixer.xml` and `Devices/audiosynthfolder.xml` to build a map from
/// `presetPath` -> `(classID, device_name)` for binary VST3 presets whose XML header lives in
/// the device rack rather than the preset blob itself.
fn index_device_preset_class_ids(
    archive: &SongArchive,
) -> HashMap<String, (String, Option<String>)> {
    let mut map = HashMap::new();
    for xml_entry in ["Devices/audiomixer.xml", "Devices/audiosynthfolder.xml"] {
        let Ok(Some(xml)) = archive.text(xml_entry) else {
            continue;
        };
        let body = xml.trim_start_matches('\u{FEFF}');
        let mut reader = Reader::from_str(body);
        let mut depth: usize = 0;
        let mut slot_stack: Vec<SlotFrame> = Vec::new();

        loop {
            match reader.read_event() {
                Ok(Event::Start(e)) => {
                    depth += 1;
                    let tag = e.name();
                    if tag.as_ref() == "Attributes" && attr_val(&e, "x:id").is_none() {
                        slot_stack.push(SlotFrame {
                            depth,
                            ..SlotFrame::default()
                        });
                    } else if let Some(slot) = slot_stack.last_mut() {
                        update_slot_frame(slot, &e);
                    }
                }
                Ok(Event::Empty(e)) => {
                    if let Some(slot) = slot_stack.last_mut() {
                        update_slot_frame(slot, &e);
                    }
                }
                Ok(Event::End(_)) => {
                    if slot_stack.last().is_some_and(|s| s.depth == depth)
                        && let Some(SlotFrame {
                            class_id: Some(cid),
                            device_name,
                            preset_path: Some(path),
                            ..
                        }) = slot_stack.pop()
                    {
                        map.insert(path, (cid, device_name));
                    }
                    depth = depth.saturating_sub(1);
                }
                Ok(Event::Eof) | Err(_) => break,
                _ => {}
            }
        }
    }
    map
}

fn update_slot_frame(slot: &mut SlotFrame, e: &BytesStart<'_>) {
    let tag = e.name();
    let xid = attr_val(e, "x:id");
    if xid.as_deref() == Some("classInfo") {
        if let Some(cid) = attr_val(e, "classID") {
            slot.class_id = Some(cid);
        }
        if slot.device_name.is_none() {
            slot.device_name = attr_val(e, "name");
        }
    } else if xid.as_deref() == Some("deviceData")
        && let Some(n) = attr_val(e, "name")
    {
        slot.device_name = Some(n);
    } else if tag.as_ref() == "String"
        && xid.as_deref() == Some("presetPath")
        && let Some(p) = attr_val(e, "text")
    {
        slot.preset_path = Some(p);
    }
}

/// Lists all preset entries (`Presets/...`) inside an opened [`SongArchive`].
pub fn list_presets_in_archive(archive: &SongArchive) -> Vec<PresetInfo> {
    let device_index = index_device_preset_class_ids(archive);
    archive
        .entries()
        .iter()
        .filter(|e| e.name.starts_with("Presets/"))
        .map(|e| {
            let (xml_cid, xml_name) = extract_from_preset_bytes(&e.data);
            let dev_meta = device_index.get(&e.name);
            let class_id = xml_cid.or_else(|| dev_meta.map(|(cid, _)| cid.clone()));
            let name = xml_name.or_else(|| dev_meta.and_then(|(_, n)| n.clone()));
            PresetInfo {
                path: e.name.clone(),
                class_id,
                name,
                size_bytes: e.data.len(),
            }
        })
        .collect()
}

/// Lists all preset entries (`Presets/...`) inside a `.song` file on disk.
pub fn list_presets_in_song(song_path: &Path) -> Result<Vec<PresetInfo>> {
    let archive = SongArchive::open(song_path)?;
    Ok(list_presets_in_archive(&archive))
}

/// Transplants `src_preset` from `src_song` into `dst_preset` of `dst_song` and commits the
/// result to `out_path` via Copy-on-Write staging.
///
/// Refuses to proceed unless both presets resolve to the exact same VST3 / native `classID`
/// (case-insensitive GUID match).
pub fn transplant_preset(
    src_song: &Path,
    dst_song: &Path,
    out_path: &Path,
    src_preset: &str,
    dst_preset: &str,
) -> Result<TransplantOutcome> {
    let src_archive = SongArchive::open(src_song)?;
    let mut dst_archive = SongArchive::open(dst_song)?;

    let src_bytes = src_archive
        .raw(src_preset)
        .ok_or_else(|| {
            FspError::not_found(format!(
                "source preset '{src_preset}' not found in '{}'",
                src_song.display()
            ))
        })?
        .to_vec();

    if !dst_archive.has(dst_preset) {
        return Err(FspError::not_found(format!(
            "destination preset '{dst_preset}' not found in '{}'",
            dst_song.display()
        )));
    }

    let src_info = list_presets_in_archive(&src_archive)
        .into_iter()
        .find(|p| p.path == src_preset);
    let dst_info = list_presets_in_archive(&dst_archive)
        .into_iter()
        .find(|p| p.path == dst_preset);

    let src_cid = src_info.and_then(|p| p.class_id).ok_or_else(|| {
        FspError::validation(format!(
            "cannot determine VST3 classID for source preset '{src_preset}'"
        ))
    })?;
    let dst_cid = dst_info.and_then(|p| p.class_id).ok_or_else(|| {
        FspError::validation(format!(
            "cannot determine VST3 classID for destination preset '{dst_preset}'"
        ))
    })?;

    if !src_cid.eq_ignore_ascii_case(&dst_cid) {
        return Err(FspError::validation(format!(
            "VST3 classID mismatch: source '{src_preset}' has {src_cid}, destination '{dst_preset}' has {dst_cid}"
        ))
        .with_hint("only presets belonging to the same plug-in classID may be transplanted"));
    }

    dst_archive.set_bytes(dst_preset, src_bytes)?;
    let mode = if out_path == dst_song {
        WriteMode::OverwriteWithBackup
    } else {
        WriteMode::CreateNew
    };
    let written = dst_archive.write_to(out_path, mode)?;

    Ok(TransplantOutcome {
        output_path: written.path,
        backup_path: written.backup,
        class_id: dst_cid,
        src_preset: src_preset.to_owned(),
        dst_preset: dst_preset.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use zip::CompressionMethod;

    use super::{list_presets_in_song, transplant_preset};
    use crate::archive::{SongArchive, WriteMode};

    fn make_song_with_preset(
        path: &std::path::Path,
        preset_path: &str,
        class_id: &str,
        payload: &[u8],
    ) {
        let mut archive = SongArchive::default();
        let mixer_xml = format!(
            r#"<?xml version="1.0"?><AudioMixer><ChannelGroup name="AudioTrack"><AudioTrackChannel label="Vox">
              <Attributes x:id="Inserts">
                <Attributes name="FX01">
                  <Attributes x:id="deviceData" name="TestPlugin"/>
                  <Attributes x:id="ghostData"><Attributes x:id="classInfo" classID="{class_id}" name="TestPlugin"/></Attributes>
                  <String x:id="presetPath" text="{preset_path}"/>
                </Attributes>
              </Attributes>
            </AudioTrackChannel></ChannelGroup></AudioMixer>"#
        );
        archive.upsert_entry(
            "Devices/audiomixer.xml",
            mixer_xml.as_bytes().to_vec(),
            CompressionMethod::Deflated,
        );
        archive.upsert_entry(preset_path, payload.to_vec(), CompressionMethod::Stored);
        archive.write_to(path, WriteMode::CreateNew).unwrap();
    }

    #[test]
    fn lists_and_transplants_matching_class_id_and_rejects_mismatch() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src.song");
        let dst = dir.path().join("dst.song");
        let mismatch = dir.path().join("mismatch.song");
        let out = dir.path().join("out.song");

        let cid_a = "{B625F134-4485-4A50-A3C8-C9CF0C5495E1}";
        let cid_b = "{3713E26C-2FCA-4024-9F25-17E9D2BE2B9A}";

        make_song_with_preset(
            &src,
            "Presets/Inserts/Lead.fxpreset",
            cid_a,
            b"<AudioEffectPreset cid=\"{B625F134-4485-4A50-A3C8-C9CF0C5495E1}\">NEW_STATE</AudioEffectPreset>",
        );
        make_song_with_preset(
            &dst,
            "Presets/Inserts/Vox.fxpreset",
            cid_a,
            b"<AudioEffectPreset cid=\"{B625F134-4485-4A50-A3C8-C9CF0C5495E1}\">OLD_STATE</AudioEffectPreset>",
        );
        make_song_with_preset(
            &mismatch,
            "Presets/Inserts/Other.fxpreset",
            cid_b,
            b"BINARY_VST3_BLOB",
        );

        let listed = list_presets_in_song(&mismatch).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].class_id.as_deref(), Some(cid_b));

        // Mismatch must fail before creating output.
        let err = transplant_preset(
            &src,
            &mismatch,
            &out,
            "Presets/Inserts/Lead.fxpreset",
            "Presets/Inserts/Other.fxpreset",
        )
        .unwrap_err();
        assert!(err.message().contains("classID mismatch"));
        assert!(!out.exists());

        // Matching classID succeeds via Copy-on-Write.
        let ok = transplant_preset(
            &src,
            &dst,
            &out,
            "Presets/Inserts/Lead.fxpreset",
            "Presets/Inserts/Vox.fxpreset",
        )
        .unwrap();
        assert_eq!(ok.class_id, cid_a);
        let reloaded = SongArchive::open(&out).unwrap();
        assert!(
            reloaded
                .text("Presets/Inserts/Vox.fxpreset")
                .unwrap()
                .unwrap()
                .contains("NEW_STATE")
        );
    }
}
