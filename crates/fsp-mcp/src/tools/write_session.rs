//! 5 Live Session, Transport, Track, Mixer, and Plugin mutation tools (`readOnlyHint = false`).

use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use rmcp::{tool, tool_router};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;

use crate::response::{ResponseFormat, validation_error};
use crate::server::{BridgeMutation, DEFAULT_BRIDGE_TIMEOUT, FspMcpServer, SLOW_BRIDGE_TIMEOUT};

// =============================================================================
// 6. control_transport
// =============================================================================

/// Operation selector for `control_transport`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TransportOp {
    /// Start playback from the current cursor position.
    Play,
    /// Stop playback.
    Stop,
    /// Toggle play/stop state.
    TogglePlay,
    /// Rewind the playhead by `bars` or a default step.
    Rewind,
    /// Fast-forward the playhead by `bars` or a default step.
    Forward,
    /// Return playhead to zero (bar 1 beat 1).
    Rtz,
    /// Set the song master tempo in BPM (`20.0..=400.0`).
    SetTempo,
    /// Insert or edit a tempo map point at a specific beat.
    TempoEdit,
    /// Move the playhead to `beat`, `bar`, or `seconds`.
    SetPosition,
    /// Configure loop locators (`loop_start`, `loop_end`, and `loop_enabled`).
    SetLoop,
    /// Set the time signature numerator and denominator.
    TimeSignature,
    /// Enable, disable, or set click volume on the metronome.
    Metronome,
}

/// Parameters for `control_transport`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ControlTransportParams {
    /// Transport control operation to perform.
    pub operation: TransportOp,
    /// Tempo in beats per minute (`20.0..=400.0`) for `set_tempo` or `tempo_edit`.
    pub bpm: Option<f64>,
    /// Target position in quarter-note beats for `set_position` or `tempo_edit`.
    pub beat: Option<f64>,
    /// Target 1-based bar number for `set_position`, `rewind`, or `forward`.
    pub bar: Option<u32>,
    /// Target position in seconds for `set_position`.
    pub seconds: Option<f64>,
    /// Loop start position in beats for `set_loop`.
    pub loop_start: Option<f64>,
    /// Loop end position in beats for `set_loop`.
    pub loop_end: Option<f64>,
    /// Toggle loop or metronome active state.
    pub enabled: Option<bool>,
    /// Time signature numerator (e.g. `4`, `3`, `6`) for `time_signature`.
    pub numerator: Option<u32>,
    /// Time signature denominator (e.g. `4`, `8`) for `time_signature`.
    pub denominator: Option<u32>,
    /// Response format (`concise`, `detailed`, or `toon`).
    pub response_format: Option<ResponseFormat>,
}

// =============================================================================
// 7. manage_session
// =============================================================================

/// Operation selector for `manage_session`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SessionManageOp {
    /// Save the active song in Studio Pro.
    Save,
    /// Save a new numbered version of the active song.
    SaveNewVersion,
    /// Undo the last edit in Studio Pro (applies settle guard).
    Undo,
    /// Redo the last undone edit in Studio Pro (applies settle guard).
    Redo,
    /// Reload the active `.song` from disk (destructive: discards unsaved changes; requires MRTR/confirm).
    ReloadSong,
    /// Execute a named Studio Pro UI command by `category` and `name` (requires MRTR/confirm).
    RunCommand,
    /// Execute a Studio Pro user macro by `name` (requires MRTR/confirm).
    RunMacro,
}

/// Parameters for `manage_session`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ManageSessionParams {
    /// Session management operation to execute.
    pub operation: SessionManageOp,
    /// Command category (e.g. `"Transport"`, `"Edit"`) when `operation` is `run_command`.
    pub category: Option<String>,
    /// Command or macro name when `operation` is `run_command` or `run_macro`.
    pub name: Option<String>,
    /// Optional song file path to reload when `operation` is `reload_song`.
    pub song_path: Option<String>,
    /// Explicit confirmation flag required for destructive operations (`reload_song`, `run_command`, `run_macro`).
    pub confirm: Option<bool>,
    /// Cryptographic MRTR `request_state` token returned by a prior confirmation challenge.
    pub request_state: Option<String>,
    /// Response format (`concise`, `detailed`, or `toon`).
    pub response_format: Option<ResponseFormat>,
}

