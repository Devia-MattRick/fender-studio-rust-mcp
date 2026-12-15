//! 8 Event, MIDI, Automation, Arrangement, Recording, Show Page, and Offline `.song` mutation tools.

use std::path::Path;

use fsp_song::archive::{SongArchive, WriteMode};
use fsp_song::presets::transplant_preset;
use fsp_song::shapes::{
    CcPoint, ShapeKind, cc_to_normalized, generate_ramp, pitch_bend_semitones_to_normalized,
};
use fsp_song::ubjson::{UbValue, encode as encode_ubjson};
use fsp_song::xml_splice::{
    add_send_to_audiomixer_xml, route_channel_in_audiomixer_xml, splice_tag_attribute,
};
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use rmcp::{tool, tool_router};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::response::{
    ResponseFormat, enforce_destructive_gate, format_fsp_error, format_success, record_audit,
    validation_error,
};
use crate::server::{BridgeMutation, DEFAULT_BRIDGE_TIMEOUT, FspMcpServer, SLOW_BRIDGE_TIMEOUT};

// =============================================================================
// 11. mutate_events
// =============================================================================

/// Operation selector for `mutate_events`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum EventMutateOp {
    /// Select timeline events on a track or beat range.
    Select,
    /// Create a new empty MIDI or audio part on a track.
    CreatePart,
    /// Apply an edit action (`move`, `gain`, `fade`, `crossfade`, `mute`, `split`, `trim`, `merge`, `duplicate`, `copy`, `shared`, `separate`, `delete`).
    Edit,
    /// Insert, delete, or ripple-edit timeline time ranges.
    TimeEdit,
}

/// Sub-action for `mutate_events(edit)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum EventEditAction {
    /// Move event to `start_beat`.
    Move,
    /// Adjust event clip gain in dB (`gain_db`).
    Gain,
    /// Set fade-in / fade-out lengths in beats.
    Fade,
    /// Create a crossfade between adjacent events.
    Crossfade,
    /// Toggle event mute state.
    Mute,
    /// Split event at `start_beat`.
    Split,
    /// Trim event bounds to `[start_beat, end_beat]`.
    Trim,
    /// Merge selected events into one part.
    Merge,
    /// Duplicate selected events immediately after.
    Duplicate,
    /// Copy selected events to `target_beat`.
    Copy,
    /// Create a shared-copy (linked) duplicate.
    Shared,
    /// Separate shared copy into an independent part.
    Separate,
    /// Permanently delete selected events (destructive; requires MRTR/confirm).
    Delete,
}

/// Parameters for `mutate_events`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct MutateEventsParams {
    /// Event mutation operation to execute.
    pub operation: EventMutateOp,
    /// Target track name.
    pub track: Option<String>,
    /// Edit sub-action when `operation` is `edit`.
    pub action: Option<EventEditAction>,
    /// Start position in quarter-note beats.
    pub start_beat: Option<f64>,
    /// End position or duration in quarter-note beats.
    pub end_beat: Option<f64>,
    /// Target destination beat for `copy` or `move`.
    pub target_beat: Option<f64>,
    /// Clip gain offset in dB for `gain` action.
    pub gain_db: Option<f64>,
    /// Optional mute state for `mute` action.
    pub muted: Option<bool>,
    /// Explicit confirmation flag required for `delete` or destructive `time_edit`.
    pub confirm: Option<bool>,
    /// Cryptographic MRTR `request_state` token returned by a prior confirmation challenge.
    pub request_state: Option<String>,
    /// Response format (`concise`, `detailed`, or `toon`).
    pub response_format: Option<ResponseFormat>,
}

// =============================================================================
// 12. mutate_midi_notes
// =============================================================================

/// Operation selector for `mutate_midi_notes`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum MidiNotesOp {
    /// Add one or more MIDI notes into the target track/part.
    Add,
    /// Edit existing notes (`transpose`, `velocity`, `move`, `length`, `quantize`, `humanize`, `legato`, `fixed_length`, `scale`, `delete`).
    Edit,
    /// Export a Standard MIDI File (SMF Type 1 `.mid`) with dynamic Tempo Map, Time Signatures, and EZdrummer 3 drum mapping.
    ExportMidi,
    /// Atomically replace all MIDI notes in the target track's active part from a `.mid` file (`midi_path`) or explicit `notes` (single Ctrl+Z undo).
    ReplaceMidi,
}

/// Sub-action for `mutate_midi_notes(edit)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum MidiNoteEditAction {
    /// Transpose notes by `semitones`.
    Transpose,
    /// Set or offset note velocities (`0..=127`).
    Velocity,
    /// Shift note start positions by `delta_beats`.
    Move,
    /// Scale or set note durations.
    Length,
    /// Quantize notes to `grid_beats`.
    Quantize,
    /// Apply subtle timing and velocity humanization (`amount` in `0.0..=1.0`).
    Humanize,
    /// Extend notes to legato overlap/adjacency.
    Legato,
    /// Set all notes to a fixed duration (`grid_beats`).
    FixedLength,
    /// Snap note pitches to a musical scale (`scale_root`, `scale_mode`).
    Scale,
    /// Remove notes within the target beat range (reversible via single undo).
    Delete,
}

/// Tempo event for `mutate_midi_notes(export_midi)`.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct MidiTempoInput {
    /// Position in quarter-note beats.
    pub beat: f64,
    /// Tempo in BPM (`10.0..=400.0`).
    pub bpm: f64,
}

/// Time signature event for `mutate_midi_notes(export_midi)`.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct MidiTimeSigInput {
    /// Position in quarter-note beats.
    pub beat: f64,
    /// Numerator (e.g. `4`, `7`).
    pub numerator: u8,
    /// Denominator power-of-two (e.g. `4`, `8`).
    pub denominator: u8,
}

/// Single MIDI note specification for `mutate_midi_notes(add | export_midi)`.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct MidiNoteInput {
    /// MIDI note pitch (`0..=127`, where `60` is Middle C). Optional when `piece` is provided.
    #[serde(default)]
    pub pitch: Option<u8>,
    /// Optional EZdrummer 3 drum piece name (e.g. `"kick"`, `"snare_rimshot"`, `"china"`).
    #[serde(default)]
    pub piece: Option<String>,
    /// MIDI velocity (`1..=127`).
    pub velocity: u8,
    /// Note start position in quarter-note beats.
    pub start_beat: f64,
    /// Note duration in quarter-note beats (must be > 0).
    pub length_beats: f64,
}

