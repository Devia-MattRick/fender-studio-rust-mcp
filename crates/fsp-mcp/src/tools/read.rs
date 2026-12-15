//! 5 Read-Only MCP inspection and DSP analysis tools (`readOnlyHint = true`).

use std::path::{Path, PathBuf};

use fsp_dsp::analyzer::analyze_wav;
use fsp_dsp::capture::{audio_capabilities, capture_loopback_wav};
use fsp_song::chords::{PitchNote, estimate_key};
use fsp_song::diff::diff_songs;
use fsp_song::parser::{list_songs, read_song, song_history};
use fsp_song::presets::list_presets_in_song;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use rmcp::{tool, tool_router};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::response::{ResponseFormat, format_fsp_error, format_success, validation_error};
use crate::server::{DEFAULT_BRIDGE_TIMEOUT, FspMcpServer, SLOW_BRIDGE_TIMEOUT};

// =============================================================================
// 1. inspect_session
// =============================================================================

/// Operation selector for `inspect_session`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SessionInspectOp {
    /// Bridge health, circuit breaker state, and discovered Studio Pro paths.
    Status,
    /// Active song title, tempo, time signature, transport state, and file path.
    Song,
    /// Full track list with types, mute/solo/arm states, and colors.
    Tracks,
    /// Recent incremental session changes since the last poll cursor.
    Changes,
    /// Audio and MIDI hardware I/O port matrix.
    Io,
    /// Estimated musical key and scale from active song notes or chords.
    Key,
    /// Available Studio Pro UI commands filterable by category or search query.
    ListCommands,
    /// Available user macros in Studio Pro.
    ListMacros,
    /// Installed VST3/native plugins scanned from localized `Plugins-*.settings` and `DataStore.db`.
    ListPlugins,
    /// Retrieve an offloaded payload by its `ccr://<12-hex>` handle.
    CcrRetrieve,
}

/// Parameters for `inspect_session`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct InspectSessionParams {
    /// Inspection operation to perform.
    pub operation: SessionInspectOp,
    /// Optional case-insensitive substring filter for `list_commands`, `list_macros`, or `list_plugins`.
    pub query: Option<String>,
    /// Optional command category filter when `operation` is `list_commands`.
    pub category: Option<String>,
    /// Optional maximum number of returned items (default 100).
    pub limit: Option<usize>,
    /// CCR handle (`ccr://<12-hex>`) required when `operation` is `ccr_retrieve`.
    pub handle: Option<String>,
    /// Response format (`concise`, `detailed`, or `toon`).
    pub response_format: Option<ResponseFormat>,
}

// =============================================================================
// 2. inspect_mixer
// =============================================================================

/// Operation selector for `inspect_mixer`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum MixerInspectOp {
    /// List mixer channels (tracks, buses, FX, outputs, InputFX, hardware).
    Channels,
    /// Read live peak/RMS meter readings for channels.
    Meters,
    /// Inspect pre- and post-fader insert slots on a channel.
    Inserts,
    /// Inspect MIDI Note FX chain on an instrument track.
    NoteFx,
    /// Inspect auxiliary sends on a channel.
    Sends,
    /// Inspect panner mode and stereo/dual-pan/binaural parameters.
    Panner,
    /// List automatable parameters of an insert plugin slot.
    PluginParams,
    /// List automatable parameters of a track's virtual instrument.
    InstrumentParams,
    /// List saved mixer snapshots in the local snapshot store.
    ListSnapshots,
}

/// Parameters for `inspect_mixer`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct InspectMixerParams {
    /// Mixer inspection operation to execute.
    pub operation: MixerInspectOp,
    /// Target channel or track name (required for channel-scoped queries).
    pub channel: Option<String>,
    /// Zero-based insert slot index (used for `plugin_params`).
    pub slot: Option<u32>,
    /// Optional case-insensitive filter for parameter or channel names.
    pub query: Option<String>,
    /// Include hardware and InputFX channels when `operation` is `channels`.
    pub include_hardware: Option<bool>,
    /// Response format (`concise`, `detailed`, or `toon`).
    pub response_format: Option<ResponseFormat>,
}

// =============================================================================
// 3. inspect_midi_arrangement
// =============================================================================

