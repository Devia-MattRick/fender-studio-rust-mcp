//! Command-line argument definitions (`clap v4`) for `fsp`.

use std::path::PathBuf;

use clap::{Parser, Subcommand, ValueEnum};
use serde::Serialize;

/// Output serialization mode for `fsp` commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, ValueEnum, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum OutputFormat {
    /// Human-readable tables and summaries.
    #[default]
    Human,
    /// TOON v1.1 token-efficient notation.
    Toon,
    /// Pretty-printed JSON.
    Json,
}

/// Transport mode for `fsp mcp serve`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, ValueEnum, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum McpTransport {
    /// Standard I/O JSON-RPC (stderr-only logging).
    #[default]
    Stdio,
    /// Streamable HTTP bound to localhost.
    Http,
}

/// Supported MCP host clients for `fsp mcp install`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum McpClient {
    Antigravity,
    ClaudeCode,
    ClaudeDesktop,
    Cursor,
    Vscode,
}

impl McpClient {
    /// Canonical lowercase identifier for display and JSON output.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Antigravity => "antigravity",
            Self::ClaudeCode => "claude-code",
            Self::ClaudeDesktop => "claude-desktop",
            Self::Cursor => "cursor",
            Self::Vscode => "vscode",
        }
    }
}

/// `fsp` — Unified CLI, interactive REPL, and MCP server for Fender Studio Pro 8.
#[derive(Debug, Parser)]
#[command(
    name = "fsp",
    version,
    about = "Unified CLI, interactive REPL, and MCP server for Fender Studio Pro 8"
)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "CLI global flags map directly to clap boolean options"
)]
pub(crate) struct Cli {
    /// Output JSON (shorthand for `--format json`).
    #[arg(long, global = true)]
    pub(crate) json: bool,

    /// Output format (`human`, `toon`, or `json`).
    #[arg(long, value_enum, default_value_t = OutputFormat::Human, global = true)]
    pub(crate) format: OutputFormat,

    /// Enable verbose diagnostic logging on stderr.
    #[arg(short, long, global = true)]
    pub(crate) verbose: bool,

    /// Preview mutations without modifying disk or DAW state.
    #[arg(long, global = true)]
    pub(crate) dry_run: bool,

    /// Confirm destructive or MRTR-protected operations.
    #[arg(long, global = true)]
    pub(crate) confirm: bool,

    /// Override the Fender Studio Pro user profile directory.
    #[arg(long, global = true)]
    pub(crate) profile: Option<PathBuf>,

    /// Subcommand to execute (launches interactive REPL when omitted).
    #[command(subcommand)]
    pub(crate) command: Option<Command>,
}

impl Cli {
    /// Resolve the active output format, honoring `--json` precedence.
    pub(crate) const fn effective_format(&self) -> OutputFormat {
        if self.json {
            OutputFormat::Json
        } else {
            self.format
        }
    }
}

/// Top-level `fsp` subcommands.
#[derive(Debug, Subcommand)]
pub(crate) enum Command {
    /// Install the SpiderMonkey MCP Bridge device and EditTasks extension.
    Setup {
        /// Skip interactive prompts and accept defaults.
        #[arg(long)]
        yes: bool,

        /// Enable `allowEval` in generated bridge configs (development only).
        #[arg(long)]
        allow_eval: bool,
    },

    /// Run read-only diagnostics across profile, plugins, bridge, mailbox, and MIDI.
    Doctor,

    /// Remove the installed bridge device and EditTasks extension.
    Uninstall,

    /// Manage and run the MCP server.
    Mcp {
        #[command(subcommand)]
        action: McpAction,
    },

    /// Forensic audit chain commands.
    Audit {
        #[command(subcommand)]
        action: AuditAction,
    },

    /// Inspect or prune the CCR Dual offloaded payload store.
    Ccr {
        #[command(subcommand)]
        action: CcrAction,
    },

    /// Inspect offline `.song` files, history, diffs, presets, and chords.
    Song {
        #[command(subcommand)]
        action: SongAction,
    },

    /// Pure-Rust DSP analysis and Windows WASAPI loopback capture.
    Audio {
        #[command(subcommand)]
        action: AudioAction,
    },

