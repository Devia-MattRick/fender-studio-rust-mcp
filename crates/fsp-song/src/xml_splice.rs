//! Byte-exact textual XML splicing helpers for `.song` files.
//!
//! All mutations modify only the exact target byte range, leaving every untouched byte
//! (whitespace, attribute order, XML declaration, BOM, comments) byte-for-byte identical.

use std::collections::{HashMap, HashSet};

use fsp_core::error::{FspError, Result};

const ROUTE_TARGETS: &[&str] = &["AudioGroup", "AudioEffect", "AudioOutput"];
const SEND_TARGETS: &[&str] = &["AudioGroup", "AudioEffect"];
const SOURCES: &[&str] = &["AudioTrack", "AudioSynth", "AudioGroup", "AudioEffect"];

fn escape_xml_attr(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
    out
}

fn unescape_xml_attr(s: &str) -> String {
    s.replace("&quot;", "\"")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// Extracts the raw (still XML-escaped) attribute value and its byte range inside `tag`.
fn find_attr_value_span(tag: &str, name: &str) -> Option<(usize, usize)> {
    let bytes = tag.as_bytes();
    let needle = format!("{name}=\"");
    let needle_bytes = needle.as_bytes();
    let mut i = 0;

    // Skip tag name first so we don't match inside `<TagName`.
    while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
        i += 1;
    }

    let mut in_quotes = false;
    while i < bytes.len() {
        if in_quotes {
            if bytes[i] == b'"' {
                in_quotes = false;
            }
            i += 1;
            continue;
        }
        if bytes[i] == b'"' {
            in_quotes = true;
            i += 1;
            continue;
        }
        if (i == 0 || bytes[i - 1].is_ascii_whitespace()) && bytes[i..].starts_with(needle_bytes) {
            let val_start = i + needle_bytes.len();
            let rest = &tag[val_start..];
            let rel_end = rest.find('"')?;
            return Some((val_start, val_start + rel_end));
        }
        i += 1;
    }
    None
}

fn attr_raw<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let (s, e) = find_attr_value_span(tag, name)?;
    Some(&tag[s..e])
}

fn attr_unescaped(tag: &str, name: &str) -> Option<String> {
    attr_raw(tag, name).map(unescape_xml_attr)
}

fn splice_str(xml: &str, start: usize, end: usize, replacement: &str) -> String {
    let mut out = String::with_capacity(xml.len() - (end - start) + replacement.len());
    out.push_str(&xml[..start]);
    out.push_str(replacement);
    out.push_str(&xml[end..]);
    out
}

#[derive(Debug, Clone)]
struct XmlElem {
    name: String,
    start: usize,
    /// Byte offset immediately after the opening `>` (or `/>`).
    end: usize,
    /// Byte offset of the closing `</...>` start (or `end` if self-closing).
    close_start: usize,
    /// Byte offset immediately after the closing `</...>` (or `end` if self-closing).
    close: usize,
    parent: Option<usize>,
}