/// Parameters for `mutate_midi_notes`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct MutateMidiNotesParams {
    /// MIDI note mutation operation (`add`, `edit`, or `export_midi`).
    pub operation: MidiNotesOp,
    /// Target instrument track name (or MIDI track name for `export_midi`).
    pub track: String,
    /// Notes to insert when `operation` is `add` or `export_midi`.
    pub notes: Option<Vec<MidiNoteInput>>,
    /// Edit action when `operation` is `edit`.
    pub action: Option<MidiNoteEditAction>,
    /// Optional start beat filter for `edit`.
    pub start_beat: Option<f64>,
    /// Optional end beat filter for `edit`.
    pub end_beat: Option<f64>,
    /// Semitone offset for `transpose` (`-48..=48`).
    pub semitones: Option<i8>,
    /// Velocity value (`1..=127`) or delta for `velocity`.
    pub velocity: Option<i16>,
    /// Beat offset for `move`.
    pub delta_beats: Option<f64>,
    /// Grid step in beats (e.g. `0.25` for 16th notes) for `quantize` or `fixed_length`.
    pub grid_beats: Option<f64>,
    /// Normalized strength (`0.0..=1.0`) for `quantize` or `humanize`.
    pub amount: Option<f64>,
    /// Output `.mid` file path (required for `export_midi`).
    pub output_path: Option<String>,
    /// Pulses per quarter note for `export_midi` (default `480`).
    pub ppqn: Option<u16>,
    /// Zero-indexed MIDI channel for `export_midi` (`0..=15`, default `9` = Channel 10 Drums).
    pub channel: Option<u8>,
    /// Dynamic tempo map events for `export_midi`.
    pub tempo_map: Option<Vec<MidiTempoInput>>,
    /// Time signature change events for `export_midi`.
    pub time_signatures: Option<Vec<MidiTimeSigInput>>,
    /// Source `.mid` file path for `replace_midi`.
    pub midi_path: Option<String>,
    /// Optional beat offset added to all notes during `replace_midi` (default `0.0`).
    pub offset_beats: Option<f64>,
    /// Optional 1-based start bar for `replace_midi` (e.g. `4` for bar 4.1.1; sets `offset_beats` if omitted).
    pub start_bar: Option<u32>,
    /// Optional 1-based end bar for `replace_midi` delete range.
    pub end_bar: Option<u32>,
    /// Optional `.song` path to route `replace_midi` through Plane 2 offline UBJSON `.musicx` editing (2PC CoW, no UI focus required).
    pub song_path: Option<String>,
    /// Optional explicit `Performances/*.musicx` entry inside `song_path` (auto-detected if omitted).
    pub musicx_entry: Option<String>,
    /// When `song_path == output_path`, create a `.bak` backup before overwriting (default `false`).
    pub overwrite_with_backup: Option<bool>,
    /// Response format (`concise`, `detailed`, or `toon`).
    pub response_format: Option<ResponseFormat>,
}

// =============================================================================
// 13. mutate_midi_cc
// =============================================================================

/// Operation selector for `mutate_midi_cc`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum MidiCcOp {
    /// Write explicit MIDI CC or Pitch Bend points.
    WritePoints,
    /// Generate and apply a parametric curve (`ramp_linear`, `ramp_exp`, `ramp_log`, `ramp_s_curve`, `vibrato`, `scoop`, `fall`).
    ApplyShape,
    /// Clear controller points in `[start_beat, end_beat]` for a lane.
    Clear,
}

/// Parametric curve shape for `mutate_midi_cc(apply_shape)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CcShapePreset {
    /// Linear ramp from `from_value` to `to_value`.
    RampLinear,
    /// Exponential ramp (`t^2`).
    RampExp,
    /// Logarithmic ramp (`sqrt(t)`).
    RampLog,
    /// Smoothstep S-curve ramp.
    RampSCurve,
    /// Delayed sinusoidal vibrato.
    Vibrato,
    /// Pitch-bend scoop into note starts.
    Scoop,
    /// Pitch-bend fall off note ends.
    Fall,
}

/// Explicit MIDI CC / Pitch Bend point input.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct MidiCcPointInput {
    /// Position in quarter-note beats.
    pub beat: f64,
    /// Normalized value (`0.0..=1.0`), or 7-bit CC (`0..=127`) if `cc_7bit` is provided.
    pub value: Option<f64>,
    /// Optional 7-bit MIDI CC value (`0..=127`) automatically normalized to `[0.0, 1.0]`.
    pub cc_7bit: Option<u8>,
    /// Optional pitch bend offset in semitones (converted using `bend_range`, default ±2).
    pub pitch_bend_semitones: Option<f64>,
}

/// Parameters for `mutate_midi_cc`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct MutateMidiCcParams {
    /// MIDI CC mutation operation (`write_points`, `apply_shape`, or `clear`).
    pub operation: MidiCcOp,
    /// Target instrument track name.
    pub track: String,
    /// Controller number (`0..=127` for MIDI CC, `128` for Pitch Bend).
    pub controller: u16,
    /// Explicit points when `operation` is `write_points`.
    pub points: Option<Vec<MidiCcPointInput>>,
    /// Curve shape preset when `operation` is `apply_shape`.
    pub shape: Option<CcShapePreset>,
    /// Start beat for `apply_shape` or `clear`.
    pub start_beat: Option<f64>,
    /// End beat for `apply_shape` or `clear`.
    pub end_beat: Option<f64>,
    /// Starting normalized value (`0.0..=1.0`) for ramp shapes.
    pub from_value: Option<f64>,
    /// Ending normalized value (`0.0..=1.0`) for ramp shapes.
    pub to_value: Option<f64>,
    /// Resolution step in beats for ramp shapes (default `0.125`).
    pub step_beats: Option<f64>,
    /// Pitch bend range in semitones when converting `pitch_bend_semitones` (default `2.0`).
    pub bend_range: Option<f64>,
    /// Optional `.song` source file path for Plane 2 offline Copy-on-Write UBJSON `.musicx` mutation.
    pub song_path: Option<String>,
    /// Destination `.song` file path when `song_path` is provided (Copy-on-Write, never overwrites source).
    pub output_path: Option<String>,
    /// Response format (`concise`, `detailed`, or `toon`).
    pub response_format: Option<ResponseFormat>,
}

// =============================================================================
// 14. mutate_automation
// =============================================================================