/// Operation selector for `inspect_midi_arrangement`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum MidiArrangementInspectOp {
    /// Read MIDI notes on a track or selected part within an optional beat range.
    Notes,
    /// List timeline audio and instrument events on a track.
    Events,
    /// Read event fade-in, fade-out, and crossfade curves.
    Fades,
    /// List track layers and comping takes.
    Takes,
    /// List timeline markers with bar, beat, and second positions.
    Markers,
    /// List Arranger Track sections.
    Sections,
    /// List Chord Track harmonic events.
    Chords,
    /// Read the song tempo map segments.
    TempoMap,
    /// Read the song time signature map segments.
    TimeSignatures,
    /// Read MIDI CC and Pitch Bend (`Control/128`) controller lanes.
    MidiCc,
}

/// Parameters for `inspect_midi_arrangement`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct InspectMidiArrangementParams {
    /// Arrangement or MIDI inspection operation to execute.
    pub operation: MidiArrangementInspectOp,
    /// Target track name (required for `notes`, `events`, `fades`, `takes`, and `midi_cc`).
    pub track: Option<String>,
    /// Optional start position in quarter-note beats.
    pub start_beat: Option<f64>,
    /// Optional end position in quarter-note beats.
    pub end_beat: Option<f64>,
    /// Optional MIDI CC controller number (`0..=127`, or `128` for Pitch Bend).
    pub controller: Option<u16>,
    /// Optional offline `.song` file path fallback when inspecting without the live DAW bridge.
    pub song_path: Option<String>,
    /// Response format (`concise`, `detailed`, or `toon`).
    pub response_format: Option<ResponseFormat>,
}

// =============================================================================
// 4. inspect_song_file
// =============================================================================

/// Operation selector for `inspect_song_file`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SongFileInspectOp {
    /// Discover `.song` files across Studio Pro / Studio One song folders.
    ListSongs,
    /// Parse a `.song` archive into structured metadata, tempo, markers, tracks, and mixer.
    ReadSong,
    /// List autosave snapshots inside a song's `History/` folder.
    History,
    /// Compute a structural diff between two `.song` saves (tempo, tracks, mixer, inserts).
    Diff,
    /// Extract the full offline mixer topology (channels, inserts, sends, routing) from a `.song`.
    Mixer,
    /// Extract virtual instrument tracks and their routing from a `.song`.
    Instruments,
    /// List all saved plug-in and instrument presets with resolved VST3 `classID`s.
    Presets,
    /// Extract musical score summary (key estimate, chords, tempo map, MIDI notes) from a `.song`.
    Score,
}

/// Parameters for `inspect_song_file`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct InspectSongFileParams {
    /// Offline `.song` inspection operation to perform.
    pub operation: SongFileInspectOp,
    /// Path to the `.song` file (required for all operations except `list_songs`).
    pub song_path: Option<String>,
    /// Second (newer) `.song` path required when `operation` is `diff`.
    pub compare_path: Option<String>,
    /// Optional directory override when `operation` is `list_songs`.
    pub search_dir: Option<String>,
    /// Optional case-insensitive song title substring filter for `list_songs`.
    pub query: Option<String>,
    /// Maximum number of songs returned by `list_songs` (default 50).
    pub limit: Option<usize>,
    /// Include full event and MIDI note details when `operation` is `read_song`.
    pub detailed: Option<bool>,
    /// Response format (`concise`, `detailed`, or `toon`).
    pub response_format: Option<ResponseFormat>,
}

// =============================================================================
// 5. analyze_audio
// =============================================================================

/// Operation selector for `analyze_audio`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum AudioAnalyzeOp {
    /// Query host audio capture capabilities (WASAPI loopback vs ASIO bounce-to-analyze).
    Capabilities,
    /// Capture live system loopback audio to a temporary WAV and run full EBU R128 + FFT analysis.
    CaptureLive,
    /// Analyze a mono or stereo WAV file (LUFS, True Peak, LRA, stereo width, 6-band FFT, optional A/B delta).
    AnalyzeWav,
    /// Analyze an MP3 or WAV file for rhythmic onsets, dynamic tempo curve, accents, and density sections.
    AnalyzeRhythm,
    /// ASIO-safe live track analysis: bounce selection in Studio Pro, run DSP analyzer, and undo bounce.
    AnalyzeTrack,
}

