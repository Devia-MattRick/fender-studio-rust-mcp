//! 2 High-Level Composed Workflow MCP tools (`workflow_mix_assistant`, `workflow_track_setup`).

use std::path::PathBuf;

use fsp_dsp::analyzer::analyze_wav;
use fsp_dsp::types::AudioAnalysisReport;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use rmcp::{tool, tool_router};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::response::{
    ResponseFormat, format_fsp_error, format_success, record_audit, validation_error,
};
use crate::server::{DEFAULT_BRIDGE_TIMEOUT, FspMcpServer, SLOW_BRIDGE_TIMEOUT};

// =============================================================================
// 19. workflow_mix_assistant
// =============================================================================

/// Target loudness profile for `workflow_mix_assistant`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum MixTargetProfile {
    /// Streaming standard (-14.0 LUFS integrated, <= -1.0 dBTP true peak).
    Streaming,
    /// Club / EDM master (-8.0 LUFS integrated, <= -0.5 dBTP true peak).
    ClubMaster,
    /// Broadcast EBU R128 (-23.0 LUFS integrated, <= -1.0 dBTP true peak).
    Broadcast,
    /// Dynamic mix bus pre-master (-18.0 LUFS integrated, <= -3.0 dBTP headroom).
    MixBusHeadroom,
}

impl MixTargetProfile {
    fn targets(self) -> (f64, f64) {
        match self {
            Self::Streaming => (-14.0, -1.0),
            Self::ClubMaster => (-8.0, -0.5),
            Self::Broadcast => (-23.0, -1.0),
            Self::MixBusHeadroom => (-18.0, -3.0),
        }
    }
}

/// Parameters for `workflow_mix_assistant`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct WorkflowMixAssistantParams {
    /// Optional track name to bounce and analyze live (omitted if `wav_path` is provided for offline mode).
    pub track: Option<String>,
    /// Optional offline WAV path to analyze directly without invoking the live DAW bridge.
    pub wav_path: Option<String>,
    /// Optional reference track WAV path for A/B loudness and 6-band spectral delta comparison.
    pub reference_path: Option<String>,
    /// Target loudness/headroom profile (defaults to `streaming`: -14 LUFS / -1 dBTP).
    pub target_profile: Option<MixTargetProfile>,
    /// Optional custom target integrated loudness in LUFS (overrides `target_profile` LUFS).
    pub target_lufs: Option<f64>,
    /// Optional safety snapshot name saved before live bounce (defaults to `"mix_assistant_pre"`).
    pub snapshot_name: Option<String>,
    /// Response format (`concise`, `detailed`, or `toon`; defaults to `toon` for compact diagnostics).
    pub response_format: Option<ResponseFormat>,
}

// =============================================================================
// 20. workflow_track_setup
// =============================================================================

/// Track type for `workflow_track_setup`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SetupTrackKind {
    /// Audio track.
    Audio,
    /// Virtual instrument track.
    Instrument,
}

/// Parameters for `workflow_track_setup`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct WorkflowTrackSetupParams {
    /// Display name for the new track.
    pub name: String,
    /// Track type (`audio` or `instrument`).
    pub kind: SetupTrackKind,
    /// Virtual instrument plugin name or `classID` when `kind` is `instrument`.
    pub instrument: Option<String>,
    /// Optional preset or sound patch to load after instantiating the instrument.
    pub preset_name: Option<String>,
    /// Ordered list of insert effect plugin names to load onto the channel (with automatic settle guards).
    pub inserts: Option<Vec<String>>,
    /// Optional hex color (`#RRGGBB`) applied to the track.
    pub color: Option<String>,
    /// Optional existing destination bus name to route the track output into.
    pub route_to_bus: Option<String>,
    /// Optional initial fader level in dB (e.g. `-6.0`).
    pub initial_volume_db: Option<f64>,
    /// Response format (`concise`, `detailed`, or `toon`).
    pub response_format: Option<ResponseFormat>,
}