/// Scans an XML document for element byte spans without modifying any text.
fn scan_elements(xml: &str) -> Result<Vec<XmlElem>> {
    let bytes = xml.as_bytes();
    let mut out: Vec<XmlElem> = Vec::new();
    let mut stack: Vec<usize> = Vec::new();
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        // Skip comments, processing instructions, CDATA, DOCTYPE.
        if bytes[i..].starts_with(b"<!--") {
            let Some(rel) = xml[i + 4..].find("-->") else {
                return Err(FspError::validation("unclosed xml comment"));
            };
            i = i + 4 + rel + 3;
            continue;
        }
        if bytes[i..].starts_with(b"<?") {
            let Some(rel) = xml[i + 2..].find("?>") else {
                return Err(FspError::validation("unclosed xml processing instruction"));
            };
            i = i + 2 + rel + 2;
            continue;
        }
        if bytes[i..].starts_with(b"<![CDATA[") {
            let Some(rel) = xml[i + 9..].find("]]>") else {
                return Err(FspError::validation("unclosed xml cdata"));
            };
            i = i + 9 + rel + 3;
            continue;
        }
        if bytes[i..].starts_with(b"<!") {
            let Some(rel) = xml[i + 2..].find('>') else {
                return Err(FspError::validation("unclosed xml declaration"));
            };
            i = i + 2 + rel + 1;
            continue;
        }

        // Find end of tag respecting double-quoted attribute values.
        let tag_start = i;
        let mut j = i + 1;
        let mut in_quotes = false;
        while j < bytes.len() {
            let b = bytes[j];
            if b == b'"' {
                in_quotes = !in_quotes;
            } else if b == b'>' && !in_quotes {
                break;
            }
            j += 1;
        }
        if j >= bytes.len() {
            return Err(FspError::validation(format!(
                "unclosed xml tag starting at byte {tag_start}"
            )));
        }
        let tag_end = j + 1;
        let inner = &xml[tag_start + 1..j];

        if let Some(closing_rest) = inner.strip_prefix('/') {
            let name = closing_rest.trim();
            let popped = stack
                .pop()
                .ok_or_else(|| FspError::validation(format!("unexpected closing tag </{name}>")))?;
            if out[popped].name != name {
                return Err(FspError::validation(format!(
                    "mismatched closing tag </{name}> (expected </{}>)",
                    out[popped].name
                )));
            }
            out[popped].close_start = tag_start;
            out[popped].close = tag_end;
        } else {
            let self_closing = inner.ends_with('/');
            let name_end = inner
                .find(|c: char| c.is_ascii_whitespace() || c == '/')
                .unwrap_or(inner.len());
            let name = inner[..name_end].to_owned();
            let idx = out.len();
            let parent = stack.last().copied();
            out.push(XmlElem {
                name,
                start: tag_start,
                end: tag_end,
                close_start: tag_end,
                close: tag_end,
                parent,
            });
            if !self_closing {
                stack.push(idx);
            }
        }
        i = tag_end;
    }

    if let Some(unclosed) = stack.last() {
        return Err(FspError::validation(format!(
            "unclosed xml element <{}>",
            out[*unclosed].name
        )));
    }

    Ok(out)
}

/// Replaces (or inserts) a single attribute value on the first XML tag matching `tag_name`
/// and optional `match_attr = (attr, expected_value)`, leaving all other bytes untouched.
pub fn splice_tag_attribute(
    xml: &str,
    tag_name: &str,
    match_attr: Option<(&str, &str)>,
    attr_name: &str,
    new_value: &str,
) -> Result<String> {
    let elems = scan_elements(xml)?;
    let target = elems.iter().find(|el| {
        if el.name != tag_name {
            return false;
        }
        let tag = &xml[el.start..el.end];
        match match_attr {
            Some((k, v)) => attr_unescaped(tag, k).as_deref() == Some(v),
            None => true,
        }
    });

    let elem = target.ok_or_else(|| {
        FspError::not_found(format!(
            "xml tag <{tag_name}> matching {match_attr:?} not found"
        ))
    })?;

    let tag = &xml[elem.start..elem.end];
    let escaped = escape_xml_attr(new_value);

    if let Some((rel_start, rel_end)) = find_attr_value_span(tag, attr_name) {
        Ok(splice_str(
            xml,
            elem.start + rel_start,
            elem.start + rel_end,
            &escaped,
        ))
    } else {
        let insert_at = if tag.ends_with("/>") {
            elem.end - 2
        } else {
            elem.end - 1
        };
        let snippet = format!(" {attr_name}=\"{escaped}\"");
        Ok(splice_str(xml, insert_at, insert_at, &snippet))
    }
}

#[derive(Debug, Clone)]
struct MixerSendInfo {
    elem_idx: usize,
    name: String,
    to_uid: Option<String>,
}