/// Parameters for `analyze_audio`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct AnalyzeAudioParams {
    /// Audio analysis operation to perform.
    pub operation: AudioAnalyzeOp,
    /// Path to the target WAV or MP3 file (required for `analyze_wav` and `analyze_rhythm`).
    pub wav_path: Option<String>,
    /// Optional reference WAV file path for A/B loudness and 6-band spectral comparison.
    pub reference_path: Option<String>,
    /// Capture duration in seconds for `capture_live` (finite, 0 < seconds <= 300; default 5.0).
    pub duration_seconds: Option<f64>,
    /// Target track name for `analyze_track` (defaults to currently selected track).
    pub track: Option<String>,
    /// Optional output WAV path for `capture_live` (defaults to a file in the data temp directory).
    pub output_path: Option<String>,
    /// Optional minimum BPM bound for `analyze_rhythm` (default `75.0`).
    pub min_bpm: Option<f64>,
    /// Optional maximum BPM bound for `analyze_rhythm` (default `165.0`).
    pub max_bpm: Option<f64>,
    /// Optional adaptive onset sensitivity multiplier for `analyze_rhythm` (default `1.35`).
    pub sensitivity: Option<f64>,
    /// Response format (`concise`, `detailed`, or `toon`).
    pub response_format: Option<ResponseFormat>,
}