// =============================================================================
// 8. mutate_tracks
// =============================================================================

/// Operation selector for `mutate_tracks`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TrackMutateOp {
    /// Add one or more audio, instrument, or automation tracks.
    Add,
    /// Add an instrument track pre-loaded with a virtual instrument plugin.
    AddInstrument,
    /// Add a Bus, FX, or VCA channel.
    AddBusVca,
    /// Select a track by name or index.
    Select,
    /// Toggle track state (`arm`, `monitor`, `mute`, `solo`, `hide`, `duplicate`, `show_all`).
    State,
    /// Edit track properties (`rename`, `color`, `move`, `route`, `folder`, `delay`, `set_instrument`, `remove`).
    Edit,
    /// Manage comping takes and layers on a track.
    Takes,
}

/// Track creation type for `mutate_tracks(add)` and `add_bus_vca`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TrackKind {
    /// Mono or stereo audio track.
    Audio,
    /// Virtual instrument / MIDI track.
    Instrument,
    /// Automation-only track.
    Automation,
    /// Folder track container.
    Folder,
    /// Group Bus channel.
    Bus,
    /// Effects return channel.
    Fx,
    /// VCA fader channel.
    Vca,
}

/// Sub-action for `mutate_tracks(state)` or `mutate_tracks(edit)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TrackAction {
    /// Record-arm toggle.
    Arm,
    /// Input monitor toggle.
    Monitor,
    /// Mute toggle.
    Mute,
    /// Solo toggle.
    Solo,
    /// Hide track toggle.
    Hide,
    /// Duplicate the target track.
    Duplicate,
    /// Unhide all tracks.
    ShowAll,
    /// Rename track to `new_name`.
    Rename,
    /// Set track hex color (`#RRGGBB`).
    Color,
    /// Reorder track to `target_index`.
    Move,
    /// Route track output to `destination` bus.
    Route,
    /// Pack track into folder `destination`.
    Folder,
    /// Set track playback delay in milliseconds (`delay_ms`).
    Delay,
    /// Assign virtual instrument `instrument` to track.
    SetInstrument,
    /// Permanently remove the track (destructive; requires MRTR/confirm).
    Remove,
}

/// Parameters for `mutate_tracks`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct MutateTracksParams {
    /// Track mutation operation to execute.
    pub operation: TrackMutateOp,
    /// Target track name (or name for newly created track).
    pub track: Option<String>,
    /// Track kind when creating tracks (`audio`, `instrument`, `bus`, `fx`, `vca`, `folder`, `automation`).
    pub kind: Option<TrackKind>,
    /// Sub-action when `operation` is `state` or `edit`.
    pub action: Option<TrackAction>,
    /// New name for `rename` action.
    pub new_name: Option<String>,
    /// Hex color string (e.g. `"#3A86FF"`) for `color` action or new track creation.
    pub color: Option<String>,
    /// Boolean value for state toggles (`arm`, `monitor`, `mute`, `solo`, `hide`).
    pub value: Option<bool>,
    /// Destination bus or folder name for `route` / `folder`.
    pub destination: Option<String>,
    /// Virtual instrument name or `classID` for `add_instrument` / `set_instrument`.
    pub instrument: Option<String>,
    /// Track delay in milliseconds for `delay` action.
    pub delay_ms: Option<f64>,
    /// Zero-based destination track index for `move` action.
    pub target_index: Option<u32>,
    /// Number of tracks to create for `add` (default 1).
    pub count: Option<u32>,
    /// Explicit confirmation flag required when `action` is `remove`.
    pub confirm: Option<bool>,
    /// Cryptographic MRTR `request_state` token returned by a prior confirmation challenge.
    pub request_state: Option<String>,
    /// Response format (`concise`, `detailed`, or `toon`).
    pub response_format: Option<ResponseFormat>,
}

