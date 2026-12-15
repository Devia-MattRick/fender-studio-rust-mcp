//! Canonical protocol adapter translating high-level MCP/CLI op names and argument keys
//! into the exact dialect expected by `BridgeCore.js` / `BridgeComponent.js` inside
//! Fender Studio Pro 8.

use serde_json::{Map, Value, json};

/// Normalize `(op, args)` into the exact wire format handled by `BridgeCore.js`.
#[expect(
    clippy::too_many_lines,
    reason = "single flat dispatch table keeps wire-protocol mapping auditable in one place"
)]
pub fn normalize_request(op: &str, args: &Value) -> (String, Value) {
    let obj = args.as_object().cloned().unwrap_or_default();

    match op {
        // ---- Read ops ----
        "getSong" | "song" => ("song".to_string(), json!({})),
        "getTracks" | "tracks" => ("tracks".to_string(), Value::Object(obj)),
        "getChannels" | "channels" => ("channels".to_string(), Value::Object(obj)),
        "getMeters" | "meters" => ("meters".to_string(), Value::Object(obj)),
        "getInserts" | "inserts" => ("inserts".to_string(), Value::Object(obj)),
        "getSends" | "sends" => ("sends".to_string(), Value::Object(obj)),
        "getPanner" | "panner" => ("panner".to_string(), Value::Object(obj)),
        "getPluginParams" | "pluginParams" => ("pluginParams".to_string(), Value::Object(obj)),
        "getNotes" | "notes" => ("notes".to_string(), Value::Object(obj)),
        "getMarkers" | "markers" => ("markers".to_string(), json!({})),
        "getTakes" | "takes" | "trackTakes" => ("takes".to_string(), Value::Object(obj)),
        "listPlugins" | "plugins" => ("plugins".to_string(), Value::Object(obj)),
        "listMacros" => ("listCommands".to_string(), json!({ "filter": "Macro " })),
        "getEvents" => {
            let mut task = Map::new();
            task.insert("op".to_string(), json!("events"));
            if let Some(track) = obj.get("track").filter(|v| !v.is_null()) {
                task.insert("track".to_string(), track.clone());
            }
            (
                "trackTask".to_string(),
                json!({ "ops": [Value::Object(task)] }),
            )
        }
        "getSections" => (
            "trackTask".to_string(),
            json!({ "ops": [{ "op": "sections" }] }),
        ),
        "getTimeSignatures" => (
            "trackTask".to_string(),
            json!({ "ops": [{ "op": "signatures" }] }),
        ),

        // ---- Command & Session ops ----
        "runCommand" | "command" => ("command".to_string(), Value::Object(obj)),
        "saveNewVersion" => ("save".to_string(), json!({ "newVersion": true })),

        // ---- Transport ops ----
        "play" | "stop" | "togglePlay" | "rewind" | "forward" | "record" => {
            ("transport".to_string(), json!({ "action": op }))
        }
        "rtz" | "returnToZero" => ("transport".to_string(), json!({ "action": "returnToZero" })),
        "setTempo" => {
            let tempo = obj.get("bpm").or_else(|| obj.get("tempo")).cloned();
            let mut out = Map::new();
            if let Some(t) = tempo.filter(|v| !v.is_null()) {
                out.insert("tempo".to_string(), t);
            }
            ("setTransport".to_string(), Value::Object(out))
        }
        "setPosition" => {
            let mut out = Map::new();
            if let Some(sec) = obj
                .get("seconds")
                .or_else(|| obj.get("positionSeconds"))
                .filter(|v| !v.is_null())
            {
                out.insert("positionSeconds".to_string(), sec.clone());
            } else if let Some(bar) = obj.get("bar").and_then(Value::as_u64) {
                let beat = obj.get("beat").and_then(Value::as_u64).unwrap_or(1);
                out.insert(
                    "positionBars".to_string(),
                    json!(format!("{bar}.{beat}.1.0")),
                );
            }
            ("setTransport".to_string(), Value::Object(out))
        }
        "setLoop" => {
            let mut out = Map::new();
            if let Some(s) = obj
                .get("start")
                .or_else(|| obj.get("loopStart"))
                .or_else(|| obj.get("startBar"))
                .filter(|v| !v.is_null())
            {
                out.insert("start".to_string(), format_bar_or_num(s));
            }
            if let Some(e) = obj
                .get("end")
                .or_else(|| obj.get("loopEnd"))
                .or_else(|| obj.get("endBar"))
                .filter(|v| !v.is_null())
            {
                out.insert("end".to_string(), format_bar_or_num(e));
            }
            if let Some(en) = obj
                .get("enable")
                .or_else(|| obj.get("enabled"))
                .filter(|v| !v.is_null())
            {
                out.insert("enable".to_string(), en.clone());
            }
            ("setLoop".to_string(), Value::Object(out))
        }
        "setMetronome" | "metronome" => {
            let mut out = Map::new();
            if let Some(c) = obj
                .get("click")
                .or_else(|| obj.get("enabled"))
                .filter(|v| !v.is_null())
            {
                out.insert("click".to_string(), c.clone());
            }
            for k in ["precount", "preroll", "precountBars"] {
                if let Some(v) = obj.get(k).filter(|v| !v.is_null()) {
                    out.insert(k.to_string(), v.clone());
                }
            }
            ("metronome".to_string(), Value::Object(out))
        }

        // ---- Track ops ----
        "addTrack" => {
            let mut out = Map::new();
            let raw_kind = obj
                .get("type")
                .or_else(|| obj.get("kind"))
                .and_then(Value::as_str)
                .unwrap_or("audioStereo");
            let mapped = match raw_kind.to_ascii_lowercase().as_str() {
                "audiomono" | "audio_mono" | "mono" => "audioMono",
                "audiostereo" | "audio_stereo" | "stereo" | "audio" => "audioStereo",
                "instrument" | "midi" | "synth" => "instrument",
                "folder" => "folder",
                "automation" => "automation",
                _ => raw_kind,
            };
            out.insert("type".to_string(), json!(mapped));
            ("addTrack".to_string(), Value::Object(out))
        }
        "setTrackState" => {
            let track = obj
                .get("track")
                .or_else(|| obj.get("name"))
                .cloned()
                .unwrap_or(Value::Null);
            let action = if obj.get("mute").and_then(Value::as_bool).is_some() {
                "mute"
            } else if obj.get("solo").and_then(Value::as_bool).is_some() {
                "solo"
            } else if obj.get("arm").and_then(Value::as_bool).is_some() {
                "arm"
            } else if obj.get("monitor").and_then(Value::as_bool).is_some() {
                "monitor"
            } else {
                obj.get("action").and_then(Value::as_str).unwrap_or("mute")
            };
            (
                "trackState".to_string(),
                json!({ "track": track, "action": action }),
            )
        }
        "selectTrack" => {
            let mut out = obj;
            if !out.contains_key("name")
                && let Some(track) = out.remove("track")
            {
                out.insert("name".to_string(), track);
            }
            ("selectTrack".to_string(), Value::Object(out))
        }
        "addInstrumentTrack" => {
            let mut task = Map::new();
            task.insert("op".to_string(), json!("addInstrumentTrack"));
            if let Some(name) = obj
                .get("name")
                .or_else(|| obj.get("track"))
                .filter(|v| !v.is_null())
            {
                task.insert("name".to_string(), name.clone());
            }
            if let Some(inst) = obj.get("instrument").filter(|v| !v.is_null()) {
                task.insert("instrument".to_string(), inst.clone());
            }
            (
                "trackTask".to_string(),
                json!({ "ops": [Value::Object(task)] }),
            )
        }
        "addBusVca" => (
            "command".to_string(),
            json!({ "category": "Track", "name": "Add Bus for Selected Channels" }),
        ),
        "editTrack" => normalize_edit_track(&obj),
        "setAutomationMode" => {
            let mut out = Map::new();
            if let Some(ch) = obj.get("channel").filter(|v| !v.is_null()) {
                out.insert("channel".to_string(), ch.clone());
            }
            if let Some(m) = obj.get("mode").filter(|v| !v.is_null()) {
                out.insert("mode".to_string(), m.clone());
            }
            ("setAutomation".to_string(), Value::Object(out))
        }
        "renameMarker" => {
            let mut task = Map::new();
            task.insert("op".to_string(), json!("renameMarker"));
            for k in ["number", "name", "newName"] {
                if let Some(v) = obj.get(k).filter(|v| !v.is_null()) {
                    let key = if k == "newName" { "name" } else { k };
                    task.insert(key.to_string(), v.clone());
                }
            }
            (
                "trackTask".to_string(),
                json!({ "ops": [Value::Object(task)] }),
            )
        }
        "editSection" => {
            let mut task = obj;
            let action = task
                .remove("action")
                .and_then(|v| v.as_str().map(ToOwned::to_owned))
                .unwrap_or_else(|| "add".to_string());
            let mapped = match action.as_str() {
                "add" => "addSection",
                "select" | "goto" => "selectSection",
                _ => "editSection",
            };
            task.insert("op".to_string(), json!(mapped));
            (
                "trackTask".to_string(),
                json!({ "ops": [Value::Object(task)] }),
            )
        }
        "setTimeSignature" => {
            let bar = obj.get("bar").and_then(Value::as_u64).unwrap_or(1);
            let num = obj.get("numerator").and_then(Value::as_u64).unwrap_or(4);
            let den = obj.get("denominator").and_then(Value::as_u64).unwrap_or(4);
            (
                "command".to_string(),
                json!({
                    "category": "Edit",
                    "name": "Insert Time Signature",
                    "args": ["Bar", bar, "Numerator", num, "Denominator", den]
                }),
            )
        }
        "recordingSetup" => {
            let mut out = Map::new();
            for (src, dst) in [
                ("click", "click"),
                ("precount", "precount"),
                ("preroll", "preroll"),
                ("precountBars", "precountBars"),
            ] {
                if let Some(v) = obj.get(src).filter(|v| !v.is_null()) {
                    out.insert(dst.to_string(), v.clone());
                }
            }
            ("metronome".to_string(), Value::Object(out))
        }
        "bounce" => {
            let mode = obj
                .get("mode")
                .and_then(Value::as_str)
                .unwrap_or("in_place");
            let name = if mode == "to_new_track" || mode == "toNewTrack" {
                "Bounce To New Track"
            } else {
                "Bounce Selection"
            };
            (
                "command".to_string(),
                json!({ "category": "Event", "name": name }),
            )
        }
        "showPerform" => (
            "command".to_string(),
            json!({ "category": "Show", "name": "Perform" }),
        ),
        "showNext" => (
            "command".to_string(),
            json!({ "category": "Show", "name": "Next Setlist Item" }),
        ),
        "showPrev" => (
            "command".to_string(),
            json!({ "category": "Show", "name": "Previous Setlist Item" }),
        ),
        "showSelectSetlist" => {
            let idx = obj.get("index").and_then(Value::as_u64).unwrap_or(1);
            (
                "command".to_string(),
                json!({ "category": "Show", "name": format!("Select Setlist Item {idx}") }),
            )
        }
        "showSelectPatch" => {
            let idx = obj.get("index").and_then(Value::as_u64).unwrap_or(1);
            (
                "command".to_string(),
                json!({ "category": "Show", "name": format!("Select Patch {idx}") }),
            )
        }
        "showSelectPlayer" => {
            let idx = obj.get("index").and_then(Value::as_u64).unwrap_or(1);
            (
                "command".to_string(),
                json!({ "category": "Show", "name": format!("Select Player {idx}") }),
            )
        }
        "showPlaybackMode" => (
            "command".to_string(),
            json!({ "category": "Show", "name": "Continue" }),
        ),
        "addMidiNotes" | "editMidiNotes" | "replaceMidiNotes" => normalize_edit_notes(op, &obj),
        "runMacro" => {
            let name = obj.get("name").and_then(Value::as_str).unwrap_or_default();
            (
                "command".to_string(),
                json!({ "category": "Macros", "name": name }),
            )
        }

        // ---- Mixer & Plugin ops ----
        "setChannel" => {
            if obj.contains_key("field") {
                return ("setChannel".to_string(), Value::Object(obj));
            }
            let channel = obj.get("channel").cloned().unwrap_or(Value::Null);
            let (field, value) = if let Some(db) = obj
                .get("levelDb")
                .or_else(|| obj.get("volumeDb"))
                .and_then(Value::as_f64)
            {
                let linear = 10.0_f64.powf(db / 20.0).clamp(0.0, 3.1623);
                ("volume", json!(linear))
            } else if let Some(pan) = obj.get("pan").and_then(Value::as_f64) {
                // Studio Pro 8 kPan uses 1.0 = L100, 0.5 = Center, 0.0 = R100.
                let norm = if (-1.0..=1.0).contains(&pan) {
                    (1.0 - pan) * 0.5
                } else {
                    pan.clamp(0.0, 1.0)
                };
                ("pan", json!(norm))
            } else if let Some(m) = obj.get("mute").and_then(Value::as_bool) {
                ("mute", json!(i32::from(m)))
            } else if let Some(s) = obj.get("solo").and_then(Value::as_bool) {
                ("solo", json!(i32::from(s)))
            } else {
                ("volume", json!(1.0))
            };
            (
                "setChannel".to_string(),
                json!({ "channel": channel, "field": field, "value": value }),
            )
        }
        "setPanner" => {
            let mut out = obj;
            out.insert("set".to_string(), json!(true));
            ("panner".to_string(), Value::Object(out))
        }
        "bypassInsert" => ("setInsertBypass".to_string(), Value::Object(obj)),
        "addInsert" | "addPlugin" => {
            // Route through MCP Track Edit (`DeviceEditFunctions.insertDevice`) so insertion is undoable.
            let mut task = Map::new();
            task.insert("op".to_string(), json!("addPlugin"));
            if let Some(ch) = obj.get("channel").filter(|v| !v.is_null()) {
                task.insert("channel".to_string(), ch.clone());
            }
            if let Some(plug) = obj
                .get("plugin")
                .or_else(|| obj.get("name"))
                .filter(|v| !v.is_null())
            {
                task.insert("plugin".to_string(), plug.clone());
            }
            (
                "trackTask".to_string(),
                json!({ "ops": [Value::Object(task)] }),
            )
        }
        "removeTrack" => (
            "command".to_string(),
            json!({ "category": "Session", "name": "Remove Track" }),
        ),
        "addFxSend" => {
            let mut task = obj;
            task.insert("op".to_string(), json!("addFxSend"));
            (
                "trackTask".to_string(),
                json!({ "ops": [Value::Object(task)] }),
            )
        }
        _ => (op.to_string(), Value::Object(obj)),
    }
}