    /// Read live SpiderMonkey bridge status from the mailbox.
    Status,

    /// Control DAW transport (play, stop, tempo, position, loop, metronome).
    Transport {
        #[command(subcommand)]
        action: TransportAction,
    },

    /// Inspect and mutate DAW tracks via the live bridge.
    Track {
        #[command(subcommand)]
        action: TrackAction,
    },

    /// Inspect and control mixer channels and meters.
    Mixer {
        #[command(subcommand)]
        action: MixerAction,
    },

    /// List installed plugins or insert/bypass plugins on a channel.
    Plugin {
        #[command(subcommand)]
        action: PluginAction,
    },

    /// Inspect or add MIDI notes on a track.
    Midi {
        #[command(subcommand)]
        action: MidiAction,
    },

    /// Execute a named Studio Pro command (`category` + `name`).
    Cmd {
        /// Command category (e.g. `Transport`, `Edit`, `Track`).
        category: String,
        /// Command name within the category.
        name: String,
        /// Optional JSON object with additional arguments.
        #[arg(long)]
        args_json: Option<String>,
    },

    /// Start the interactive stateful REPL (`fsp> `).
    Repl,
}

/// Subcommands under `fsp mcp`.
#[derive(Debug, Subcommand)]
pub(crate) enum McpAction {
    /// Start the MCP server (`stdio` or Streamable `http`).
    Serve {
        /// Server transport (`stdio` or `http`).
        #[arg(long, value_enum, default_value_t = McpTransport::Stdio)]
        transport: McpTransport,

        /// Bind host for Streamable HTTP transport.
        #[arg(long, default_value = "127.0.0.1")]
        host: String,

        /// Bind port for Streamable HTTP transport.
        #[arg(long, default_value_t = 8787)]
        port: u16,

        /// Expose the unsafe `live_eval` development tool.
        #[arg(long)]
        unsafe_allow_eval: bool,
    },

    /// Register `fsp mcp serve` in an MCP client configuration (idempotent with `.bak` backup).
    Install {
        /// Target MCP client.
        #[arg(long, value_enum)]
        client: McpClient,

        /// Optional explicit path to the client's JSON config file.
        #[arg(long)]
        config_path: Option<PathBuf>,
    },
}

/// Subcommands under `fsp audit`.
#[derive(Debug, Clone, Copy, Subcommand)]
pub(crate) enum AuditAction {
    /// Verify every SHA-256 hash link in `forensic_chain.jsonl`.
    VerifyChain,
}

/// Subcommands under `fsp ccr`.
#[derive(Debug, Subcommand)]
pub(crate) enum CcrAction {
    /// List stored CCR handles sorted newest-first.
    List,
    /// Retrieve the full JSON payload for a `ccr://<12-hex>` handle.
    Get {
        /// CCR handle (e.g. `ccr://a1b2c3d4e5f6`).
        handle: String,
    },
    /// Remove all stored CCR entries from disk.
    Prune,
}

/// Subcommands under `fsp song`.
#[derive(Debug, Subcommand)]
pub(crate) enum SongAction {
    /// Discover `.song` files across configured song roots.
    List {
        /// Case-insensitive title substring filter.
        #[arg(long)]
        query: Option<String>,
        /// Maximum number of songs to return.
        #[arg(long, default_value_t = 25)]
        limit: usize,
    },
    /// Parse and summarize a `.song` file.
    Read {
        /// Path to the `.song` file.
        path: PathBuf,
        /// Include detailed MIDI notes, CC lanes, and automation metadata.
        #[arg(long)]
        detailed: bool,
    },
    /// List autosave history snapshots for a `.song` file.
    History {
        /// Path to the `.song` file.
        path: PathBuf,
    },
    /// Compute structural diff between two `.song` saves.
    Diff {
        /// Path to the older `.song` file.
        older: PathBuf,
        /// Path to the newer `.song` file.
        newer: PathBuf,
    },
    /// List saved plugin/instrument presets inside a `.song` archive.
    Presets {
        /// Path to the `.song` file.
        path: PathBuf,
    },
    /// Read chord track events from a `.song` archive.
    Chords {
        /// Path to the `.song` file.
        path: PathBuf,
    },
}

