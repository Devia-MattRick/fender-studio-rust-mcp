//! `fsp` — Unified CLI (CLI-Anything), interactive REPL, and MCP server for Fender Studio Pro 8.

#![forbid(unsafe_code)]

mod cli;
mod mcp_install;
mod output;
mod repl;

use std::io::{self, Write as _};
use std::process::ExitCode;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use clap::Parser;
use fsp_bridge::actor::{BridgeActor, read_bridge_status};
use fsp_bridge::installer::{install_bridge, run_doctor, uninstall_bridge};
use fsp_core::audit::{AuditChain, sha256_hex};
use fsp_core::ccr::CcrStore;
use fsp_core::error::FspError;
use fsp_core::paths::FspPaths;
use mimalloc::MiMalloc;
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;
use tracing_subscriber::EnvFilter;

use crate::cli::{
    AudioAction, AuditAction, CcrAction, Cli, Command, McpAction, McpTransport, MidiAction,
    MixerAction, OutputFormat, PluginAction, SongAction, TrackAction, TransportAction,
};
use crate::mcp_install::install_mcp_client;
use crate::output::{print_value, render_doctor_human};
use crate::repl::{ReplContext, run_repl};

#[global_allocator]
static GLOBAL: MiMalloc = MiMalloc;

const DEFAULT_BRIDGE_TIMEOUT: Duration = Duration::from_secs(5);

#[tokio::main]
async fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(parsed) => parsed,
        Err(err) => {
            let code = err.exit_code();
            let _ = err.print();
            return ExitCode::from(u8::try_from(code).unwrap_or(2));
        }
    };

    init_tracing(cli.verbose);

    match run(cli).await {
        Ok(code) => code,
        Err(err) => {
            let code = exit_code_for_error(&err);
            let _ = writeln!(io::stderr(), "error: {err}");
            ExitCode::from(code)
        }
    }
}

/// Initialize `tracing_subscriber` strictly to `std::io::stderr` so `stdout` remains clean
/// for JSON-RPC (`fsp mcp serve --transport stdio`) and structured CLI output.
fn init_tracing(verbose: bool) {
    let default_level = if verbose { "debug" } else { "warn" };
    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(default_level));

    let _ = tracing_subscriber::fmt()
        .with_writer(io::stderr)
        .with_env_filter(filter)
        .with_ansi(false)
        .try_init();
}

/// Map errors deterministically: `1` operational/DAW, `2` args, `3` bridge unavailable, `4` security/MRTR.
fn exit_code_for_error(err: &anyhow::Error) -> u8 {
    if let Some(fsp_err) = err.downcast_ref::<FspError>() {
        fsp_err.exit_code()
    } else {
        1
    }
}