fn format_bar_or_num(v: &Value) -> Value {
    if let Some(n) = v.as_u64() {
        json!(format!("{n}.1.1.0"))
    } else {
        v.clone()
    }
}

fn normalize_edit_track(obj: &Map<String, Value>) -> (String, Value) {
    let action = obj.get("action").and_then(Value::as_str).unwrap_or("");
    let track = obj.get("track").cloned().unwrap_or(Value::Null);
    match action {
        "rename" => (
            "setChannelLabel".to_string(),
            json!({
                "channel": track,
                "name": obj.get("newName").cloned().unwrap_or(Value::Null),
            }),
        ),
        "color" => {
            let argb = obj
                .get("color")
                .and_then(Value::as_str)
                .and_then(parse_hex_argb)
                .unwrap_or(0xFF2A_2AFF_u32);
            (
                "setChannelColor".to_string(),
                json!({ "channel": track, "argb": argb }),
            )
        }
        "remove" => (
            "command".to_string(),
            json!({ "category": "Session", "name": "Remove Track" }),
        ),
        "route" => (
            "trackTask".to_string(),
            json!({
                "ops": [{
                    "op": "route",
                    "track": track,
                    "to": obj.get("destination").cloned().unwrap_or(Value::Null),
                }]
            }),
        ),
        "folder" => (
            "trackTask".to_string(),
            json!({
                "ops": [{
                    "op": "folder",
                    "track": track,
                    "folder": obj.get("newName").cloned().unwrap_or(Value::Null),
                }]
            }),
        ),
        "move" => (
            "trackTask".to_string(),
            json!({
                "ops": [{
                    "op": "moveTrack",
                    "track": track,
                    "before": obj.get("destination").cloned().unwrap_or(Value::Null),
                }]
            }),
        ),
        _ => ("trackTask".to_string(), Value::Object(obj.clone())),
    }
}