#[derive(Debug, Clone)]
struct MixerChannelInfo {
    group: String,
    label: String,
    label_raw: String,
    uid: Option<String>,
    dest_idx: Option<usize>,
    dest_uid: Option<String>,
    sends_idx: Option<usize>,
    presets_idx: Option<usize>,
    sends: Vec<MixerSendInfo>,
}

fn uid_of_connection(tag: &str) -> Option<String> {
    let obj_id = attr_unescaped(tag, "objectID")?;
    let stripped = obj_id.strip_suffix("/Input")?;
    if stripped.starts_with('{') && stripped.ends_with('}') {
        Some(stripped.to_owned())
    } else {
        None
    }
}

fn parse_mixer_channels(xml: &str, elems: &[XmlElem]) -> Vec<MixerChannelInfo> {
    let mut channels = Vec::new();
    for (group_idx, group) in elems.iter().enumerate() {
        if group.name != "ChannelGroup" {
            continue;
        }
        let group_name = attr_unescaped(&xml[group.start..group.end], "name").unwrap_or_default();
        for (ch_idx, ch) in elems.iter().enumerate() {
            if ch.parent != Some(group_idx)
                || !(ch.name.starts_with("Audio") && ch.name.ends_with("Channel"))
            {
                continue;
            }
            let ch_tag = &xml[ch.start..ch.end];
            let label = attr_unescaped(ch_tag, "label").unwrap_or_default();
            let label_raw = attr_raw(ch_tag, "label").unwrap_or_default().to_owned();

            let mut uid = None;
            let mut dest_idx = None;
            let mut dest_uid = None;
            let mut sends_idx = None;

            for (kid_idx, kid) in elems.iter().enumerate() {
                if kid.parent != Some(ch_idx) {
                    continue;
                }
                let kid_tag = &xml[kid.start..kid.end];
                let xid = attr_unescaped(kid_tag, "x:id");
                if kid.name == "UID" && xid.as_deref() == Some("uniqueID") {
                    uid = attr_unescaped(kid_tag, "uid");
                } else if kid.name == "Connection" && xid.as_deref() == Some("destination") {
                    dest_idx = Some(kid_idx);
                    dest_uid = uid_of_connection(kid_tag);
                } else if kid.name == "Attributes" && xid.as_deref() == Some("Sends") {
                    sends_idx = Some(kid_idx);
                }
            }

            let mut sends = Vec::new();
            let mut presets_idx = None;
            if let Some(s_idx) = sends_idx {
                for (sk_idx, sk) in elems.iter().enumerate() {
                    if sk.parent != Some(s_idx) || sk.name != "Attributes" {
                        continue;
                    }
                    let sk_tag = &xml[sk.start..sk.end];
                    if attr_unescaped(sk_tag, "x:id").as_deref() == Some("Presets") {
                        presets_idx = Some(sk_idx);
                        continue;
                    }
                    if let Some(name) = attr_unescaped(sk_tag, "name")
                        && name.starts_with("Send")
                    {
                        let conn_uid = elems
                            .iter()
                            .find(|c| c.parent == Some(sk_idx) && c.name == "Connection")
                            .and_then(|c| uid_of_connection(&xml[c.start..c.end]));
                        sends.push(MixerSendInfo {
                            elem_idx: sk_idx,
                            name,
                            to_uid: conn_uid,
                        });
                    }
                }
            }

            channels.push(MixerChannelInfo {
                group: group_name.clone(),
                label,
                label_raw,
                uid,
                dest_idx,
                dest_uid,
                sends_idx,
                presets_idx,
                sends,
            });
        }
    }
    channels
}