/// Operation selector for `mutate_automation`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum AutomationOp {
    /// Set track automation mode (`off`, `read`, `touch`, `latch`, `write`).
    SetMode,
    /// Write real-time live automation pass during transport playback (destructive; requires MRTR/confirm).
    WriteLive,
    /// Write an offline automation envelope point list to `Envelopes/*.envelopex` (requires MRTR/confirm).
    WriteEnvelopeOffline,
}

/// Studio Pro track automation mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum AutomationMode {
    /// Automation playback disabled.
    Off,
    /// Read existing automation envelopes.
    Read,
    /// Record automation while touching controls, return on release.
    Touch,
    /// Record automation from first touch until transport stop.
    Latch,
    /// Overwrite all automation continuously (destructive).
    Write,
}

/// Single automation envelope point.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct AutomationPointInput {
    /// Position in quarter-note beats.
    pub beat: f64,
    /// Normalized parameter value (`0.0..=1.0`).
    pub value: f64,
}

/// Parameters for `mutate_automation`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct MutateAutomationParams {
    /// Automation operation to perform.
    pub operation: AutomationOp,
    /// Target track or mixer channel name.
    pub channel: String,
    /// Target automation mode when `operation` is `set_mode`.
    pub mode: Option<AutomationMode>,
    /// Automatable parameter name (e.g. `"Volume"`, `"Pan"`, or plugin parameter name).
    pub parameter: Option<String>,
    /// Envelope points for `write_live` or `write_envelope_offline`.
    pub points: Option<Vec<AutomationPointInput>>,
    /// Explicit confirmation flag required for `write_live`, `write_envelope_offline`, or `mode=write`.
    pub confirm: Option<bool>,
    /// Cryptographic MRTR `request_state` token returned by a prior confirmation challenge.
    pub request_state: Option<String>,
    /// Response format (`concise`, `detailed`, or `toon`).
    pub response_format: Option<ResponseFormat>,
}

// =============================================================================
// 15. mutate_arrangement
// =============================================================================

/// Operation selector for `mutate_arrangement`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ArrangementOp {
    /// Add a timeline marker at `beat`.
    AddMarker,
    /// Rename an existing timeline marker.
    RenameMarker,
    /// Delete a timeline marker (destructive; requires MRTR/confirm).
    DeleteMarker,
    /// Create, rename, resize, move, copy, goto, sync, or delete an Arranger Track section.
    SectionEdit,
    /// Add, edit, or delete a Chord Track event.
    ChordEdit,
    /// Set the song key signature (e.g. `"C major"`, `"A minor"`).
    SetKey,
}

/// Sub-action for `mutate_arrangement(section_edit)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SectionAction {
    /// Add a new arranger section.
    Add,
    /// Rename an existing section.
    Rename,
    /// Change section length in beats.
    Resize,
    /// Move section to `target_beat`.
    Move,
    /// Copy section to `target_beat`.
    Copy,
    /// Delete section and optionally its contents (destructive; requires MRTR/confirm).
    Delete,
    /// Jump playhead to section start.
    Goto,
    /// Synchronize arranger sections with markers.
    Sync,
    /// Generate arranger sections automatically from markers.
    FromMarkers,
}

/// Parameters for `mutate_arrangement`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct MutateArrangementParams {
    /// Arrangement mutation operation to perform.
    pub operation: ArrangementOp,
    /// Marker name, section name, chord symbol (e.g. `"Cmaj7"`), or key name (e.g. `"D minor"`).
    pub name: Option<String>,
    /// New name when renaming a marker or section.
    pub new_name: Option<String>,
    /// Position in quarter-note beats.
    pub beat: Option<f64>,
    /// Duration in quarter-note beats for sections or chords.
    pub length_beats: Option<f64>,
    /// Destination beat for `move` or `copy` section actions.
    pub target_beat: Option<f64>,
    /// Sub-action when `operation` is `section_edit`.
    pub section_action: Option<SectionAction>,
    /// Explicit confirmation flag required for `delete_marker` or `section_action=delete`.
    pub confirm: Option<bool>,
    /// Cryptographic MRTR `request_state` token returned by a prior confirmation challenge.
    pub request_state: Option<String>,
    /// Response format (`concise`, `detailed`, or `toon`).
    pub response_format: Option<ResponseFormat>,
}

// =============================================================================
// 16. control_recording
// =============================================================================

/// Operation selector for `control_recording`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RecordingOp {
    /// Configure pre-roll, count-in, auto-punch, loop record mode, and input port.
    Setup,
    /// Start or stop live audio/MIDI recording (destructive/audible; requires MRTR/confirm).
    Record,
    /// Bounce selection in-place or to a new track (`bounce_mode`).
    Bounce,
}

/// Bounce mode for `control_recording(bounce)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum BounceMode {
    /// Replace selected events with rendered audio in place (requires MRTR/confirm).
    InPlace,
    /// Render selected events onto a new audio track non-destructively.
    ToNewTrack,
}

/// Parameters for `control_recording`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ControlRecordingParams {
    /// Recording or bounce operation to execute.
    pub operation: RecordingOp,
    /// Target track name for setup, recording, or bouncing.
    pub track: Option<String>,
    /// Enable/disable auto-punch when `operation` is `setup`.
    pub auto_punch: Option<bool>,
    /// Pre-count bar count (`0..=8`) when `operation` is `setup`.
    pub precount_bars: Option<u8>,
    /// Input port name when `operation` is `setup`.
    pub input_port: Option<String>,
    /// Recording duration limit in seconds when `operation` is `record`.
    pub duration_seconds: Option<f64>,
    /// Bounce mode (`in_place` or `to_new_track`) when `operation` is `bounce`.
    pub bounce_mode: Option<BounceMode>,
    /// Explicit confirmation flag required for `record` and `bounce(in_place)`.
    pub confirm: Option<bool>,
    /// Cryptographic MRTR `request_state` token returned by a prior confirmation challenge.
    pub request_state: Option<String>,
    /// Response format (`concise`, `detailed`, or `toon`).
    pub response_format: Option<ResponseFormat>,
}

// =============================================================================
// 17. control_show_page
// =============================================================================

/// Operation selector for `control_show_page`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ShowPageOp {
    /// Select a Setlist item by name or index.
    SelectSetlist,
    /// Select a Patch by name or index.
    SelectPatch,
    /// Select a live Player by name or index.
    SelectPlayer,
    /// Advance to the next Setlist item or Patch.
    Next,
    /// Step back to the previous Setlist item or Patch.
    Prev,
    /// Enable, disable, or reorder Setlist items.
    ManageItems,
    /// Toggle Show Page Perform mode.
    Perform,
    /// Set Setlist playback mode (`continue`, `stop_at_end`, `loop`).
    PlaybackMode,
}