// =============================================================================
// 9. mutate_mixer
// =============================================================================

/// Operation selector for `mutate_mixer`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum MixerMutateOp {
    /// Set channel fader volume (dB), pan, mute, solo, arm, monitor, or InputFX bypass.
    SetChannel,
    /// Configure channel panner mode and stereo/dual-pan width parameters.
    SetPanner,
    /// Adjust an existing send slot's level (dB), pre-fader, or bypass state.
    SetSend,
    /// Create a new auxiliary send from `channel` to `target_bus`.
    AddFxSend,
    /// Route a channel's output to an existing bus or Main output.
    RouteExistingBus,
    /// Assign channel hardware audio/MIDI input or output port.
    SetIo,
    /// Save a named mixer snapshot for safe A/B rollback.
    SnapshotSave,
    /// Restore a previously saved named mixer snapshot.
    SnapshotRestore,
}

/// Parameters for `mutate_mixer`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct MutateMixerParams {
    /// Mixer mutation operation to perform.
    pub operation: MixerMutateOp,
    /// Target mixer channel name (required for channel/send/routing operations).
    pub channel: Option<String>,
    /// Volume or send level in decibels (e.g. `-6.0`, `0.0`).
    pub level_db: Option<f64>,
    /// Stereo pan position in `[-1.0, 1.0]` (`0.0` = center).
    pub pan: Option<f64>,
    /// Mute state override.
    pub mute: Option<bool>,
    /// Solo state override.
    pub solo: Option<bool>,
    /// Pre-fader flag for send operations.
    pub prefader: Option<bool>,
    /// Bypass flag for send or InputFX operations.
    pub bypass: Option<bool>,
    /// Send slot index (`0`-based) for `set_send`.
    pub send_slot: Option<u32>,
    /// Destination bus or FX channel name for `add_fx_send` or `route_existing_bus`.
    pub target_bus: Option<String>,
    /// Panner mode name (`stereo`, `dual`, `binaural`) for `set_panner`.
    pub panner_mode: Option<String>,
    /// Stereo width factor (`0.0..=2.0`) for `set_panner`.
    pub width: Option<f64>,
    /// Hardware I/O port name for `set_io`.
    pub io_port: Option<String>,
    /// Snapshot identifier for `snapshot_save` or `snapshot_restore`.
    pub snapshot_name: Option<String>,
    /// Response format (`concise`, `detailed`, or `toon`).
    pub response_format: Option<ResponseFormat>,
}

// =============================================================================
// 10. mutate_plugins
// =============================================================================

/// Operation selector for `mutate_plugins`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PluginMutateOp {
    /// Insert an audio effect plugin into a channel's insert rack (applies 1500ms settle guard).
    AddInsert,
    /// Bypass or un-bypass an insert plugin slot.
    BypassInsert,
    /// Insert a MIDI Note FX plugin on an instrument track (applies settle guard).
    AddNoteFx,
    /// Remove a MIDI Note FX plugin slot from an instrument track.
    RemoveNoteFx,
    /// Set a normalized (`0.0..=1.0`) parameter value on an insert plugin slot.
    SetParam,
    /// Set a normalized (`0.0..=1.0`) parameter value on a track's virtual instrument.
    SetInstrumentParam,
    /// Load a named preset or sound patch onto a plugin or virtual instrument.
    LoadSounds,
    /// Save a plugin state snapshot.
    SnapshotSave,
    /// Restore a saved plugin state snapshot.
    SnapshotRestore,
}