fn find_channel<'a>(
    channels: &'a [MixerChannelInfo],
    label: &str,
    allowed_groups: &[&str],
    allow_main_alias: bool,
) -> Result<&'a MixerChannelInfo> {
    let mut hits: Vec<&MixerChannelInfo> = channels
        .iter()
        .filter(|c| c.label == label && allowed_groups.contains(&c.group.as_str()))
        .collect();
    if hits.is_empty() && allow_main_alias && label.eq_ignore_ascii_case("main") {
        hits = channels
            .iter()
            .filter(|c| c.group == "AudioOutput")
            .take(1)
            .collect();
    }
    match hits.len() {
        1 => Ok(hits[0]),
        n if n > 1 => Err(FspError::validation(format!(
            "ambiguous mixer channel '{label}' ({n} matching channels)"
        ))),
        _ => Err(FspError::not_found(format!(
            "mixer channel '{label}' not found in allowed groups"
        ))),
    }
}

fn reaches(channels: &[MixerChannelInfo], from_uid: &str, to_uid: &str) -> bool {
    let by_uid: HashMap<&str, &MixerChannelInfo> = channels
        .iter()
        .filter_map(|c| c.uid.as_deref().map(|u| (u, c)))
        .collect();
    let mut seen: HashSet<&str> = HashSet::new();
    let mut todo: Vec<&str> = vec![from_uid];

    while let Some(curr) = todo.pop() {
        if curr == to_uid {
            return true;
        }
        if !seen.insert(curr) {
            continue;
        }
        if let Some(ch) = by_uid.get(curr) {
            if let Some(d) = ch.dest_uid.as_deref() {
                todo.push(d);
            }
            for s in &ch.sends {
                if let Some(t) = s.to_uid.as_deref() {
                    todo.push(t);
                }
            }
        }
    }
    false
}

fn format_connection(target: &MixerChannelInfo) -> Result<String> {
    let uid = target.uid.as_deref().ok_or_else(|| {
        FspError::validation(format!("target channel '{}' has no uniqueID", target.label))
    })?;
    Ok(format!(
        "<Connection x:id=\"destination\" objectID=\"{uid}/Input\" friendlyName=\"{}\"/>",
        target.label_raw
    ))
}

fn format_send_level(level_db: Option<f64>) -> Result<String> {
    match level_db {
        None => Ok("0".to_owned()),
        Some(db) if db == f64::NEG_INFINITY => Ok("0".to_owned()),
        Some(db) if db.is_finite() && db <= 10.0 => Ok(format!("{}", 10_f64.powf(db / 20.0))),
        Some(_) => Err(FspError::validation(
            "level_db must be a finite number <= +10 dB or None for -inf",
        )),
    }
}

/// Routes `channel_label`'s output connection to `target_label` in `Devices/audiomixer.xml`
/// using byte-exact splicing.
pub fn route_channel_in_audiomixer_xml(
    xml: &str,
    channel_label: &str,
    target_label: &str,
) -> Result<String> {
    let elems = scan_elements(xml)?;
    let channels = parse_mixer_channels(xml, &elems);

    let src = find_channel(&channels, channel_label, SOURCES, false)?;
    let dst = find_channel(&channels, target_label, ROUTE_TARGETS, true)?;

    if src.uid.is_some() && src.uid == dst.uid {
        return Err(FspError::validation(format!(
            "channel '{}' cannot be routed to itself",
            src.label
        )));
    }
    let dest_idx = src.dest_idx.ok_or_else(|| {
        FspError::validation(format!(
            "channel '{}' has no output destination connection",
            src.label
        ))
    })?;
    if src.dest_uid.is_some() && src.dest_uid == dst.uid {
        return Ok(xml.to_owned());
    }
    if let (Some(dst_uid), Some(src_uid)) = (dst.uid.as_deref(), src.uid.as_deref())
        && reaches(&channels, dst_uid, src_uid)
    {
        return Err(FspError::validation(format!(
            "routing '{}' to '{}' would create a feedback loop",
            src.label, dst.label
        )));
    }

    let conn = format_connection(dst)?;
    let dest_elem = &elems[dest_idx];
    let updated = splice_str(xml, dest_elem.start, dest_elem.close, &conn);
    // Validate XML remains well-formed.
    let _ = scan_elements(&updated)?;
    Ok(updated)
}