/// Parameters for `control_show_page`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ControlShowPageParams {
    /// Show Page operation to execute.
    pub operation: ShowPageOp,
    /// Target setlist item, patch, or player name.
    pub name: Option<String>,
    /// Zero-based index for setlist item, patch, or player selection.
    pub index: Option<u32>,
    /// Toggle value for `perform` or item enablement.
    pub enabled: Option<bool>,
    /// Playback mode string (`continue`, `stop_at_end`, `loop`) for `playback_mode`.
    pub mode: Option<String>,
    /// Response format (`concise`, `detailed`, or `toon`).
    pub response_format: Option<ResponseFormat>,
}

// =============================================================================
// 18. edit_song_file
// =============================================================================

/// Operation selector for `edit_song_file` (offline 2PC Copy-on-Write `.song` mutations).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SongFileEditOp {
    /// Surgically edit a mixer channel's gain, pan, mute, routing, or send in `Devices/audiomixer.xml`.
    MixEdit,
    /// Transplant a verified matching-`classID` VST3/native preset from `source_song_path` into `song_path`.
    TransplantPreset,
    /// Patch a top-level XML attribute inside `Song/song.xml` using byte-exact splicing.
    PatchSongAttr,
}

/// Parameters for `edit_song_file`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct EditSongFileParams {
    /// Offline `.song` Copy-on-Write edit operation to perform.
    pub operation: SongFileEditOp,
    /// Input `.song` archive path to read and transform.
    pub song_path: String,
    /// Output `.song` path (strictly Copy-on-Write; creates `.song.bak` if equal to `song_path`).
    pub output_path: String,
    /// Mixer channel label for `mix_edit`.
    pub channel: Option<String>,
    /// Destination bus or FX channel label for `mix_edit` routing or send creation.
    pub target_bus: Option<String>,
    /// Optional send level in dB (`<= +10.0`) when adding/updating a send in `mix_edit`.
    pub send_level_db: Option<f64>,
    /// Whether the send is pre-fader in `mix_edit`.
    pub prefader: Option<bool>,
    /// Optional fader volume in dB for `mix_edit` (splices `gain` attribute).
    pub volume_db: Option<f64>,
    /// Source `.song` archive path when `operation` is `transplant_preset`.
    pub source_song_path: Option<String>,
    /// Source preset entry path inside `source_song_path` (e.g. `Presets/Inserts/Lead.fxpreset`).
    pub source_preset: Option<String>,
    /// Destination preset entry path inside `song_path`.
    pub destination_preset: Option<String>,
    /// Target XML tag name for `patch_song_attr`.
    pub xml_tag: Option<String>,
    /// Target XML attribute name to update for `patch_song_attr`.
    pub xml_attr: Option<String>,
    /// New attribute value for `patch_song_attr`.
    pub xml_value: Option<String>,
    /// Explicit confirmation flag required for all offline `.song` file mutations.
    pub confirm: Option<bool>,
    /// Cryptographic MRTR `request_state` token returned by a prior confirmation challenge.
    pub request_state: Option<String>,
    /// Response format (`concise`, `detailed`, or `toon`).
    pub response_format: Option<ResponseFormat>,
}