/// Subcommands under `fsp audio`.
#[derive(Debug, Subcommand)]
pub(crate) enum AudioAction {
    /// Report host audio capture backend and recommended analysis mode.
    Capabilities,
    /// Capture Windows WASAPI loopback audio to a 32-bit float WAV file.
    Capture {
        /// Output WAV file path.
        out: PathBuf,
        /// Capture duration in seconds (`0 < seconds <= 300`).
        #[arg(long, default_value_t = 5.0)]
        seconds: f64,
    },
    /// Analyze a WAV file (EBU R128 loudness, dynamics, stereo, 6-band FFT).
    Analyze {
        /// Path to the WAV file to analyze.
        path: PathBuf,
        /// Optional reference WAV file for A/B delta comparison.
        #[arg(long)]
        reference: Option<PathBuf>,
    },
    /// Analyze an MP3 or WAV file for rhythmic onsets, dynamic tempo curve, accents, and density sections.
    Rhythm {
        /// Path to the MP3 or WAV file.
        path: PathBuf,
        /// Minimum plausible BPM (default 75.0).
        #[arg(long, default_value_t = 75.0)]
        min_bpm: f64,
        /// Maximum plausible BPM (default 165.0).
        #[arg(long, default_value_t = 165.0)]
        max_bpm: f64,
        /// Adaptive onset peak sensitivity multiplier (default 1.35).
        #[arg(long, default_value_t = 1.35)]
        sensitivity: f64,
    },
}

/// Subcommands under `fsp transport`.
#[derive(Debug, Subcommand)]
pub(crate) enum TransportAction {
    /// Start playback.
    Play,
    /// Stop playback.
    Stop,
    /// Toggle play/stop.
    Toggle,
    /// Rewind playhead.
    Rewind,
    /// Fast-forward playhead.
    Forward,
    /// Return to zero (bar 1).
    Rtz,
    /// Set song tempo in BPM.
    Tempo {
        /// Target tempo in beats per minute.
        bpm: f64,
    },
    /// Move playhead to a bar/beat position.
    Position {
        /// 1-based bar number.
        bar: u32,
        /// 1-based beat within the bar.
        #[arg(default_value_t = 1)]
        beat: u32,
    },
    /// Configure loop range and/or toggle loop state.
    Loop {
        /// Enable or disable loop playback.
        #[arg(long)]
        enabled: Option<bool>,
        /// 1-based loop start bar.
        #[arg(long)]
        start_bar: Option<u32>,
        /// 1-based loop end bar.
        #[arg(long)]
        end_bar: Option<u32>,
    },
    /// Toggle or set the metronome click.
    Metronome {
        /// Explicit metronome enabled state.
        #[arg(long)]
        enabled: Option<bool>,
    },
}

/// Subcommands under `fsp track`.
#[derive(Debug, Subcommand)]
pub(crate) enum TrackAction {
    /// List tracks in the active live session.
    List,
    /// Add a new track (`audio`, `instrument`, `bus`, `vca`).
    Add {
        /// Track display name.
        name: String,
        /// Track kind (`audio`, `instrument`, `bus`, `vca`).
        #[arg(long, default_value = "audio")]
        kind: String,
    },
    /// Select a track by name.
    Select {
        /// Track display name.
        name: String,
    },
    /// Update track mute/solo/arm state.
    State {
        /// Track display name.
        name: String,
        /// Set mute state.
        #[arg(long)]
        mute: Option<bool>,
        /// Set solo state.
        #[arg(long)]
        solo: Option<bool>,
        /// Set record-arm state.
        #[arg(long)]
        arm: Option<bool>,
    },
    /// Remove a track by name (requires `--confirm`).
    Remove {
        /// Track display name.
        name: String,
    },
}

/// Subcommands under `fsp mixer`.
#[derive(Debug, Subcommand)]
pub(crate) enum MixerAction {
    /// List mixer channels in the active live session.
    Channels,
    /// Read current peak/RMS meter levels.
    Meters,
    /// Update a mixer channel's volume, pan, mute, or solo.
    Set {
        /// Channel name.
        channel: String,
        /// Target fader level in dB.
        #[arg(long, allow_hyphen_values = true)]
        volume_db: Option<f64>,
        /// Target pan (`-1.0` left to `1.0` right).
        #[arg(long, allow_hyphen_values = true)]
        pan: Option<f64>,
        /// Set mute state.
        #[arg(long)]
        mute: Option<bool>,
        /// Set solo state.
        #[arg(long)]
        solo: Option<bool>,
    },
}