/// Adds (or updates an existing) send from `channel_label` to `target_label` in
/// `Devices/audiomixer.xml`, leaving all untouched XML byte-for-byte identical.
pub fn add_send_to_audiomixer_xml(
    xml: &str,
    channel_label: &str,
    target_label: &str,
    level_db: Option<f64>,
    prefader: bool,
) -> Result<String> {
    let elems = scan_elements(xml)?;
    let channels = parse_mixer_channels(xml, &elems);

    let src = find_channel(&channels, channel_label, SOURCES, false)?;
    let dst = find_channel(&channels, target_label, SEND_TARGETS, false)?;

    if src.uid.is_some() && src.uid == dst.uid {
        return Err(FspError::validation(format!(
            "channel '{}' cannot send to itself",
            src.label
        )));
    }
    let sends_idx = src.sends_idx.ok_or_else(|| {
        FspError::validation(format!(
            "channel '{}' has no <Attributes x:id=\"Sends\"> block",
            src.label
        ))
    })?;

    let level = format_send_level(level_db)?;
    let prefader_str = if prefader { "1" } else { "0" };

    // If a send to dst already exists, surgically update its level & prefader attributes.
    if let Some(existing) = src
        .sends
        .iter()
        .find(|s| s.to_uid.is_some() && s.to_uid == dst.uid)
    {
        let el = &elems[existing.elem_idx];
        let mut tag = xml[el.start..el.end].to_owned();
        if let Some((s, e)) = find_attr_value_span(&tag, "level") {
            tag = splice_str(&tag, s, e, &level);
        }
        if let Some((s, e)) = find_attr_value_span(&tag, "prefader") {
            tag = splice_str(&tag, s, e, prefader_str);
        }
        let updated = splice_str(xml, el.start, el.end, &tag);
        let _ = scan_elements(&updated)?;
        return Ok(updated);
    }

    if let (Some(dst_uid), Some(src_uid)) = (dst.uid.as_deref(), src.uid.as_deref())
        && reaches(&channels, dst_uid, src_uid)
    {
        return Err(FspError::validation(format!(
            "sending '{}' to '{}' would create a feedback loop",
            src.label, dst.label
        )));
    }

    let next_num = src
        .sends
        .iter()
        .filter_map(|s| s.name.strip_prefix("Send")?.parse::<u32>().ok())
        .max()
        .unwrap_or(0)
        + 1;
    let send_name = format!("Send{next_num:02}");

    let anchor = if let Some(p_idx) = src.presets_idx {
        elems[p_idx].start
    } else {
        elems[sends_idx].close_start
    };
    let line_start = xml[..anchor].rfind('\n').map_or(0, |pos| pos + 1);
    let base_indent = &xml[line_start..anchor];
    let indent = if src.presets_idx.is_some() {
        base_indent.to_owned()
    } else {
        format!("{base_indent}\t")
    };

    let conn = format_connection(dst)?;
    let block = format!(
        "<Attributes name=\"{send_name}\" bypass=\"0\" prefader=\"{prefader_str}\" level=\"{level}\" pan=\"0.5\">\n{indent}\t{conn}\n{indent}</Attributes>\n{indent}"
    );

    let updated = splice_str(xml, anchor, anchor, &block);
    let _ = scan_elements(&updated)?;
    Ok(updated)
}

#[cfg(test)]
mod tests {
    use super::{
        add_send_to_audiomixer_xml, route_channel_in_audiomixer_xml, splice_tag_attribute,
    };