#[tool_router(router = write_edit_tool_router, vis = "pub(crate)")]
impl FspMcpServer {
    /// Select, create, split, trim, gain, fade, duplicate, merge, or delete timeline events.
    #[tool(
        name = "mutate_events",
        title = "Mutate Timeline Events",
        description = "Edit audio and MIDI parts/events on the Fender Studio Pro timeline: select, create part, move, clip gain, fade/crossfade, mute, split, trim, merge, duplicate, copy, shared copy, or delete. Deleting events requires confirm=true or MRTR request_state.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    pub(crate) async fn mutate_events(
        &self,
        Parameters(params): Parameters<MutateEventsParams>,
    ) -> CallToolResult {
        let destructive = matches!(params.action, Some(EventEditAction::Delete))
            || matches!(params.operation, EventMutateOp::TimeEdit);
        let op = match params.operation {
            EventMutateOp::Select => "selectEvents",
            EventMutateOp::CreatePart => "createPart",
            EventMutateOp::Edit => "editEvents",
            EventMutateOp::TimeEdit => "timeEdit",
        };
        let args = json!({
            "track": params.track,
            "action": params.action.map(|a| format!("{a:?}").to_lowercase()),
            "startBeat": params.start_beat,
            "endBeat": params.end_beat,
            "targetBeat": params.target_beat,
            "gainDb": params.gain_db,
            "muted": params.muted,
        });

        self.bridge_mutate(BridgeMutation {
            tool: "mutate_events",
            op,
            args,
            destructive,
            confirm: params.confirm,
            request_state: params.request_state.as_deref(),
            timeout: DEFAULT_BRIDGE_TIMEOUT,
            format: params.response_format,
        })
        .await
    }

    /// Add or transform MIDI notes (transpose, velocity, move, quantize, humanize, legato, scale, delete).
    #[tool(
        name = "mutate_midi_notes",
        title = "Mutate MIDI Notes",
        description = "Reversible single-undo MIDI note editing on an instrument track in Fender Studio Pro: insert note lists or transform existing notes via transpose, velocity, move, length, quantize, humanize, legato, fixed length, scale snap, or delete.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    pub(crate) async fn mutate_midi_notes(
        &self,
        Parameters(params): Parameters<MutateMidiNotesParams>,
    ) -> CallToolResult {
        if let Some(notes) = &params.notes {
            for note in notes {
                if note.pitch.is_some_and(|p| p > 127) || note.velocity == 0 || note.velocity > 127
                {
                    return validation_error(
                        format!(
                            "invalid MIDI note (pitch={:?}, velocity={}): pitch must be 0..=127 and velocity 1..=127",
                            note.pitch, note.velocity
                        ),
                        None,
                    );
                }
                if note.pitch.is_none() && note.piece.is_none() {
                    return validation_error(
                        "each MIDI note must specify either 'pitch' or 'piece'",
                        None,
                    );
                }
                if !note.length_beats.is_finite() || note.length_beats <= 0.0 {
                    return validation_error(
                        format!(
                            "note length_beats must be finite and > 0, got {}",
                            note.length_beats
                        ),
                        None,
                    );
                }
            }
        }

        if params.operation == MidiNotesOp::ExportMidi {
            let Some(out_path) = params.output_path.as_deref() else {
                return validation_error(
                    "output_path is required for operation 'export_midi'",
                    None,
                );
            };
            let notes: Vec<fsp_dsp::types::MidiNoteSpec> = params
                .notes
                .unwrap_or_default()
                .into_iter()
                .map(|n| fsp_dsp::types::MidiNoteSpec {
                    pitch: n.pitch,
                    piece: n.piece,
                    start_beat: n.start_beat,
                    duration_beats: n.length_beats,
                    velocity: n.velocity,
                })
                .collect();
            let spec = fsp_dsp::types::MidiExportSpec {
                track_name: Some(params.track),
                ppqn: params.ppqn,
                channel: params.channel,
                tempo_map: params
                    .tempo_map
                    .unwrap_or_default()
                    .into_iter()
                    .map(|t| fsp_dsp::types::MidiTempoEvent {
                        beat: t.beat,
                        bpm: t.bpm,
                    })
                    .collect(),
                time_signatures: params
                    .time_signatures
                    .unwrap_or_default()
                    .into_iter()
                    .map(|ts| fsp_dsp::types::MidiTimeSignatureEvent {
                        beat: ts.beat,
                        numerator: ts.numerator,
                        denominator: ts.denominator,
                    })
                    .collect(),
                notes,
            };
            return match fsp_dsp::smf::write_smf_file(std::path::Path::new(out_path), &spec) {
                Ok(report) => {
                    format_success(&self.state.ccr, &json!(report), params.response_format)
                }
                Err(err) => format_fsp_error(&err),
            };
        }

        if params.operation == MidiNotesOp::ReplaceMidi {
            let offset = params.offset_beats.unwrap_or_else(|| {
                params
                    .start_bar
                    .map_or(0.0, |bar| f64::from(bar.saturating_sub(1)) * 4.0)
            });
            let mut resolved_notes = Vec::new();
            if let Some(midi_path) = params.midi_path.as_deref() {
                let parsed = match fsp_dsp::smf::read_smf_file(std::path::Path::new(midi_path)) {
                    Ok(n) => n,
                    Err(err) => return format_fsp_error(&err),
                };
                for n in parsed {
                    if let Some(pitch) = n.pitch {
                        resolved_notes.push(json!({
                            "pitch": pitch,
                            "velocity": n.velocity,
                            "start_beat": n.start_beat + offset,
                            "length_beats": n.duration_beats,
                        }));
                    }
                }
            } else if let Some(raw_notes) = params.notes {
                for n in raw_notes {
                    let pitch = match (n.pitch, n.piece.as_deref()) {
                        (Some(p), _) => p,
                        (None, Some(piece)) => {
                            let Some(p) = fsp_dsp::smf::resolve_ezdrummer_piece(piece) else {
                                return validation_error(
                                    format!("unknown EZdrummer piece '{piece}'"),
                                    None,
                                );
                            };
                            p
                        }
                        (None, None) => {
                            return validation_error(
                                "each MIDI note must specify 'pitch' or 'piece'",
                                None,
                            );
                        }
                    };
                    resolved_notes.push(json!({
                        "pitch": pitch,
                        "velocity": n.velocity,
                        "start_beat": n.start_beat + offset,
                        "length_beats": n.length_beats,
                    }));
                }
            } else {
                return validation_error(
                    "either midi_path or notes is required for operation 'replace_midi'",
                    None,
                );
            }

            if let Some(song_path) = params.song_path.as_deref() {
                let Some(out_song) = params.output_path.as_deref() else {
                    return validation_error(
                        "output_path is required when routing replace_midi to Plane 2 via song_path",
                        None,
                    );
                };
                // For Plane 2, keep notes relative to 0.0 inside .musicx and place the <MusicEvent> at `offset`.
                let musicx_notes: Vec<fsp_song::midi_events::MusicxNote> = resolved_notes
                    .iter()
                    .filter_map(|n| {
                        Some(fsp_song::midi_events::MusicxNote {
                            pitch: n.get("pitch")?.as_u64()? as u8,
                            velocity: n.get("velocity")?.as_u64()? as u8,
                            start_beats: (n.get("start_beat")?.as_f64()? - offset).max(0.0),
                            length_beats: n.get("length_beats")?.as_f64()?,
                        })
                    })
                    .collect();
                return match fsp_song::midi_events::edit_song_midi_notes(
                    std::path::Path::new(song_path),
                    std::path::Path::new(out_song),
                    params.overwrite_with_backup.unwrap_or(false),
                    params.musicx_entry.as_deref(),
                    Some(params.track.as_str()),
                    Some(offset),
                    fsp_song::midi_events::MidiEventAction::ReplaceNotes,
                    &musicx_notes,
                    params.start_beat,
                    params.end_beat,
                    params.delta_beats,
                ) {
                    Ok(report) => {
                        format_success(&self.state.ccr, &json!(report), params.response_format)
                    }
                    Err(err) => format_fsp_error(&err),
                };
            }

            let start_b = params.start_beat.unwrap_or(0.0);
            let end_b = params.end_beat.unwrap_or_else(|| {
                params
                    .end_bar
                    .map_or(100_000.0, |bar| f64::from(bar.saturating_sub(1)) * 4.0)
            });
            let args = json!({
                "track": params.track,
                "startBeat": start_b,
                "endBeat": end_b,
                "notes": resolved_notes,
            });
            return self
                .bridge_mutate(BridgeMutation {
                    tool: "mutate_midi_notes",
                    op: "replaceMidiNotes",
                    args,
                    destructive: false,
                    confirm: None,
                    request_state: None,
                    timeout: SLOW_BRIDGE_TIMEOUT,
                    format: params.response_format,
                })
                .await;
        }

        let op = match params.operation {
            MidiNotesOp::Add => "addMidiNotes",
            MidiNotesOp::Edit => "editMidiNotes",
            MidiNotesOp::ExportMidi | MidiNotesOp::ReplaceMidi => unreachable!("handled above"),
        };
        let args = json!({
            "track": params.track,
            "notes": params.notes,
            "action": params.action.map(|a| format!("{a:?}").to_lowercase()),
            "startBeat": params.start_beat,
            "endBeat": params.end_beat,
            "semitones": params.semitones,
            "velocity": params.velocity,
            "deltaBeats": params.delta_beats,
            "gridBeats": params.grid_beats,
            "amount": params.amount,
        });

        self.bridge_mutate(BridgeMutation {
            tool: "mutate_midi_notes",
            op,
            args,
            destructive: false,
            confirm: None,
            request_state: None,
            timeout: DEFAULT_BRIDGE_TIMEOUT,
            format: params.response_format,
        })
        .await
    }

    /// Write, shape, or clear MIDI CC (`0..=127`) and Pitch Bend (`128`) controller curves.
    #[tool(
        name = "mutate_midi_cc",
        title = "Mutate MIDI CC and Pitch Bend",
        description = "Write explicit MIDI CC (0..127) or Pitch Bend (128) points, generate parametric ramp/vibrato/scoop/fall curves via fsp-song shapes, or clear controller lanes on an instrument track.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    pub(crate) async fn mutate_midi_cc(
        &self,
        Parameters(params): Parameters<MutateMidiCcParams>,
    ) -> CallToolResult {
        if params.controller > 128 {
            return validation_error(
                format!(
                    "controller must be in 0..=128 (128 = Pitch Bend), got {}",
                    params.controller
                ),
                None,
            );
        }

        let bend_range = params.bend_range.unwrap_or(2.0);
        let generated_points: Option<Vec<CcPoint>> = match params.operation {
            MidiCcOp::WritePoints => {
                let Some(raw_points) = params.points.as_ref() else {
                    return validation_error(
                        "points array is required for operation 'write_points'",
                        None,
                    );
                };
                let mut pts = Vec::with_capacity(raw_points.len());
                for p in raw_points {
                    let norm = if let Some(v) = p.value {
                        v.clamp(0.0, 1.0)
                    } else if let Some(cc) = p.cc_7bit {
                        cc_to_normalized(cc)
                    } else if let Some(semi) = p.pitch_bend_semitones {
                        pitch_bend_semitones_to_normalized(semi, bend_range)
                    } else {
                        return validation_error(
                            "each MIDI CC point must specify value, cc_7bit, or pitch_bend_semitones",
                            None,
                        );
                    };
                    pts.push(CcPoint {
                        beat: p.beat,
                        value: norm,
                    });
                }
                Some(pts)
            }
            MidiCcOp::ApplyShape => {
                let Some(shape) = params.shape else {
                    return validation_error("shape is required for operation 'apply_shape'", None);
                };
                match shape {
                    CcShapePreset::RampLinear
                    | CcShapePreset::RampExp
                    | CcShapePreset::RampLog
                    | CcShapePreset::RampSCurve => {
                        let kind = match shape {
                            CcShapePreset::RampExp => ShapeKind::RampExp,
                            CcShapePreset::RampLog => ShapeKind::RampLog,
                            CcShapePreset::RampSCurve => ShapeKind::RampSCurve,
                            CcShapePreset::RampLinear
                            | CcShapePreset::Vibrato
                            | CcShapePreset::Scoop
                            | CcShapePreset::Fall => ShapeKind::RampLinear,
                        };
                        let from = params.from_value.unwrap_or(0.0);
                        let to = params.to_value.unwrap_or(1.0);
                        let start = params.start_beat.unwrap_or(0.0);
                        let end = params.end_beat.unwrap_or(start + 4.0);
                        let step = params.step_beats.unwrap_or(0.125);
                        match generate_ramp(kind, from, to, start, end, step) {
                            Ok(pts) => Some(pts),
                            Err(err) => return format_fsp_error(&err),
                        }
                    }
                    CcShapePreset::Vibrato | CcShapePreset::Scoop | CcShapePreset::Fall => None,
                }
            }
            MidiCcOp::Clear => None,
        };

        let envelope_id = format!("Control/{}", params.controller);
        let points_vec = generated_points.unwrap_or_default();

        if let Some(src_path) = params.song_path.as_deref() {
            let Some(out_path) = params.output_path.as_deref() else {
                return validation_error(
                    "output_path is required when song_path is provided for Copy-on-Write MIDI CC mutation",
                    Some("pass a new destination .song path (source is never overwritten)"),
                );
            };
            let mut archive = match SongArchive::open(Path::new(src_path)) {
                Ok(a) => a,
                Err(err) => return format_fsp_error(&err),
            };
            let ub_events: Vec<UbValue> = points_vec
                .iter()
                .map(|p| {
                    UbValue::Object(vec![
                        ("start".to_owned(), UbValue::Float(p.beat)),
                        ("value".to_owned(), UbValue::Float(p.value)),
                    ])
                })
                .collect();
            let envelope = UbValue::Object(vec![
                ("identity".to_owned(), UbValue::String(envelope_id.clone())),
                ("events".to_owned(), UbValue::Array(ub_events)),
            ]);
            let musicx_doc = UbValue::Object(vec![
                ("timeFormat".to_owned(), UbValue::Int(2)),
                ("events".to_owned(), UbValue::Array(Vec::new())),
                ("envelopes".to_owned(), UbValue::Array(vec![envelope])),
            ]);
            let encoded = encode_ubjson(&musicx_doc, &["start", "value"]);
            let entry_name = format!("Performances/{}/Part 1.musicx", params.track);
            archive.upsert_deflated(&entry_name, encoded);
            let write_outcome = match archive.write_to(Path::new(out_path), WriteMode::CreateNew) {
                Ok(w) => w,
                Err(err) => return format_fsp_error(&err),
            };
            let canonical = serde_json::to_string(&json!({
                "track": params.track,
                "controller": params.controller,
                "points": points_vec.len(),
                "output_path": out_path,
            }))
            .unwrap_or_else(|_| "{}".to_owned());
            record_audit(&self.state.audit, "mutate_midi_cc", &canonical, "ok");
            let payload = json!({
                "ok": true,
                "plane": "offline_ubjson_cow",
                "track": params.track,
                "controller": params.controller,
                "envelope_identity": envelope_id,
                "entry": entry_name,
                "points_written": points_vec.len(),
                "output_path": write_outcome.path,
            });
            return format_success(&self.state.ccr, &payload, params.response_format);
        }

        // Preview mode (no song_path): return generated curve points and Plane 2 commit guidance.
        let payload = json!({
            "ok": true,
            "plane": "curve_preview",
            "track": params.track,
            "controller": params.controller,
            "envelope_identity": envelope_id,
            "points_count": points_vec.len(),
            "points": points_vec,
            "hint": "SpiderMonkey cannot write MIDI CC live; pass song_path + output_path to commit this UBJSON .musicx curve Copy-on-Write to a .song file.",
        });
        format_success(&self.state.ccr, &payload, params.response_format)
    }

    /// Configure track automation mode or write live/offline automation envelopes.
    #[tool(
        name = "mutate_automation",
        title = "Mutate Track Automation",
        description = "Set track automation mode (off/read/touch/latch/write) or write real-time/offline automation envelopes in Fender Studio Pro. Live/offline writes and Write mode require confirm=true or an MRTR request_state token.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    pub(crate) async fn mutate_automation(
        &self,
        Parameters(params): Parameters<MutateAutomationParams>,
    ) -> CallToolResult {
        let destructive = !matches!(params.operation, AutomationOp::SetMode)
            || matches!(params.mode, Some(AutomationMode::Write));
        let (op, timeout) = match params.operation {
            AutomationOp::SetMode => ("setAutomationMode", DEFAULT_BRIDGE_TIMEOUT),
            AutomationOp::WriteLive => ("writeAutomationLive", SLOW_BRIDGE_TIMEOUT),
            AutomationOp::WriteEnvelopeOffline => ("writeEnvelopeOffline", SLOW_BRIDGE_TIMEOUT),
        };
        let args = json!({
            "channel": params.channel,
            "mode": params.mode.map(|m| format!("{m:?}").to_lowercase()),
            "parameter": params.parameter,
            "points": params.points,
        });

        self.bridge_mutate(BridgeMutation {
            tool: "mutate_automation",
            op,
            args,
            destructive,
            confirm: params.confirm,
            request_state: params.request_state.as_deref(),
            timeout,
            format: params.response_format,
        })
        .await
    }

    /// Manage timeline markers, arranger sections, chord track events, and song key signature.
    #[tool(
        name = "mutate_arrangement",
        title = "Mutate Song Arrangement",
        description = "Add, rename, or delete timeline markers, edit Arranger Track sections, edit Chord Track events, and set the song key signature in Fender Studio Pro. Deletions require confirm=true or MRTR request_state.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    pub(crate) async fn mutate_arrangement(
        &self,
        Parameters(params): Parameters<MutateArrangementParams>,
    ) -> CallToolResult {
        let destructive = matches!(params.operation, ArrangementOp::DeleteMarker)
            || matches!(params.section_action, Some(SectionAction::Delete));
        let op = match params.operation {
            ArrangementOp::AddMarker => "addMarker",
            ArrangementOp::RenameMarker => "renameMarker",
            ArrangementOp::DeleteMarker => "deleteMarker",
            ArrangementOp::SectionEdit => "editSection",
            ArrangementOp::ChordEdit => "editChord",
            ArrangementOp::SetKey => "setKey",
        };
        let args = json!({
            "name": params.name,
            "newName": params.new_name,
            "beat": params.beat,
            "lengthBeats": params.length_beats,
            "targetBeat": params.target_beat,
            "sectionAction": params.section_action.map(|s| format!("{s:?}").to_lowercase()),
        });

        self.bridge_mutate(BridgeMutation {
            tool: "mutate_arrangement",
            op,
            args,
            destructive,
            confirm: params.confirm,
            request_state: params.request_state.as_deref(),
            timeout: DEFAULT_BRIDGE_TIMEOUT,
            format: params.response_format,
        })
        .await
    }

    /// Configure recording setup, trigger live recording, or bounce tracks/selections.
    #[tool(
        name = "control_recording",
        title = "Control Recording and Bounce",
        description = "Configure recording setup (auto-punch, pre-count, input port), trigger live recording, or bounce events in-place or to a new track in Fender Studio Pro. Live recording and in-place bounces require confirm=true or MRTR request_state.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    pub(crate) async fn control_recording(
        &self,
        Parameters(params): Parameters<ControlRecordingParams>,
    ) -> CallToolResult {
        let destructive = matches!(params.operation, RecordingOp::Record)
            || (matches!(params.operation, RecordingOp::Bounce)
                && matches!(params.bounce_mode, Some(BounceMode::InPlace) | None));
        let (op, timeout) = match params.operation {
            RecordingOp::Setup => ("recordingSetup", DEFAULT_BRIDGE_TIMEOUT),
            RecordingOp::Record => ("record", SLOW_BRIDGE_TIMEOUT),
            RecordingOp::Bounce => ("bounce", SLOW_BRIDGE_TIMEOUT),
        };
        let args = json!({
            "track": params.track,
            "autoPunch": params.auto_punch,
            "precountBars": params.precount_bars,
            "inputPort": params.input_port,
            "durationSeconds": params.duration_seconds,
            "bounceMode": params.bounce_mode.map(|b| format!("{b:?}").to_lowercase()),
        });

        self.bridge_mutate(BridgeMutation {
            tool: "control_recording",
            op,
            args,
            destructive,
            confirm: params.confirm,
            request_state: params.request_state.as_deref(),
            timeout,
            format: params.response_format,
        })
        .await
    }

    /// Control Fender Studio Pro Show Page setlists, patches, players, and perform mode.
    #[tool(
        name = "control_show_page",
        title = "Control Show Page",
        description = "Reversible live performance control for Fender Studio Pro's Show Page: select setlist items, patches, or players, step next/previous, manage setlist items, toggle Perform mode, and set playback mode.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    pub(crate) async fn control_show_page(
        &self,
        Parameters(params): Parameters<ControlShowPageParams>,
    ) -> CallToolResult {
        let op = match params.operation {
            ShowPageOp::SelectSetlist => "showSelectSetlist",
            ShowPageOp::SelectPatch => "showSelectPatch",
            ShowPageOp::SelectPlayer => "showSelectPlayer",
            ShowPageOp::Next => "showNext",
            ShowPageOp::Prev => "showPrev",
            ShowPageOp::ManageItems => "showManageItems",
            ShowPageOp::Perform => "showPerform",
            ShowPageOp::PlaybackMode => "showPlaybackMode",
        };
        let args = json!({
            "name": params.name,
            "index": params.index,
            "enabled": params.enabled,
            "mode": params.mode,
        });

        self.bridge_mutate(BridgeMutation {
            tool: "control_show_page",
            op,
            args,
            destructive: false,
            confirm: None,
            request_state: None,
            timeout: DEFAULT_BRIDGE_TIMEOUT,
            format: params.response_format,
        })
        .await
    }

    /// Perform guarded offline Copy-on-Write edits on `.song` archives (mix routing/sends, preset transplant, XML splice).
    #[tool(
        name = "edit_song_file",
        title = "Edit Offline Song File",
        description = "Offline Copy-on-Write mutation of Studio Pro .song archives using byte-exact XML splicing and VST3 classID-verified preset transplanting via atomic staging. Always requires confirm=true or an MRTR request_state token.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    pub(crate) async fn edit_song_file(
        &self,
        Parameters(params): Parameters<EditSongFileParams>,
    ) -> CallToolResult {
        let canonical = serde_json::to_string(&json!({
            "operation": format!("{:?}", params.operation),
            "song_path": params.song_path,
            "output_path": params.output_path,
            "channel": params.channel,
            "target_bus": params.target_bus,
            "source_song_path": params.source_song_path,
            "source_preset": params.source_preset,
            "destination_preset": params.destination_preset,
        }))
        .unwrap_or_else(|_| "{}".to_owned());

        if let Err(veto) = enforce_destructive_gate(
            &self.state.mrtr,
            "edit_song_file",
            &canonical,
            params.confirm,
            params.request_state.as_deref(),
        ) {
            record_audit(&self.state.audit, "edit_song_file", &canonical, "mrtr_veto");
            return veto;
        }

        let outcome = match params.operation {
            SongFileEditOp::MixEdit => apply_offline_mix_edit(&params),
            SongFileEditOp::TransplantPreset => apply_offline_preset_transplant(&params),
            SongFileEditOp::PatchSongAttr => apply_offline_song_attr_patch(&params),
        };

        match outcome {
            Ok(payload) => {
                record_audit(&self.state.audit, "edit_song_file", &canonical, "ok");
                format_success(&self.state.ccr, &payload, params.response_format)
            }
            Err(err) => {
                record_audit(&self.state.audit, "edit_song_file", &canonical, "error");
                format_fsp_error(&err)
            }
        }
    }
}