/// Parameters for `mutate_plugins`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct MutatePluginsParams {
    /// Plugin mutation operation to execute.
    pub operation: PluginMutateOp,
    /// Target mixer channel or instrument track name.
    pub channel: String,
    /// Plugin display name or VST3 `classID` (for `add_insert`, `add_note_fx`).
    pub plugin: Option<String>,
    /// Zero-based insert or Note FX slot index.
    pub slot: Option<u32>,
    /// Bypass state when `operation` is `bypass_insert`.
    pub bypass: Option<bool>,
    /// Automatable parameter name or index when setting plugin/instrument parameters.
    pub param_name: Option<String>,
    /// Normalized parameter value (`0.0..=1.0`).
    pub value: Option<f64>,
    /// Preset or sound patch name when `operation` is `load_sounds`.
    pub preset_name: Option<String>,
    /// Snapshot name for `snapshot_save` or `snapshot_restore`.
    pub snapshot_name: Option<String>,
    /// Response format (`concise`, `detailed`, or `toon`).
    pub response_format: Option<ResponseFormat>,
}

#[tool_router(router = write_session_tool_router, vis = "pub(crate)")]
impl FspMcpServer {
    /// Control playback transport, tempo, loop locators, time signature, and metronome.
    #[tool(
        name = "control_transport",
        title = "Control Studio Pro Transport",
        description = "Reversible live transport control for Fender Studio Pro: play, stop, toggle playback, rewind/forward/RTZ, set tempo or tempo map points, move playhead, configure loop range, time signature, and metronome.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    pub(crate) async fn control_transport(
        &self,
        Parameters(params): Parameters<ControlTransportParams>,
    ) -> CallToolResult {
        if let Some(bpm) = params.bpm
            && (!bpm.is_finite() || !(20.0..=400.0).contains(&bpm))
        {
            return validation_error(
                format!("bpm must be finite and in [20.0, 400.0], got {bpm}"),
                None,
            );
        }

        let op = match params.operation {
            TransportOp::Play => "play",
            TransportOp::Stop => "stop",
            TransportOp::TogglePlay => "togglePlay",
            TransportOp::Rewind => "rewind",
            TransportOp::Forward => "forward",
            TransportOp::Rtz => "rtz",
            TransportOp::SetTempo => "setTempo",
            TransportOp::TempoEdit => "tempoEdit",
            TransportOp::SetPosition => "setPosition",
            TransportOp::SetLoop => "setLoop",
            TransportOp::TimeSignature => "setTimeSignature",
            TransportOp::Metronome => "setMetronome",
        };

        let args = json!({
            "bpm": params.bpm,
            "beat": params.beat,
            "bar": params.bar,
            "seconds": params.seconds,
            "loopStart": params.loop_start,
            "loopEnd": params.loop_end,
            "enabled": params.enabled,
            "numerator": params.numerator,
            "denominator": params.denominator,
        });

        self.bridge_mutate(BridgeMutation {
            tool: "control_transport",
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

    /// Save, version, undo/redo, reload song, or execute Studio Pro commands and macros.
    #[tool(
        name = "manage_session",
        title = "Manage Studio Pro Session",
        description = "Manage active Fender Studio Pro session lifecycle: save, save new version, undo/redo (with settle guard), reload song from disk, or run Studio Pro UI commands and user macros. Destructive operations require confirm=true or MRTR request_state.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    pub(crate) async fn manage_session(
        &self,
        Parameters(params): Parameters<ManageSessionParams>,
    ) -> CallToolResult {
        let (op, destructive, timeout) = match params.operation {
            SessionManageOp::Save => ("save", false, SLOW_BRIDGE_TIMEOUT),
            SessionManageOp::SaveNewVersion => ("saveNewVersion", false, SLOW_BRIDGE_TIMEOUT),
            SessionManageOp::Undo => ("undo", false, DEFAULT_BRIDGE_TIMEOUT),
            SessionManageOp::Redo => ("redo", false, DEFAULT_BRIDGE_TIMEOUT),
            SessionManageOp::ReloadSong => ("reloadSong", true, SLOW_BRIDGE_TIMEOUT),
            SessionManageOp::RunCommand => ("runCommand", true, DEFAULT_BRIDGE_TIMEOUT),
            SessionManageOp::RunMacro => ("runMacro", true, SLOW_BRIDGE_TIMEOUT),
        };

        if matches!(params.operation, SessionManageOp::RunCommand)
            && (params.category.is_none() || params.name.is_none())
        {
            return validation_error(
                "both category and name are required for operation 'run_command'",
                Some("use inspect_session(list_commands) to discover valid category/name pairs"),
            );
        }
        if matches!(params.operation, SessionManageOp::RunMacro) && params.name.is_none() {
            return validation_error(
                "name is required for operation 'run_macro'",
                Some("use inspect_session(list_macros) to discover available macros"),
            );
        }

        let args = json!({
            "operation": op,
            "category": params.category,
            "name": params.name,
            "songPath": params.song_path,
        });

        self.bridge_mutate(BridgeMutation {
            tool: "manage_session",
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

    /// Create, select, toggle state, reorder, route, rename, color, or remove tracks.
    #[tool(
        name = "mutate_tracks",
        title = "Mutate Studio Pro Tracks",
        description = "Create, select, duplicate, rename, color, route, pack into folders, adjust delay, manage takes, or remove tracks in Fender Studio Pro. Removing a track requires confirm=true or an MRTR request_state token.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    pub(crate) async fn mutate_tracks(
        &self,
        Parameters(params): Parameters<MutateTracksParams>,
    ) -> CallToolResult {
        let is_remove = matches!(params.action, Some(TrackAction::Remove));
        let (op, timeout) = match params.operation {
            TrackMutateOp::Add => ("addTrack", DEFAULT_BRIDGE_TIMEOUT),
            TrackMutateOp::AddInstrument => ("addInstrumentTrack", SLOW_BRIDGE_TIMEOUT),
            TrackMutateOp::AddBusVca => ("addBusVca", DEFAULT_BRIDGE_TIMEOUT),
            TrackMutateOp::Select => ("selectTrack", DEFAULT_BRIDGE_TIMEOUT),
            TrackMutateOp::State => ("trackState", DEFAULT_BRIDGE_TIMEOUT),
            TrackMutateOp::Edit => ("editTrack", DEFAULT_BRIDGE_TIMEOUT),
            TrackMutateOp::Takes => ("trackTakes", DEFAULT_BRIDGE_TIMEOUT),
        };

        let args = json!({
            "track": params.track,
            "kind": params.kind.map(|k| format!("{k:?}").to_lowercase()),
            "action": params.action.map(|a| format!("{a:?}").to_lowercase()),
            "newName": params.new_name,
            "color": params.color,
            "value": params.value,
            "destination": params.destination,
            "instrument": params.instrument,
            "delayMs": params.delay_ms,
            "targetIndex": params.target_index,
            "count": params.count,
        });

        self.bridge_mutate(BridgeMutation {
            tool: "mutate_tracks",
            op,
            args,
            destructive: is_remove,
            confirm: params.confirm,
            request_state: params.request_state.as_deref(),
            timeout,
            format: params.response_format,
        })
        .await
    }

    /// Adjust live mixer faders, pan, mutes, sends, bus routing, hardware I/O, and mixer snapshots.
    #[tool(
        name = "mutate_mixer",
        title = "Mutate Studio Pro Mixer",
        description = "Reversible live mixer mutations in Fender Studio Pro: adjust channel volume/pan/mute/solo, configure panners, edit or add FX sends, route channels to existing buses, assign I/O ports, and save/restore mixer snapshots.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    pub(crate) async fn mutate_mixer(
        &self,
        Parameters(params): Parameters<MutateMixerParams>,
    ) -> CallToolResult {
        if let Some(pan) = params.pan
            && (!pan.is_finite() || !(-1.0..=1.0).contains(&pan))
        {
            return validation_error(
                format!("pan must be finite and in [-1.0, 1.0], got {pan}"),
                None,
            );
        }

        let op = match params.operation {
            MixerMutateOp::SetChannel => "setChannel",
            MixerMutateOp::SetPanner => "setPanner",
            MixerMutateOp::SetSend => "setSend",
            MixerMutateOp::AddFxSend => "addFxSend",
            MixerMutateOp::RouteExistingBus => "routeExistingBus",
            MixerMutateOp::SetIo => "setIO",
            MixerMutateOp::SnapshotSave => "snapshotSave",
            MixerMutateOp::SnapshotRestore => "snapshotRestore",
        };

        let args = json!({
            "channel": params.channel,
            "levelDb": params.level_db,
            "pan": params.pan,
            "mute": params.mute,
            "solo": params.solo,
            "prefader": params.prefader,
            "bypass": params.bypass,
            "sendSlot": params.send_slot,
            "targetBus": params.target_bus,
            "pannerMode": params.panner_mode,
            "width": params.width,
            "ioPort": params.io_port,
            "snapshotName": params.snapshot_name,
        });

        self.bridge_mutate(BridgeMutation {
            tool: "mutate_mixer",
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

    /// Insert, bypass, parameterize, or load presets on audio plugins, Note FX, and virtual instruments.
    #[tool(
        name = "mutate_plugins",
        title = "Mutate Studio Pro Plugins",
        description = "Reversible plugin and instrument mutations in Fender Studio Pro: insert/bypass audio inserts and Note FX (with automatic 1500ms settle guards), set normalized plugin or instrument parameters, load presets/sounds, and manage plugin snapshots.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    pub(crate) async fn mutate_plugins(
        &self,
        Parameters(params): Parameters<MutatePluginsParams>,
    ) -> CallToolResult {
        if let Some(val) = params.value
            && (!val.is_finite() || !(0.0..=1.0).contains(&val))
        {
            return validation_error(
                format!("normalized plugin parameter value must be in [0.0, 1.0], got {val}"),
                None,
            );
        }

        let (op, timeout) = match params.operation {
            PluginMutateOp::AddInsert => ("addInsert", SLOW_BRIDGE_TIMEOUT),
            PluginMutateOp::BypassInsert => ("bypassInsert", DEFAULT_BRIDGE_TIMEOUT),
            PluginMutateOp::AddNoteFx => ("addNoteFx", SLOW_BRIDGE_TIMEOUT),
            PluginMutateOp::RemoveNoteFx => ("removeNoteFx", DEFAULT_BRIDGE_TIMEOUT),
            PluginMutateOp::SetParam => ("setPluginParam", DEFAULT_BRIDGE_TIMEOUT),
            PluginMutateOp::SetInstrumentParam => ("setInstrumentParam", DEFAULT_BRIDGE_TIMEOUT),
            PluginMutateOp::LoadSounds => ("loadSounds", SLOW_BRIDGE_TIMEOUT),
            PluginMutateOp::SnapshotSave => ("pluginSnapshotSave", DEFAULT_BRIDGE_TIMEOUT),
            PluginMutateOp::SnapshotRestore => ("pluginSnapshotRestore", DEFAULT_BRIDGE_TIMEOUT),
        };

        let args = json!({
            "channel": params.channel,
            "plugin": params.plugin,
            "slot": params.slot,
            "bypass": params.bypass,
            "paramName": params.param_name,
            "value": params.value,
            "presetName": params.preset_name,
            "snapshotName": params.snapshot_name,
        });

        self.bridge_mutate(BridgeMutation {
            tool: "mutate_plugins",
            op,
            args,
            destructive: false,
            confirm: None,
            request_state: None,
            timeout,
            format: params.response_format,
        })
        .await
    }
}