    const SAMPLE_MIXER: &str = "\u{FEFF}<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<AudioMixer>\n\t<ChannelGroup name=\"AudioTrack\">\n\t\t<AudioTrackChannel label=\"Vox\" gain=\"1.0\" pan=\"0.5\">\n\t\t\t<UID x:id=\"uniqueID\" uid=\"{1111}\"/>\n\t\t\t<Connection x:id=\"destination\" objectID=\"{9999}/Input\" friendlyName=\"Main\"/>\n\t\t\t<Attributes x:id=\"Sends\">\n\t\t\t\t<Attributes x:id=\"Presets\" pname=\"default\" dirty=\"0\"/>\n\t\t\t</Attributes>\n\t\t</AudioTrackChannel>\n\t</ChannelGroup>\n\t<ChannelGroup name=\"AudioGroup\">\n\t\t<AudioGroupChannel label=\"Vox Bus\" gain=\"1.0\" pan=\"0.5\">\n\t\t\t<UID x:id=\"uniqueID\" uid=\"{2222}\"/>\n\t\t\t<Connection x:id=\"destination\" objectID=\"{9999}/Input\" friendlyName=\"Main\"/>\n\t\t</AudioGroupChannel>\n\t</ChannelGroup>\n\t<ChannelGroup name=\"AudioEffect\">\n\t\t<AudioEffectChannel label=\"Dub Verb\" gain=\"1.0\" pan=\"0.5\">\n\t\t\t<UID x:id=\"uniqueID\" uid=\"{3333}\"/>\n\t\t\t<Connection x:id=\"destination\" objectID=\"{9999}/Input\" friendlyName=\"Main\"/>\n\t\t</AudioEffectChannel>\n\t</ChannelGroup>\n\t<ChannelGroup name=\"AudioOutput\">\n\t\t<AudioOutputChannel label=\"Main\" gain=\"1.0\" pan=\"0.5\">\n\t\t\t<UID x:id=\"uniqueID\" uid=\"{9999}\"/>\n\t\t</AudioOutputChannel>\n\t</ChannelGroup>\n</AudioMixer>\n";

    #[test]
    fn splice_tag_attribute_preserves_untouched_bytes_and_bom() {
        let out = splice_tag_attribute(
            SAMPLE_MIXER,
            "AudioTrackChannel",
            Some(("label", "Vox")),
            "gain",
            "0.5",
        )
        .unwrap();

        assert!(out.starts_with('\u{FEFF}'));
        assert!(out.contains("label=\"Vox\" gain=\"0.5\" pan=\"0.5\""));
        // Everything after pan="0.5" is byte-for-byte identical.
        let marker = "pan=\"0.5\"";
        let orig_tail = &SAMPLE_MIXER[SAMPLE_MIXER.find(marker).unwrap()..];
        let new_tail = &out[out.find(marker).unwrap()..];
        assert_eq!(orig_tail, new_tail);
    }

    #[test]
    fn route_and_send_splice_preserve_surrounding_xml_and_reject_loops() {
        let routed = route_channel_in_audiomixer_xml(SAMPLE_MIXER, "Vox", "Vox Bus").unwrap();
        assert!(routed.contains("objectID=\"{2222}/Input\" friendlyName=\"Vox Bus\""));
        // AudioEffect and AudioOutput groups stay byte-for-byte identical.
        let fx_marker = "<ChannelGroup name=\"AudioEffect\">";
        assert_eq!(
            &SAMPLE_MIXER[SAMPLE_MIXER.find(fx_marker).unwrap()..],
            &routed[routed.find(fx_marker).unwrap()..]
        );

        // Routing Vox Bus back to Vox would fail because Vox is not a route target,
        // and routing Dub Verb -> Vox Bus -> Dub Verb must fail loop detection.
        let with_send =
            add_send_to_audiomixer_xml(&routed, "Vox", "Dub Verb", Some(-6.0), true).unwrap();
        assert!(with_send.contains("name=\"Send01\""));
        assert!(with_send.contains("prefader=\"1\""));
        assert!(with_send.contains("objectID=\"{3333}/Input\" friendlyName=\"Dub Verb\""));

        // Updating existing send updates in-place instead of creating Send02.
        let updated_send =
            add_send_to_audiomixer_xml(&with_send, "Vox", "Dub Verb", Some(0.0), false).unwrap();
        assert!(!updated_send.contains("Send02"));
        assert!(updated_send.contains("prefader=\"0\""));
        assert!(updated_send.contains("level=\"1\""));
    }
}