#[tool_router(router = workflow_tool_router, vis = "pub(crate)")]
impl FspMcpServer {
    /// Composed mix assistant: safety snapshot -> ASIO-safe analysis -> target comparison -> actionable mix actions.
    #[tool(
        name = "workflow_mix_assistant",
        title = "Composed Mix Assistant Workflow",
        description = "End-to-end mixing diagnostic workflow: saves a safety mixer snapshot (in live mode), runs EBU R128 + 6-band FFT + stereo correlation analysis on a live bounced track or offline WAV, compares against a target profile or reference WAV, and returns prioritized actionable recommendations.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    pub(crate) async fn workflow_mix_assistant(
        &self,
        Parameters(params): Parameters<WorkflowMixAssistantParams>,
    ) -> CallToolResult {
        let profile = params.target_profile.unwrap_or(MixTargetProfile::Streaming);
        let (default_lufs, target_tp) = profile.targets();
        let target_lufs = params.target_lufs.unwrap_or(default_lufs);
        let fmt = params.response_format.or(Some(ResponseFormat::Toon));

        let (snapshot_saved, wav_path) = if let Some(path) = params.wav_path.clone() {
            (false, PathBuf::from(path))
        } else {
            let snap_name = params
                .snapshot_name
                .clone()
                .unwrap_or_else(|| "mix_assistant_pre".to_owned());
            let snap_ok = self
                .bridge_call(
                    "snapshotSave",
                    json!({ "snapshotName": snap_name }),
                    DEFAULT_BRIDGE_TIMEOUT,
                )
                .await
                .is_ok();

            let bounce_res = match self
                .bridge_call(
                    "bounceForAnalysis",
                    json!({ "track": params.track }),
                    SLOW_BRIDGE_TIMEOUT,
                )
                .await
            {
                Ok(v) => v,
                Err(err) => return format_fsp_error(&err),
            };
            let Some(bounced) = bounce_res
                .get("wavPath")
                .or_else(|| bounce_res.get("path"))
                .and_then(Value::as_str)
            else {
                return validation_error(
                    "bridge bounceForAnalysis did not return a wavPath",
                    Some("pass wav_path directly to run workflow_mix_assistant offline"),
                );
            };
            (snap_ok, PathBuf::from(bounced))
        };

        let ref_wav = params.reference_path.clone().map(PathBuf::from);
        let analysis_res =
            tokio::task::spawn_blocking(move || analyze_wav(&wav_path, ref_wav.as_deref())).await;

        if params.wav_path.is_none() {
            let _ = self
                .bridge_call("undo", json!({}), DEFAULT_BRIDGE_TIMEOUT)
                .await;
        }

        let report = match analysis_res {
            Ok(Ok(r)) => r,
            Ok(Err(err)) => return format_fsp_error(&err),
            Err(join_err) => {
                return validation_error(
                    format!("mix assistant DSP task failed: {join_err}"),
                    None,
                );
            }
        };

        let recommendations = build_mix_recommendations(&report, target_lufs, target_tp);
        let payload = json!({
            "snapshot_saved": snapshot_saved,
            "target_lufs": target_lufs,
            "target_true_peak_dbtp": target_tp,
            "summary": {
                "integrated_lufs": report.integrated_lufs,
                "true_peak_dbtp": report.true_peak_dbtp,
                "lra_lu": report.lra_lu,
                "crest_factor_db": report.crest_factor_db,
                "stereo_correlation": report.stereo.correlation,
                "stereo_width": report.stereo.width,
                "low_end_mono_ratio": report.stereo.low_end_mono_ratio,
                "flags": report.flags,
            },
            "bands": report.bands,
            "reference_delta": report.reference_delta,
            "recommendations": recommendations,
        });

        format_success(&self.state.ccr, &payload, fmt)
    }

    /// Composed atomic track setup: create track -> load instrument/preset -> insert FX chain -> color/route/level.
    #[tool(
        name = "workflow_track_setup",
        title = "Composed Track Setup Workflow",
        description = "Provision a production-ready track in one step: creates an audio or instrument track, optionally loads an instrument and preset, inserts an ordered FX chain with automatic 1500ms settle guards, and applies color, initial fader level, and bus routing.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    pub(crate) async fn workflow_track_setup(
        &self,
        Parameters(params): Parameters<WorkflowTrackSetupParams>,
    ) -> CallToolResult {
        if params.name.trim().is_empty() {
            return validation_error("track name must not be empty", None);
        }

        let canonical = serde_json::to_string(&json!({
            "name": params.name,
            "kind": format!("{:?}", params.kind),
            "instrument": params.instrument,
            "inserts": params.inserts,
            "route_to_bus": params.route_to_bus,
        }))
        .unwrap_or_else(|_| "{}".to_owned());

        let mut steps_completed: Vec<Value> = Vec::new();

        // Capture existing track names before adding so Studio Pro 8's deferred track creation can be renamed.
        let before_names: Vec<String> = self
            .bridge_call(
                "getTracks",
                json!({ "events": false }),
                DEFAULT_BRIDGE_TIMEOUT,
            )
            .await
            .ok()
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default()
            .into_iter()
            .filter_map(|t| t.get("name").and_then(Value::as_str).map(ToOwned::to_owned))
            .collect();

        // Step 1: Create track (audio or instrument).
        let (create_op, create_args, create_timeout) = match params.kind {
            SetupTrackKind::Audio => (
                "addTrack",
                json!({ "track": params.name, "kind": "audio", "color": params.color }),
                DEFAULT_BRIDGE_TIMEOUT,
            ),
            SetupTrackKind::Instrument => (
                "addInstrumentTrack",
                json!({
                    "track": params.name,
                    "instrument": params.instrument,
                    "color": params.color,
                }),
                SLOW_BRIDGE_TIMEOUT,
            ),
        };
        match self
            .bridge_call(create_op, create_args, create_timeout)
            .await
        {
            Ok(res) => steps_completed.push(json!({ "step": create_op, "result": res })),
            Err(err) => {
                record_audit(
                    &self.state.audit,
                    "workflow_track_setup",
                    &canonical,
                    "error",
                );
                return format_fsp_error(&err);
            }
        }

        // Step 1b: For audio tracks, Studio Pro 8 creates default names ("Pista N") asynchronously;
        // poll briefly, rename to `params.name`, and optionally apply hex color.
        if matches!(params.kind, SetupTrackKind::Audio) {
            let mut created_name: Option<String> = None;
            for _ in 0..8 {
                tokio::time::sleep(std::time::Duration::from_millis(80)).await;
                if let Ok(Value::Array(after)) = self
                    .bridge_call(
                        "getTracks",
                        json!({ "events": false }),
                        DEFAULT_BRIDGE_TIMEOUT,
                    )
                    .await
                    && let Some(found) = after
                        .iter()
                        .filter_map(|t| t.get("name").and_then(Value::as_str))
                        .find(|n| !before_names.iter().any(|b| b == n))
                {
                    created_name = Some(found.to_owned());
                    break;
                }
            }
            if let Some(orig) = created_name
                && orig != params.name
                && let Ok(res) = self
                    .bridge_call(
                        "editTrack",
                        json!({ "action": "rename", "track": orig, "newName": params.name }),
                        DEFAULT_BRIDGE_TIMEOUT,
                    )
                    .await
            {
                steps_completed.push(json!({ "step": "rename", "result": res }));
            }
            if let Some(color) = params.color.as_deref()
                && let Ok(res) = self
                    .bridge_call(
                        "editTrack",
                        json!({ "action": "color", "track": params.name, "color": color }),
                        DEFAULT_BRIDGE_TIMEOUT,
                    )
                    .await
            {
                steps_completed.push(json!({ "step": "color", "result": res }));
            }
        }

        // Step 2: Optional preset load.
        if let Some(preset) = params.preset_name.as_deref() {
            match self
                .bridge_call(
                    "loadSounds",
                    json!({ "channel": params.name, "presetName": preset }),
                    SLOW_BRIDGE_TIMEOUT,
                )
                .await
            {
                Ok(res) => steps_completed.push(json!({ "step": "loadSounds", "result": res })),
                Err(err) => {
                    record_audit(
                        &self.state.audit,
                        "workflow_track_setup",
                        &canonical,
                        "error",
                    );
                    return format_fsp_error(&err);
                }
            }
        }

        // Step 3: Insert FX chain (each addInsert automatically applies 1500ms settle guard).
        if let Some(inserts) = params.inserts.as_ref() {
            for plugin in inserts {
                match self
                    .bridge_call(
                        "addInsert",
                        json!({ "channel": params.name, "plugin": plugin }),
                        SLOW_BRIDGE_TIMEOUT,
                    )
                    .await
                {
                    Ok(res) => steps_completed.push(json!({
                        "step": "addInsert",
                        "plugin": plugin,
                        "result": res,
                    })),
                    Err(err) => {
                        record_audit(
                            &self.state.audit,
                            "workflow_track_setup",
                            &canonical,
                            "error",
                        );
                        return format_fsp_error(&err);
                    }
                }
            }
        }

        // Step 4: Optional bus routing.
        if let Some(bus) = params.route_to_bus.as_deref() {
            match self
                .bridge_call(
                    "routeExistingBus",
                    json!({ "channel": params.name, "targetBus": bus }),
                    DEFAULT_BRIDGE_TIMEOUT,
                )
                .await
            {
                Ok(res) => {
                    steps_completed.push(json!({ "step": "routeExistingBus", "result": res }));
                }
                Err(err) => {
                    record_audit(
                        &self.state.audit,
                        "workflow_track_setup",
                        &canonical,
                        "error",
                    );
                    return format_fsp_error(&err);
                }
            }
        }

        // Step 5: Optional initial fader level.
        if let Some(vol_db) = params.initial_volume_db {
            match self
                .bridge_call(
                    "setChannel",
                    json!({ "channel": params.name, "levelDb": vol_db }),
                    DEFAULT_BRIDGE_TIMEOUT,
                )
                .await
            {
                Ok(res) => steps_completed.push(json!({ "step": "setChannel", "result": res })),
                Err(err) => {
                    record_audit(
                        &self.state.audit,
                        "workflow_track_setup",
                        &canonical,
                        "error",
                    );
                    return format_fsp_error(&err);
                }
            }
        }

        record_audit(&self.state.audit, "workflow_track_setup", &canonical, "ok");
        let payload = json!({
            "ok": true,
            "track": params.name,
            "steps_count": steps_completed.len(),
            "steps": steps_completed,
        });
        format_success(&self.state.ccr, &payload, params.response_format)
    }
}