async fn run(cli: Cli) -> anyhow::Result<ExitCode> {
    let format = cli.effective_format();
    let paths = FspPaths::discover(cli.profile.as_deref());
    tracing::debug!(
        profile = ?paths.profile_dir,
        mailbox = %paths.mailbox_dir.display(),
        format = ?format,
        "initialized fsp-cli context"
    );

    let Some(command) = cli.command else {
        run_repl(ReplContext::new(paths, format)).await?;
        return Ok(ExitCode::SUCCESS);
    };

    match command {
        Command::Setup { yes: _, allow_eval } => {
            let result = install_bridge(&paths, allow_eval, cli.dry_run)?;
            let val = serde_json::to_value(&result)?;
            print_value(&val, format, Some("Bridge Setup"))?;
            Ok(ExitCode::SUCCESS)
        }
        Command::Doctor => {
            let report = run_doctor(&paths, None).await;
            if format == OutputFormat::Human {
                writeln!(io::stdout(), "{}", render_doctor_human(&report))?;
            } else {
                let val = serde_json::to_value(&report)?;
                print_value(&val, format, None)?;
            }
            Ok(if report.ok {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            })
        }
        Command::Uninstall => {
            if cli.dry_run {
                let planned = json!({
                    "dry_run": true,
                    "would_remove": [
                        paths.user_device_dir().ok().map(|p| p.display().to_string()),
                        paths.edit_tasks_dir().ok().map(|p| p.display().to_string()),
                    ]
                });
                print_value(&planned, format, Some("Uninstall (Dry Run)"))?;
            } else {
                let removed = uninstall_bridge(&paths)?;
                let val = json!({
                    "removed": removed.iter().map(|p| p.display().to_string()).collect::<Vec<_>>()
                });
                print_value(&val, format, Some("Bridge Uninstall"))?;
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::Mcp { action } => handle_mcp(action, &paths, format, cli.dry_run).await,
        Command::Audit { action } => handle_audit(action, &paths, format),
        Command::Ccr { action } => handle_ccr(action, &paths, format),
        Command::Song { action } => handle_song(action, &paths, format),
        Command::Audio { action } => handle_audio(action, format),
        Command::Status => {
            let status = read_bridge_status(&paths.mailbox_dir);
            let val = serde_json::to_value(&status)?;
            print_value(&val, format, Some("Bridge Status"))?;
            Ok(ExitCode::SUCCESS)
        }
        Command::Transport { action } => {
            handle_transport(action, &paths, format, cli.dry_run).await
        }
        Command::Track { action } => {
            handle_track(action, &paths, format, cli.dry_run, cli.confirm).await
        }
        Command::Mixer { action } => handle_mixer(action, &paths, format, cli.dry_run).await,
        Command::Plugin { action } => handle_plugin(action, &paths, format, cli.dry_run).await,
        Command::Midi { action } => handle_midi(action, &paths, format, cli.dry_run).await,
        Command::Cmd {
            category,
            name,
            args_json,
        } => {
            handle_cmd(
                &category,
                &name,
                args_json.as_deref(),
                &paths,
                format,
                cli.dry_run,
            )
            .await
        }
        Command::Repl => {
            run_repl(ReplContext::new(paths, format)).await?;
            Ok(ExitCode::SUCCESS)
        }
    }
}

async fn handle_mcp(
    action: McpAction,
    paths: &FspPaths,
    format: OutputFormat,
    dry_run: bool,
) -> anyhow::Result<ExitCode> {
    match action {
        McpAction::Serve {
            transport,
            host,
            port,
            unsafe_allow_eval,
        } => {
            let config = fsp_mcp::McpServerConfig {
                paths: paths.clone(),
                allow_eval: unsafe_allow_eval,
                mrtr_secret: resolve_mrtr_secret(paths),
            };
            match transport {
                McpTransport::Stdio => fsp_mcp::serve_stdio(config).await?,
                McpTransport::Http => fsp_mcp::serve_http(config, &host, port).await?,
            }
            Ok(ExitCode::SUCCESS)
        }
        McpAction::Install {
            client,
            config_path,
        } => {
            let result = install_mcp_client(client, config_path.as_deref(), dry_run)?;
            let val = serde_json::to_value(&result)?;
            let title = format!("MCP Install ({})", client.as_str());
            print_value(&val, format, Some(&title))?;
            Ok(ExitCode::SUCCESS)
        }
    }
}

fn resolve_mrtr_secret(paths: &FspPaths) -> Vec<u8> {
    if let Ok(secret) = std::env::var("FSP_MRTR_SECRET")
        && !secret.is_empty()
    {
        return secret.into_bytes();
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let seed = format!(
        "fsp-mrtr:{}:{}:{}",
        paths.data_dir.display(),
        std::process::id(),
        nanos
    );
    sha256_hex(seed.as_bytes()).into_bytes()
}

fn handle_audit(
    action: AuditAction,
    paths: &FspPaths,
    format: OutputFormat,
) -> anyhow::Result<ExitCode> {
    match action {
        AuditAction::VerifyChain => {
            let chain = AuditChain::new(paths.audit_log_path.clone());
            let verification = chain.verify_chain()?;
            let val = serde_json::to_value(&verification)?;
            print_value(&val, format, Some("Forensic Chain Verification"))?;
            Ok(if verification.valid {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(4)
            })
        }
    }
}

fn handle_ccr(
    action: CcrAction,
    paths: &FspPaths,
    format: OutputFormat,
) -> anyhow::Result<ExitCode> {
    let store = CcrStore::new(paths.ccr_dir.clone());
    match action {
        CcrAction::List => {
            let entries = store.list()?;
            let val = serde_json::to_value(&entries)?;
            print_value(&val, format, Some("CCR Store"))?;
        }
        CcrAction::Get { handle } => {
            let payload = store.retrieve(&handle)?;
            print_value(&payload, format, Some(&handle))?;
        }
        CcrAction::Prune => {
            let removed = store.prune()?;
            let val = json!({ "removed": removed });
            print_value(&val, format, Some("CCR Prune"))?;
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn handle_song(
    action: SongAction,
    paths: &FspPaths,
    format: OutputFormat,
) -> anyhow::Result<ExitCode> {
    match action {
        SongAction::List { query, limit } => {
            let songs = fsp_song::parser::list_songs(&paths.song_roots, query.as_deref(), limit)?;
            let val = serde_json::to_value(&songs)?;
            print_value(&val, format, Some("Songs"))?;
        }
        SongAction::Read { path, detailed } => {
            let summary = fsp_song::parser::read_song(&path, detailed)?;
            let val = serde_json::to_value(&summary)?;
            print_value(&val, format, Some("Song Summary"))?;
        }
        SongAction::History { path } => {
            let entries = fsp_song::parser::song_history(&path)?;
            let val = serde_json::to_value(&entries)?;
            print_value(&val, format, Some("Song History"))?;
        }
        SongAction::Diff { older, newer } => {
            let diff = fsp_song::diff::diff_songs(&older, &newer)?;
            let val = serde_json::to_value(&diff)?;
            print_value(&val, format, Some("Song Diff"))?;
        }
        SongAction::Presets { path } => {
            let presets = fsp_song::presets::list_presets_in_song(&path)?;
            let val = serde_json::to_value(&presets)?;
            print_value(&val, format, Some("Song Presets"))?;
        }
        SongAction::Chords { path } => {
            let archive = fsp_song::archive::SongArchive::open(&path)?;
            let song_xml = archive.text("Song/song.xml")?.ok_or_else(|| {
                FspError::not_found(format!(
                    "Song/song.xml not found inside '{}'",
                    path.display()
                ))
            })?;
            let chords = fsp_song::chords::read_chord_events(&song_xml)?;
            let val = serde_json::to_value(&chords)?;
            print_value(&val, format, Some("Chord Track"))?;
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn handle_audio(action: AudioAction, format: OutputFormat) -> anyhow::Result<ExitCode> {
    match action {
        AudioAction::Capabilities => {
            let caps = fsp_dsp::capture::audio_capabilities();
            let val = serde_json::to_value(&caps)?;
            print_value(&val, format, Some("Audio Capabilities"))?;
        }
        AudioAction::Capture { out, seconds } => {
            let result = fsp_dsp::capture::capture_loopback_wav(&out, seconds)?;
            let val = serde_json::to_value(&result)?;
            print_value(&val, format, Some("Audio Capture"))?;
        }
        AudioAction::Analyze { path, reference } => {
            let report = fsp_dsp::analyzer::analyze_wav(&path, reference.as_deref())?;
            let val = serde_json::to_value(&report)?;
            print_value(&val, format, Some("Audio Analysis"))?;
        }
        AudioAction::Rhythm {
            path,
            min_bpm,
            max_bpm,
            sensitivity,
        } => {
            let opts = fsp_dsp::rhythm::RhythmOptions {
                min_bpm,
                max_bpm,
                sensitivity,
                ..fsp_dsp::rhythm::RhythmOptions::default()
            };
            let report = fsp_dsp::rhythm::analyze_rhythm_file(&path, opts)?;
            let val = serde_json::to_value(&report)?;
            print_value(&val, format, Some("Audio Rhythm Analysis"))?;
        }
    }
    Ok(ExitCode::SUCCESS)
}

async fn call_bridge_once(
    paths: &FspPaths,
    op: &str,
    args: Value,
    dry_run: bool,
) -> anyhow::Result<Value> {
    if dry_run {
        return Ok(json!({
            "dry_run": true,
            "op": op,
            "args": args,
        }));
    }

    let cancel = CancellationToken::new();
    let midi_port = std::env::var("STUDIO_ONE_MCP_MIDI_PORT").ok();
    let (handle, join) = BridgeActor::spawn(
        paths.mailbox_dir.clone(),
        midi_port.as_deref(),
        cancel.clone(),
    );
    let outcome = handle.call(op, args, DEFAULT_BRIDGE_TIMEOUT).await;
    cancel.cancel();
    let _ = join.await;
    Ok(outcome?)
}

async fn handle_transport(
    action: TransportAction,
    paths: &FspPaths,
    format: OutputFormat,
    dry_run: bool,
) -> anyhow::Result<ExitCode> {
    let (op, args) = match action {
        TransportAction::Play => ("play", json!({})),
        TransportAction::Stop => ("stop", json!({})),
        TransportAction::Toggle => ("togglePlay", json!({})),
        TransportAction::Rewind => ("rewind", json!({})),
        TransportAction::Forward => ("forward", json!({})),
        TransportAction::Rtz => ("returnToZero", json!({})),
        TransportAction::Tempo { bpm } => ("setTempo", json!({ "bpm": bpm })),
        TransportAction::Position { bar, beat } => {
            ("setPosition", json!({ "bar": bar, "beat": beat }))
        }
        TransportAction::Loop {
            enabled,
            start_bar,
            end_bar,
        } => (
            "setLoop",
            json!({
                "enabled": enabled,
                "startBar": start_bar,
                "endBar": end_bar,
            }),
        ),
        TransportAction::Metronome { enabled } => ("setMetronome", json!({ "enabled": enabled })),
    };

    let result = call_bridge_once(paths, op, args, dry_run).await?;
    print_value(&result, format, Some("Transport"))?;
    Ok(ExitCode::SUCCESS)
}

#[expect(
    clippy::fn_params_excessive_bools,
    reason = "dry_run and confirm are independent CLI safety gates"
)]
async fn handle_track(
    action: TrackAction,
    paths: &FspPaths,
    format: OutputFormat,
    dry_run: bool,
    confirm: bool,
) -> anyhow::Result<ExitCode> {
    let (op, args) = match action {
        TrackAction::List => ("getTracks", json!({})),
        TrackAction::Add { name, kind } => ("addTrack", json!({ "name": name, "kind": kind })),
        TrackAction::Select { name } => ("selectTrack", json!({ "name": name })),
        TrackAction::State {
            name,
            mute,
            solo,
            arm,
        } => (
            "setTrackState",
            json!({
                "name": name,
                "mute": mute,
                "solo": solo,
                "arm": arm,
            }),
        ),
        TrackAction::Remove { name } => {
            if !confirm && !dry_run {
                return Err(FspError::security_veto(format!(
                    "removing track '{name}' is destructive and requires --confirm"
                ))
                .with_hint("re-run with --confirm or preview with --dry-run")
                .into());
            }
            ("removeTrack", json!({ "name": name }))
        }
    };

    let result = call_bridge_once(paths, op, args, dry_run).await?;
    print_value(&result, format, Some("Track"))?;
    Ok(ExitCode::SUCCESS)
}

async fn handle_mixer(
    action: MixerAction,
    paths: &FspPaths,
    format: OutputFormat,
    dry_run: bool,
) -> anyhow::Result<ExitCode> {
    let (op, args) = match action {
        MixerAction::Channels => ("getChannels", json!({})),
        MixerAction::Meters => ("getMeters", json!({})),
        MixerAction::Set {
            channel,
            volume_db,
            pan,
            mute,
            solo,
        } => (
            "setChannel",
            json!({
                "channel": channel,
                "volumeDb": volume_db,
                "pan": pan,
                "mute": mute,
                "solo": solo,
            }),
        ),
    };

    let result = call_bridge_once(paths, op, args, dry_run).await?;
    print_value(&result, format, Some("Mixer"))?;
    Ok(ExitCode::SUCCESS)
}

async fn handle_plugin(
    action: PluginAction,
    paths: &FspPaths,
    format: OutputFormat,
    dry_run: bool,
) -> anyhow::Result<ExitCode> {
    match action {
        PluginAction::List { query } => {
            let mut plugins = paths.scan_installed_plugins();
            if let Some(q) = query {
                let q_lower = q.to_lowercase();
                plugins.retain(|p| {
                    p.name.to_lowercase().contains(&q_lower)
                        || p.vendor.to_lowercase().contains(&q_lower)
                        || p.category.to_lowercase().contains(&q_lower)
                });
            }
            let val = serde_json::to_value(&plugins)?;
            print_value(&val, format, Some("Installed Plugins"))?;
        }
        PluginAction::Add { channel, name } => {
            let result = call_bridge_once(
                paths,
                "addInsert",
                json!({ "channel": channel, "name": name }),
                dry_run,
            )
            .await?;
            print_value(&result, format, Some("Plugin Add"))?;
        }
        PluginAction::Bypass {
            channel,
            slot,
            bypassed,
        } => {
            let result = call_bridge_once(
                paths,
                "bypassInsert",
                json!({ "channel": channel, "slot": slot, "bypassed": bypassed }),
                dry_run,
            )
            .await?;
            print_value(&result, format, Some("Plugin Bypass"))?;
        }
    }
    Ok(ExitCode::SUCCESS)
}

async fn handle_midi(
    action: MidiAction,
    paths: &FspPaths,
    format: OutputFormat,
    dry_run: bool,
) -> anyhow::Result<ExitCode> {
    if let MidiAction::Export { spec, out } = action {
        let raw = std::fs::read_to_string(&spec).map_err(|err| {
            FspError::new(
                fsp_core::error::ErrorKind::Io,
                format!("failed to read MIDI spec '{}': {err}", spec.display()),
            )
        })?;
        let parsed: fsp_dsp::types::MidiExportSpec = serde_json::from_str(&raw)
            .map_err(|err| FspError::validation(format!("invalid MIDI export spec JSON: {err}")))?;
        let report = fsp_dsp::smf::write_smf_file(&out, &parsed)?;
        let val = serde_json::to_value(&report)?;
        print_value(&val, format, Some("MIDI Export"))?;
        return Ok(ExitCode::SUCCESS);
    }

    let (op, args) = match action {
        MidiAction::Notes { track } => ("getMidiNotes", json!({ "track": track })),
        MidiAction::AddNote {
            track,
            pitch,
            velocity,
            start_beats,
            length_beats,
        } => (
            "addMidiNote",
            json!({
                "track": track,
                "pitch": pitch,
                "velocity": velocity,
                "startBeats": start_beats,
                "lengthBeats": length_beats,
            }),
        ),
        MidiAction::Export { .. } => unreachable!("handled above"),
    };

    let result = call_bridge_once(paths, op, args, dry_run).await?;
    print_value(&result, format, Some("MIDI"))?;
    Ok(ExitCode::SUCCESS)
}

async fn handle_cmd(
    category: &str,
    name: &str,
    args_json: Option<&str>,
    paths: &FspPaths,
    format: OutputFormat,
    dry_run: bool,
) -> anyhow::Result<ExitCode> {
    let extra: Map<String, Value> = match args_json {
        Some(raw) => serde_json::from_str(raw)
            .map_err(|err| FspError::validation(format!("invalid --args-json object: {err}")))?,
        None => Map::new(),
    };

    let payload = json!({
        "category": category,
        "name": name,
        "args": Value::Object(extra),
    });
    let result = call_bridge_once(paths, "runCommand", payload, dry_run).await?;
    print_value(&result, format, Some("Command"))?;
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_codes_map_fsp_error_kinds_deterministically() {
        assert_eq!(
            exit_code_for_error(&anyhow::Error::new(FspError::validation("bad"))),
            2
        );
        assert_eq!(
            exit_code_for_error(&anyhow::Error::new(FspError::bridge_unavailable("down"))),
            3
        );
        assert_eq!(
            exit_code_for_error(&anyhow::Error::new(FspError::security_veto("mrtr"))),
            4
        );
        assert_eq!(
            exit_code_for_error(&anyhow::Error::new(FspError::daw_rejected("nope"))),
            1
        );
        assert_eq!(exit_code_for_error(&anyhow::anyhow!("generic")), 1);
    }
}