fn parse_hex_argb(hex: &str) -> Option<u32> {
    let clean = hex.trim().strip_prefix('#').unwrap_or(hex.trim());
    if clean.len() == 6 {
        u32::from_str_radix(clean, 16)
            .ok()
            .map(|rgb| 0xFF00_0000 | rgb)
    } else if clean.len() == 8 {
        u32::from_str_radix(clean, 16).ok()
    } else {
        None
    }
}

fn normalize_edit_notes(op: &str, obj: &Map<String, Value>) -> (String, Value) {
    if obj.contains_key("ops") {
        return ("editNotes".to_string(), Value::Object(obj.clone()));
    }

    let mut out = Map::new();
    if let Some(track) = obj.get("track").filter(|v| !v.is_null()) {
        out.insert("track".to_string(), track.clone());
    }

    let map_notes = |raw: &Value| -> Vec<Value> {
        raw.as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|n| {
                        let pitch = n.get("pitch")?.as_u64()?;
                        let beat = n
                            .get("beat")
                            .or_else(|| n.get("start_beat"))
                            .and_then(Value::as_f64)?;
                        let length = n
                            .get("length")
                            .or_else(|| n.get("length_beats"))
                            .or_else(|| n.get("duration_beats"))
                            .and_then(Value::as_f64)?;
                        let velocity = n.get("velocity").and_then(Value::as_u64).unwrap_or(100);
                        Some(json!({
                            "pitch": pitch,
                            "beat": beat,
                            "length": length,
                            "velocity": velocity,
                        }))
                    })
                    .collect()
            })
            .unwrap_or_default()
    };

    let build_filter = || -> Value {
        let mut filter = Map::new();
        if let Some(from) = obj.get("startBeat").filter(|v| !v.is_null()) {
            filter.insert("from".to_string(), from.clone());
        }
        if let Some(to) = obj.get("endBeat").filter(|v| !v.is_null()) {
            filter.insert("to".to_string(), to.clone());
        }
        if filter.is_empty() {
            filter.insert("from".to_string(), json!(0.0));
            filter.insert("to".to_string(), json!(100_000.0));
        }
        Value::Object(filter)
    };

    let mut ops = Vec::new();
    match op {
        "addMidiNotes" => {
            let notes = obj.get("notes").map_or_else(Vec::new, map_notes);
            ops.push(json!({ "op": "add", "notes": notes }));
        }
        "replaceMidiNotes" => {
            ops.push(json!({ "op": "delete", "filter": build_filter() }));
            let notes = obj.get("notes").map_or_else(Vec::new, map_notes);
            ops.push(json!({ "op": "add", "notes": notes }));
        }
        _ => {
            let action = obj
                .get("action")
                .and_then(Value::as_str)
                .unwrap_or("delete");
            let mut item = Map::new();
            item.insert("op".to_string(), json!(action));
            item.insert("filter".to_string(), build_filter());
            if let Some(s) = obj.get("semitones").filter(|v| !v.is_null()) {
                item.insert("semitones".to_string(), s.clone());
            }
            if let Some(v) = obj.get("velocity").filter(|v| !v.is_null()) {
                item.insert("set".to_string(), v.clone());
            }
            if let Some(d) = obj.get("deltaBeats").filter(|v| !v.is_null()) {
                item.insert("delta".to_string(), d.clone());
            }
            if let Some(g) = obj.get("gridBeats").filter(|v| !v.is_null()) {
                item.insert("grid".to_string(), g.clone());
            }
            if let Some(a) = obj.get("amount").filter(|v| !v.is_null()) {
                item.insert("amount".to_string(), a.clone());
            }
            ops.push(Value::Object(item));
        }
    }

    out.insert("ops".to_string(), Value::Array(ops));
    ("editNotes".to_string(), Value::Object(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_edit_notes_and_replace_midi() {
        let (op, args) = normalize_request(
            "editMidiNotes",
            &json!({ "track": "EZdrummer 3", "action": "delete", "startBeat": 0.0, "endBeat": 200.0 }),
        );
        assert_eq!(op, "editNotes");
        assert_eq!(args["ops"][0]["op"], json!("delete"));
        assert_eq!(args["ops"][0]["filter"]["from"], json!(0.0));
        assert_eq!(args["ops"][0]["filter"]["to"], json!(200.0));

        let (op, args) = normalize_request(
            "replaceMidiNotes",
            &json!({
                "track": "EZdrummer 3",
                "startBeat": 0.0,
                "endBeat": 200.0,
                "notes": [{ "pitch": 36, "velocity": 120, "start_beat": 0.0, "length_beats": 0.25 }]
            }),
        );
        assert_eq!(op, "editNotes");
        assert_eq!(args["ops"][0]["op"], json!("delete"));
        assert_eq!(args["ops"][1]["op"], json!("add"));
        assert_eq!(args["ops"][1]["notes"][0]["pitch"], json!(36));
        assert_eq!(args["ops"][1]["notes"][0]["beat"], json!(0.0));
        assert_eq!(args["ops"][1]["notes"][0]["length"], json!(0.25));
    }

    #[test]
    fn normalizes_core_bridge_ops() {
        let (op, _) = normalize_request("getSong", &json!({}));
        assert_eq!(op, "song");

        let (op, args) = normalize_request("setTempo", &json!({ "bpm": 128.0 }));
        assert_eq!(op, "setTransport");
        assert_eq!(args["tempo"], json!(128.0));

        let (op, args) = normalize_request("play", &json!({}));
        assert_eq!(op, "transport");
        assert_eq!(args["action"], json!("play"));

        let (op, args) = normalize_request("addTrack", &json!({ "kind": "audio_stereo" }));
        assert_eq!(op, "addTrack");
        assert_eq!(args["type"], json!("audioStereo"));

        let (op, args) =
            normalize_request("setChannel", &json!({ "channel": "Main", "levelDb": -6.0 }));
        assert_eq!(op, "setChannel");
        assert_eq!(args["field"], json!("volume"));
        assert!((args["value"].as_f64().unwrap() - 0.50118).abs() < 0.002);

        let (op, args) =
            normalize_request("setChannel", &json!({ "channel": "Main", "pan": -0.5 }));
        assert_eq!(op, "setChannel");
        assert_eq!(args["field"], json!("pan"));
        assert!((args["value"].as_f64().unwrap() - 0.75).abs() < 1e-6);

        let (op, args) = normalize_request(
            "addInsert",
            &json!({ "channel": "Pista 1", "name": "Studio Verb" }),
        );
        assert_eq!(op, "trackTask");
        assert_eq!(args["ops"][0]["op"], json!("addPlugin"));
        assert_eq!(args["ops"][0]["plugin"], json!("Studio Verb"));
    }
}