#[tool_router(router = read_tool_router, vis = "pub(crate)")]
impl FspMcpServer {
    /// Inspect Studio Pro bridge status, active song, tracks, I/O, plugins, commands, or CCR artifacts.
    #[tool(
        name = "inspect_session",
        title = "Inspect Studio Pro Session",
        description = "Read-only inspection of the active Fender Studio Pro / Studio One session, bridge health, tracks, I/O ports, commands, macros, installed VST3 plugins, and offloaded CCR artifacts.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    pub(crate) async fn inspect_session(
        &self,
        Parameters(params): Parameters<InspectSessionParams>,
    ) -> CallToolResult {
        match params.operation {
            SessionInspectOp::Status => {
                let status = self.state.bridge.status().await;
                let circuit = self.state.bridge.circuit_state().await;
                let payload = json!({
                    "bridge_status": status.ok(),
                    "circuit_state": circuit.ok().map(|c| format!("{c:?}")),
                    "profile_dir": self.state.paths.profile_dir,
                    "app_dir": self.state.paths.app_dir,
                    "song_roots": self.state.paths.song_roots,
                    "mailbox_dir": self.state.paths.mailbox_dir,
                    "allow_eval": self.state.allow_eval,
                });
                format_success(&self.state.ccr, &payload, params.response_format)
            }
            SessionInspectOp::CcrRetrieve => {
                let Some(handle) = params.handle.as_deref() else {
                    return validation_error(
                        "handle is required for operation 'ccr_retrieve'",
                        Some("pass handle='ccr://<12-hex>' from a previous offloaded response"),
                    );
                };
                match self.state.ccr.retrieve(handle) {
                    Ok(val) => format_success(&self.state.ccr, &val, params.response_format),
                    Err(err) => format_fsp_error(&err),
                }
            }
            SessionInspectOp::ListPlugins => {
                let query_lower = params.query.as_deref().map(str::to_lowercase);
                let limit = params.limit.unwrap_or(100);
                let mut plugins = self.state.paths.scan_installed_plugins();
                if let Some(q) = query_lower.as_deref() {
                    plugins.retain(|p| {
                        p.name.to_lowercase().contains(q)
                            || p.vendor.to_lowercase().contains(q)
                            || p.category.to_lowercase().contains(q)
                    });
                }
                let total = plugins.len();
                plugins.truncate(limit);
                let payload = json!({
                    "total": total,
                    "returned": plugins.len(),
                    "plugins": plugins,
                });
                format_success(&self.state.ccr, &payload, params.response_format)
            }
            SessionInspectOp::Song => {
                self.bridge_read("getSong", json!({}), params.response_format)
                    .await
            }
            SessionInspectOp::Tracks => {
                self.bridge_read("getTracks", json!({}), params.response_format)
                    .await
            }
            SessionInspectOp::Changes => {
                self.bridge_read("getChanges", json!({}), params.response_format)
                    .await
            }
            SessionInspectOp::Io => {
                self.bridge_read("getIO", json!({}), params.response_format)
                    .await
            }
            SessionInspectOp::Key => {
                self.bridge_read("getKey", json!({}), params.response_format)
                    .await
            }
            SessionInspectOp::ListCommands => {
                let args = json!({
                    "query": params.query,
                    "category": params.category,
                    "limit": params.limit.unwrap_or(100),
                });
                self.bridge_read("listCommands", args, params.response_format)
                    .await
            }
            SessionInspectOp::ListMacros => {
                let args = json!({
                    "query": params.query,
                    "limit": params.limit.unwrap_or(100),
                });
                self.bridge_read("listMacros", args, params.response_format)
                    .await
            }
        }
    }

    /// Inspect live mixer channels, meters, inserts, note FX, sends, panners, plugin params, or snapshots.
    #[tool(
        name = "inspect_mixer",
        title = "Inspect Studio Pro Mixer",
        description = "Read-only inspection of the live Studio Pro mixer: channels (including InputFX and hardware), peak/RMS meters, inserts, note FX, sends, panners, plugin/instrument parameters, and snapshots.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    pub(crate) async fn inspect_mixer(
        &self,
        Parameters(params): Parameters<InspectMixerParams>,
    ) -> CallToolResult {
        let (op, args) = match params.operation {
            MixerInspectOp::Channels => (
                "getChannels",
                json!({
                    "query": params.query,
                    "includeHardware": params.include_hardware.unwrap_or(false),
                }),
            ),
            MixerInspectOp::Meters => ("getMeters", json!({ "channel": params.channel })),
            MixerInspectOp::Inserts => ("getInserts", json!({ "channel": params.channel })),
            MixerInspectOp::NoteFx => ("getNoteFx", json!({ "channel": params.channel })),
            MixerInspectOp::Sends => ("getSends", json!({ "channel": params.channel })),
            MixerInspectOp::Panner => ("getPanner", json!({ "channel": params.channel })),
            MixerInspectOp::PluginParams => (
                "getPluginParams",
                json!({
                    "channel": params.channel,
                    "slot": params.slot.unwrap_or(0),
                    "query": params.query,
                }),
            ),
            MixerInspectOp::InstrumentParams => (
                "getInstrumentParams",
                json!({
                    "channel": params.channel,
                    "query": params.query,
                }),
            ),
            MixerInspectOp::ListSnapshots => ("listSnapshots", json!({})),
        };
        self.bridge_read(op, args, params.response_format).await
    }

    /// Inspect MIDI notes, events, fades, takes, markers, sections, chords, tempo, time signatures, or CC lanes.
    #[tool(
        name = "inspect_midi_arrangement",
        title = "Inspect MIDI and Arrangement",
        description = "Read-only inspection of MIDI notes, timeline events, fades, takes, markers, arranger sections, chord track, tempo map, time signatures, and MIDI CC/Pitch Bend lanes (live bridge or offline .song fallback).",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    pub(crate) async fn inspect_midi_arrangement(
        &self,
        Parameters(params): Parameters<InspectMidiArrangementParams>,
    ) -> CallToolResult {
        if let Some(song_path) = params.song_path.as_deref() {
            return self.inspect_midi_arrangement_offline(Path::new(song_path), &params);
        }

        let op = match params.operation {
            MidiArrangementInspectOp::Notes => "getNotes",
            MidiArrangementInspectOp::Events => "getEvents",
            MidiArrangementInspectOp::Fades => "getFades",
            MidiArrangementInspectOp::Takes => "getTakes",
            MidiArrangementInspectOp::Markers => "getMarkers",
            MidiArrangementInspectOp::Sections => "getSections",
            MidiArrangementInspectOp::Chords => "getChords",
            MidiArrangementInspectOp::TempoMap => "getTempoMap",
            MidiArrangementInspectOp::TimeSignatures => "getTimeSignatures",
            MidiArrangementInspectOp::MidiCc => "getMidiCC",
        };
        let args = json!({
            "track": params.track,
            "startBeat": params.start_beat,
            "endBeat": params.end_beat,
            "controller": params.controller,
        });
        self.bridge_read(op, args, params.response_format).await
    }

    /// Inspect offline `.song` archives directly on disk (list, read, history, diff, mixer, instruments, presets, score).
    #[tool(
        name = "inspect_song_file",
        title = "Inspect Offline Song File",
        description = "Read-only offline inspection of Studio Pro .song ZIP/XML/UBJSON archives on disk without requiring the DAW: discover songs, parse metadata/tracks/mixer, view History autosaves, diff versions, list VST3 presets, and extract musical scores.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    pub(crate) async fn inspect_song_file(
        &self,
        Parameters(params): Parameters<InspectSongFileParams>,
    ) -> CallToolResult {
        match params.operation {
            SongFileInspectOp::ListSongs => {
                let roots: Vec<PathBuf> = match params.search_dir.as_deref() {
                    Some(dir) => vec![PathBuf::from(dir)],
                    None => self.state.paths.song_roots.clone(),
                };
                let limit = params.limit.unwrap_or(50);
                match list_songs(&roots, params.query.as_deref(), limit) {
                    Ok(songs) => {
                        let payload = json!({ "count": songs.len(), "songs": songs });
                        format_success(&self.state.ccr, &payload, params.response_format)
                    }
                    Err(err) => format_fsp_error(&err),
                }
            }
            SongFileInspectOp::ReadSong => {
                let Some(path) = params.song_path.as_deref() else {
                    return validation_error(
                        "song_path is required for operation 'read_song'",
                        Some("provide a path to a .song file (use list_songs to discover files)"),
                    );
                };
                match read_song(Path::new(path), params.detailed.unwrap_or(false)) {
                    Ok(summary) => {
                        let payload = json!(summary);
                        format_success(&self.state.ccr, &payload, params.response_format)
                    }
                    Err(err) => format_fsp_error(&err),
                }
            }
            SongFileInspectOp::History => {
                let Some(path) = params.song_path.as_deref() else {
                    return validation_error("song_path is required for operation 'history'", None);
                };
                match song_history(Path::new(path)) {
                    Ok(entries) => {
                        let payload = json!({ "count": entries.len(), "history": entries });
                        format_success(&self.state.ccr, &payload, params.response_format)
                    }
                    Err(err) => format_fsp_error(&err),
                }
            }
            SongFileInspectOp::Diff => {
                let (Some(older), Some(newer)) =
                    (params.song_path.as_deref(), params.compare_path.as_deref())
                else {
                    return validation_error(
                        "both song_path (older) and compare_path (newer) are required for operation 'diff'",
                        None,
                    );
                };
                match diff_songs(Path::new(older), Path::new(newer)) {
                    Ok(diff) => {
                        let payload = json!({ "is_empty": diff.is_empty(), "diff": diff });
                        format_success(&self.state.ccr, &payload, params.response_format)
                    }
                    Err(err) => format_fsp_error(&err),
                }
            }
            SongFileInspectOp::Mixer => {
                let Some(path) = params.song_path.as_deref() else {
                    return validation_error("song_path is required for operation 'mixer'", None);
                };
                match read_song(Path::new(path), false) {
                    Ok(summary) => {
                        let payload = json!({
                            "title": summary.title,
                            "channel_count": summary.mixer.len(),
                            "mixer": summary.mixer,
                        });
                        format_success(&self.state.ccr, &payload, params.response_format)
                    }
                    Err(err) => format_fsp_error(&err),
                }
            }
            SongFileInspectOp::Instruments => {
                let Some(path) = params.song_path.as_deref() else {
                    return validation_error(
                        "song_path is required for operation 'instruments'",
                        None,
                    );
                };
                match read_song(Path::new(path), false) {
                    Ok(summary) => {
                        let instruments: Vec<_> = summary
                            .tracks
                            .iter()
                            .filter(|t| {
                                t.media_type.as_deref() == Some("Music")
                                    || t.kind.contains("Music")
                                    || t.kind.contains("Instrument")
                            })
                            .collect();
                        let payload = json!({
                            "title": summary.title,
                            "instrument_count": instruments.len(),
                            "instruments": instruments,
                        });
                        format_success(&self.state.ccr, &payload, params.response_format)
                    }
                    Err(err) => format_fsp_error(&err),
                }
            }
            SongFileInspectOp::Presets => {
                let Some(path) = params.song_path.as_deref() else {
                    return validation_error("song_path is required for operation 'presets'", None);
                };
                match list_presets_in_song(Path::new(path)) {
                    Ok(presets) => {
                        let payload = json!({ "count": presets.len(), "presets": presets });
                        format_success(&self.state.ccr, &payload, params.response_format)
                    }
                    Err(err) => format_fsp_error(&err),
                }
            }
            SongFileInspectOp::Score => {
                let Some(path) = params.song_path.as_deref() else {
                    return validation_error("song_path is required for operation 'score'", None);
                };
                match read_song(Path::new(path), true) {
                    Ok(summary) => {
                        let pitch_notes: Vec<PitchNote> = summary
                            .tracks
                            .iter()
                            .flat_map(|t| t.events.iter())
                            .flat_map(|ev| ev.notes.iter())
                            .map(|n| PitchNote {
                                pitch: n.pitch,
                                duration_beats: n.length_beats,
                            })
                            .collect();
                        let estimated_key = estimate_key(&pitch_notes);
                        let payload = json!({
                            "title": summary.title,
                            "estimated_key": estimated_key,
                            "tempo": summary.tempo,
                            "time_signatures": summary.time_signatures,
                            "chords": summary.chords,
                            "markers": summary.markers,
                            "sections": summary.sections,
                            "note_count": pitch_notes.len(),
                        });
                        format_success(&self.state.ccr, &payload, params.response_format)
                    }
                    Err(err) => format_fsp_error(&err),
                }
            }
        }
    }

    /// Analyze WAV audio, inspect host capture capabilities, capture WASAPI loopback, or run ASIO-safe track analysis.
    #[tool(
        name = "analyze_audio",
        title = "Analyze Audio DSP",
        description = "Pure-Rust EBU R128 loudness (LUFS, True Peak, LRA), crest factor, stereo correlation/width, and 6-band FFT spectral analyzer with WASAPI loopback capture and ASIO-safe bounce-to-analyze track diagnostics.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    pub(crate) async fn analyze_audio(
        &self,
        Parameters(params): Parameters<AnalyzeAudioParams>,
    ) -> CallToolResult {
        match params.operation {
            AudioAnalyzeOp::Capabilities => {
                let caps = audio_capabilities();
                format_success(&self.state.ccr, &json!(caps), params.response_format)
            }
            AudioAnalyzeOp::AnalyzeWav => {
                let Some(wav_path) = params.wav_path.as_deref() else {
                    return validation_error(
                        "wav_path is required for operation 'analyze_wav'",
                        Some("provide an absolute path to a mono or stereo WAV file"),
                    );
                };
                let wav = PathBuf::from(wav_path);
                let ref_wav = params.reference_path.map(PathBuf::from);
                let res =
                    tokio::task::spawn_blocking(move || analyze_wav(&wav, ref_wav.as_deref()))
                        .await;
                match res {
                    Ok(Ok(report)) => {
                        format_success(&self.state.ccr, &json!(report), params.response_format)
                    }
                    Ok(Err(err)) => format_fsp_error(&err),
                    Err(join_err) => {
                        validation_error(format!("audio analysis task panicked: {join_err}"), None)
                    }
                }
            }
            AudioAnalyzeOp::CaptureLive => {
                let secs = params.duration_seconds.unwrap_or(5.0);
                let out_path = params.output_path.map_or_else(
                    || {
                        self.state
                            .paths
                            .data_dir
                            .join("captures")
                            .join(format!("capture_{}.wav", Uuid::new_v4()))
                    },
                    PathBuf::from,
                );
                let ref_wav = params.reference_path.map(PathBuf::from);
                let res = tokio::task::spawn_blocking(move || {
                    if let Some(parent) = out_path.parent() {
                        std::fs::create_dir_all(parent)?;
                    }
                    let cap = capture_loopback_wav(&out_path, secs)?;
                    let report = analyze_wav(&out_path, ref_wav.as_deref())?;
                    Ok::<_, fsp_core::error::FspError>((cap, report))
                })
                .await;
                match res {
                    Ok(Ok((capture, analysis))) => {
                        let payload = json!({ "capture": capture, "analysis": analysis });
                        format_success(&self.state.ccr, &payload, params.response_format)
                    }
                    Ok(Err(err)) => format_fsp_error(&err),
                    Err(join_err) => {
                        validation_error(format!("loopback capture task failed: {join_err}"), None)
                    }
                }
            }
            AudioAnalyzeOp::AnalyzeRhythm => {
                let Some(path_str) = params.wav_path.as_deref() else {
                    return validation_error(
                        "wav_path (MP3 or WAV file path) is required for operation 'analyze_rhythm'",
                        None,
                    );
                };
                let audio_path = PathBuf::from(path_str);
                let mut opts = fsp_dsp::rhythm::RhythmOptions::default();
                if let Some(min_bpm) = params.min_bpm {
                    opts.min_bpm = min_bpm;
                }
                if let Some(max_bpm) = params.max_bpm {
                    opts.max_bpm = max_bpm;
                }
                if let Some(sens) = params.sensitivity {
                    opts.sensitivity = sens;
                }
                match tokio::task::spawn_blocking(move || {
                    fsp_dsp::rhythm::analyze_rhythm_file(&audio_path, opts)
                })
                .await
                {
                    Ok(Ok(report)) => {
                        format_success(&self.state.ccr, &json!(report), params.response_format)
                    }
                    Ok(Err(err)) => format_fsp_error(&err),
                    Err(join_err) => validation_error(
                        format!("rhythm DSP analysis task failed: {join_err}"),
                        None,
                    ),
                }
            }
            AudioAnalyzeOp::AnalyzeTrack => {
                let args = json!({
                    "track": params.track,
                    "referencePath": params.reference_path,
                });
                match self
                    .bridge_call("bounceForAnalysis", args, SLOW_BRIDGE_TIMEOUT)
                    .await
                {
                    Ok(bounce_res) => {
                        let Some(wav_str) = bounce_res
                            .get("wavPath")
                            .or_else(|| bounce_res.get("path"))
                            .and_then(serde_json::Value::as_str)
                        else {
                            return format_success(
                                &self.state.ccr,
                                &bounce_res,
                                params.response_format,
                            );
                        };
                        let wav = PathBuf::from(wav_str);
                        let ref_wav = params.reference_path.map(PathBuf::from);
                        let analysis = tokio::task::spawn_blocking(move || {
                            analyze_wav(&wav, ref_wav.as_deref())
                        })
                        .await;
                        // Undo temporary bounce to leave the session clean.
                        let _ = self
                            .bridge_call("undo", json!({}), DEFAULT_BRIDGE_TIMEOUT)
                            .await;
                        match analysis {
                            Ok(Ok(report)) => format_success(
                                &self.state.ccr,
                                &json!({ "bounce": bounce_res, "analysis": report }),
                                params.response_format,
                            ),
                            Ok(Err(err)) => format_fsp_error(&err),
                            Err(join_err) => validation_error(
                                format!("track DSP analysis task failed: {join_err}"),
                                None,
                            ),
                        }
                    }
                    Err(err) => format_fsp_error(&err),
                }
            }
        }
    }

    fn inspect_midi_arrangement_offline(
        &self,
        song_path: &Path,
        params: &InspectMidiArrangementParams,
    ) -> CallToolResult {
        let detailed = matches!(
            params.operation,
            MidiArrangementInspectOp::Notes
                | MidiArrangementInspectOp::Events
                | MidiArrangementInspectOp::MidiCc
        );
        let summary = match read_song(song_path, detailed) {
            Ok(s) => s,
            Err(err) => return format_fsp_error(&err),
        };

        let payload = match params.operation {
            MidiArrangementInspectOp::Markers => json!({ "markers": summary.markers }),
            MidiArrangementInspectOp::Sections => json!({ "sections": summary.sections }),
            MidiArrangementInspectOp::Chords => json!({ "chords": summary.chords }),
            MidiArrangementInspectOp::TempoMap => json!({ "tempo": summary.tempo }),
            MidiArrangementInspectOp::TimeSignatures => {
                json!({ "time_signatures": summary.time_signatures })
            }
            MidiArrangementInspectOp::Notes
            | MidiArrangementInspectOp::Events
            | MidiArrangementInspectOp::MidiCc
            | MidiArrangementInspectOp::Fades
            | MidiArrangementInspectOp::Takes => {
                let tracks: Vec<_> = summary
                    .tracks
                    .into_iter()
                    .filter(|t| {
                        params
                            .track
                            .as_deref()
                            .is_none_or(|name| t.name.eq_ignore_ascii_case(name))
                    })
                    .collect();
                json!({ "tracks": tracks })
            }
        };
        format_success(&self.state.ccr, &payload, params.response_format)
    }
}