fn apply_offline_mix_edit(
    params: &EditSongFileParams,
) -> fsp_core::error::Result<serde_json::Value> {
    let channel = params
        .channel
        .as_deref()
        .ok_or_else(|| fsp_core::error::FspError::validation("channel is required for mix_edit"))?;
    let src_path = Path::new(&params.song_path);
    let out_path = Path::new(&params.output_path);

    let mut archive = SongArchive::open(src_path)?;
    let mut mixer_xml = archive.text("Devices/audiomixer.xml")?.ok_or_else(|| {
        fsp_core::error::FspError::not_found("Devices/audiomixer.xml not found in .song archive")
    })?;

    let mut applied = Vec::new();
    if let Some(target_bus) = params.target_bus.as_deref() {
        if params.send_level_db.is_some() || params.prefader.is_some() {
            mixer_xml = add_send_to_audiomixer_xml(
                &mixer_xml,
                channel,
                target_bus,
                params.send_level_db,
                params.prefader.unwrap_or(false),
            )?;
            applied.push(format!("send:{channel}->{target_bus}"));
        } else {
            mixer_xml = route_channel_in_audiomixer_xml(&mixer_xml, channel, target_bus)?;
            applied.push(format!("route:{channel}->{target_bus}"));
        }
    }
    if let Some(vol_db) = params.volume_db {
        if !vol_db.is_finite() || vol_db > 12.0 {
            return Err(fsp_core::error::FspError::validation(
                "volume_db must be finite and <= +12.0 dB",
            ));
        }
        let linear = 10_f64.powf(vol_db / 20.0);
        mixer_xml = splice_tag_attribute(
            &mixer_xml,
            "AudioTrackChannel",
            Some(("label", channel)),
            "gain",
            &format!("{linear:.6}"),
        )?;
        applied.push(format!("volume_db:{vol_db}"));
    }

    archive.set_text("Devices/audiomixer.xml", &mixer_xml)?;
    let mode = if out_path == src_path {
        WriteMode::OverwriteWithBackup
    } else {
        WriteMode::CreateNew
    };
    let written = archive.write_to(out_path, mode)?;
    Ok(json!({
        "ok": true,
        "output_path": written.path,
        "backup_path": written.backup,
        "applied": applied,
    }))
}