fn build_mix_recommendations(
    report: &AudioAnalysisReport,
    target_lufs: f64,
    target_tp: f64,
) -> Vec<Value> {
    let mut recs = Vec::new();

    if report.flags.iter().any(|f| f == "silence_asio_suspected") {
        recs.push(json!({
            "priority": "high",
            "category": "routing",
            "issue": "Signal is effectively silent (<= -140 dBFS); exclusive ASIO driver may bypass loopback",
            "action": "Use analyze_audio(analyze_track) or export a WAV stem from Studio Pro",
        }));
        return recs;
    }

    if report.true_peak_dbtp > target_tp {
        let trim = ((report.true_peak_dbtp - target_tp) * 10.0).round() / 10.0;
        recs.push(json!({
            "priority": "high",
            "category": "headroom",
            "issue": format!("True peak {:.2} dBTP exceeds target {:.1} dBTP", report.true_peak_dbtp, target_tp),
            "action": format!("Lower ceiling/output gain by at least {trim:.1} dB or engage a True Peak limiter"),
        }));
    }

    let lufs_diff = report.integrated_lufs - target_lufs;
    if lufs_diff.abs() > 1.5 {
        let direction = if lufs_diff > 0.0 { "louder" } else { "quieter" };
        recs.push(json!({
            "priority": "medium",
            "category": "loudness",
            "issue": format!("Integrated loudness {:.1} LUFS is {:.1} LU {direction} than target {:.1} LUFS", report.integrated_lufs, lufs_diff.abs(), target_lufs),
            "action": format!("Adjust bus gain/limiter drive by {:+.1} dB", -lufs_diff),
        }));
    }

    if report.channels == 2 && report.stereo.correlation < 0.2 {
        recs.push(json!({
            "priority": "high",
            "category": "phase",
            "issue": format!("Low stereo phase correlation ({:.2}) risks mono cancellation", report.stereo.correlation),
            "action": "Narrow stereo widening plugins or check polarity inversion on doubled tracks",
        }));
    }

    if report.channels == 2 && report.stereo.low_end_mono_ratio < 0.7 {
        recs.push(json!({
            "priority": "medium",
            "category": "low_end",
            "issue": format!("Low-end (<120 Hz) mono ratio is {:.2} (< 0.70)", report.stereo.low_end_mono_ratio),
            "action": "Insert an M/S high-pass filter on the side channel around 100-120 Hz",
        }));
    }

    if recs.is_empty() {
        recs.push(json!({
            "priority": "info",
            "category": "status",
            "issue": "Mix metrics are within target loudness, true-peak, and phase tolerances",
            "action": "No corrective adjustments required",
        }));
    }

    recs
}