/// Subcommands under `fsp plugin`.
#[derive(Debug, Subcommand)]
pub(crate) enum PluginAction {
    /// List installed plugins from `Plugins-*.settings` and `DataStore.db`.
    List {
        /// Case-insensitive substring filter on plugin name or vendor.
        #[arg(long)]
        query: Option<String>,
    },
    /// Add an insert plugin to a mixer channel.
    Add {
        /// Channel name.
        channel: String,
        /// Plugin name or classID.
        name: String,
    },
    /// Bypass or un-bypass an insert slot on a mixer channel.
    Bypass {
        /// Channel name.
        channel: String,
        /// 0-based insert slot index.
        slot: usize,
        /// Target bypass state.
        #[arg(long)]
        bypassed: bool,
    },
}

/// Subcommands under `fsp midi`.
#[derive(Debug, Subcommand)]
pub(crate) enum MidiAction {
    /// List MIDI notes on a track in the active live session.
    Notes {
        /// Track name.
        track: String,
    },
    /// Add a MIDI note to a track in the active live session.
    AddNote {
        /// Track name.
        track: String,
        /// MIDI pitch (`0..=127`).
        pitch: u8,
        /// MIDI velocity (`1..=127`).
        velocity: u8,
        /// Start position in quarter-note beats.
        start_beats: f64,
        /// Duration in quarter-note beats.
        length_beats: f64,
    },
    /// Export a Standard MIDI File (SMF Type 1 `.mid`) from a JSON specification file.
    Export {
        /// Path to a JSON file matching `MidiExportSpec`.
        spec: PathBuf,
        /// Output `.mid` file path.
        #[arg(long)]
        out: PathBuf,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_global_flags_and_json_precedence() {
        let cli = Cli::try_parse_from([
            "fsp",
            "--json",
            "--format",
            "toon",
            "--verbose",
            "--dry-run",
            "--confirm",
            "doctor",
        ])
        .expect("valid cli");

        assert_eq!(cli.effective_format(), OutputFormat::Json);
        assert!(cli.verbose);
        assert!(cli.dry_run);
        assert!(cli.confirm);
        assert!(matches!(cli.command, Some(Command::Doctor)));
    }

    #[test]
    fn no_subcommand_defaults_to_none_for_repl() {
        let cli = Cli::try_parse_from(["fsp"]).expect("empty args valid");
        assert!(cli.command.is_none());
        assert_eq!(cli.effective_format(), OutputFormat::Human);
    }

    #[test]
    fn parses_mcp_serve_and_install_subcommands() {
        let serve = Cli::try_parse_from([
            "fsp",
            "mcp",
            "serve",
            "--transport",
            "http",
            "--host",
            "127.0.0.1",
            "--port",
            "9090",
            "--unsafe-allow-eval",
        ])
        .expect("mcp serve");
        match serve.command {
            Some(Command::Mcp {
                action:
                    McpAction::Serve {
                        transport,
                        host,
                        port,
                        unsafe_allow_eval,
                    },
            }) => {
                assert_eq!(transport, McpTransport::Http);
                assert_eq!(host, "127.0.0.1");
                assert_eq!(port, 9090);
                assert!(unsafe_allow_eval);
            }
            other => panic!("unexpected command: {other:?}"),
        }

        let install = Cli::try_parse_from(["fsp", "mcp", "install", "--client", "claude-desktop"])
            .expect("mcp install");
        assert!(matches!(
            install.command,
            Some(Command::Mcp {
                action: McpAction::Install {
                    client: McpClient::ClaudeDesktop,
                    config_path: None
                }
            })
        ));
    }

    #[test]
    fn rejects_unknown_format_and_missing_required_args() {
        assert!(Cli::try_parse_from(["fsp", "--format", "yaml", "doctor"]).is_err());
        assert!(Cli::try_parse_from(["fsp", "mcp", "install"]).is_err());
        assert!(Cli::try_parse_from(["fsp", "ccr", "get"]).is_err());
    }
}