fn apply_offline_preset_transplant(
    params: &EditSongFileParams,
) -> fsp_core::error::Result<serde_json::Value> {
    let src_song = params.source_song_path.as_deref().ok_or_else(|| {
        fsp_core::error::FspError::validation("source_song_path is required for transplant_preset")
    })?;
    let src_preset = params.source_preset.as_deref().ok_or_else(|| {
        fsp_core::error::FspError::validation("source_preset is required for transplant_preset")
    })?;
    let dst_preset = params.destination_preset.as_deref().ok_or_else(|| {
        fsp_core::error::FspError::validation(
            "destination_preset is required for transplant_preset",
        )
    })?;
    let res = transplant_preset(
        Path::new(src_song),
        Path::new(&params.song_path),
        Path::new(&params.output_path),
        src_preset,
        dst_preset,
    )?;
    Ok(json!(res))
}

fn apply_offline_song_attr_patch(
    params: &EditSongFileParams,
) -> fsp_core::error::Result<serde_json::Value> {
    let tag = params.xml_tag.as_deref().ok_or_else(|| {
        fsp_core::error::FspError::validation("xml_tag is required for patch_song_attr")
    })?;
    let attr = params.xml_attr.as_deref().ok_or_else(|| {
        fsp_core::error::FspError::validation("xml_attr is required for patch_song_attr")
    })?;
    let val = params.xml_value.as_deref().ok_or_else(|| {
        fsp_core::error::FspError::validation("xml_value is required for patch_song_attr")
    })?;

    let src_path = Path::new(&params.song_path);
    let out_path = Path::new(&params.output_path);
    let mut archive = SongArchive::open(src_path)?;
    let song_xml = archive.text("Song/song.xml")?.ok_or_else(|| {
        fsp_core::error::FspError::not_found("Song/song.xml not found in .song archive")
    })?;
    let updated = splice_tag_attribute(&song_xml, tag, None, attr, val)?;
    archive.set_text("Song/song.xml", &updated)?;
    let mode = if out_path == src_path {
        WriteMode::OverwriteWithBackup
    } else {
        WriteMode::CreateNew
    };
    let written = archive.write_to(out_path, mode)?;
    Ok(json!({
        "ok": true,
        "output_path": written.path,
        "backup_path": written.backup,
        "patched": format!("<{tag} {attr}=\"{val}\">"),
    }))
}
