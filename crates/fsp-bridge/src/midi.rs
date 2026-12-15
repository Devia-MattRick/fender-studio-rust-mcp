//! Optional MIDI Note 119 (`0x90, 0x77, 127` / `0`) doorbell accelerator.
//!
//! Studio Pro 8 polls the mailbox via its native `<Timer interval="200" onTick="onTick_bridgePoll"/>`
//! surface timer, so a virtual MIDI port is optional on Windows. When a matching MIDI output port
//! is present (e.g., `loopMIDI` or macOS `IAC`), [`MidiDoorbell`] wakes the bridge immediately.

use std::env;
use std::fmt;

use midir::{MidiOutput, MidiOutputConnection};
use tracing::debug;

/// MIDI note number mapped to `bridgeTick` in `StudioOneMCP.surface.xml` (`0x77` = 119).
pub const DOORBELL_NOTE: u8 = 0x77;

/// MIDI Note-On status byte on channel 1.
const NOTE_ON_CH1: u8 = 0x90;

/// Optional MIDI doorbell connection to wake the Studio One control surface immediately.
pub struct MidiDoorbell {
    port_name: String,
    conn: MidiOutputConnection,
}

impl fmt::Debug for MidiDoorbell {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MidiDoorbell")
            .field("port_name", &self.port_name)
            .finish_non_exhaustive()
    }
}

/// Enumerate currently available MIDI output port names.
pub fn list_midi_output_ports() -> Vec<String> {
    let Ok(output) = MidiOutput::new("fsp-bridge-scan") else {
        return Vec::new();
    };
    output
        .ports()
        .iter()
        .filter_map(|p| output.port_name(p).ok())
        .collect()
}

/// Match a target MIDI port name with exact case-insensitive priority before substring fallback.
///
/// Exact matching prevents `"Port 1"` from accidentally matching `"Port 10"` on Windows.
pub fn match_port_name<'a>(ports: &'a [String], target: &str) -> Option<(usize, &'a str)> {
    let trimmed = target.trim();
    if trimmed.is_empty() {
        return None;
    }

    if let Some((idx, name)) = ports
        .iter()
        .enumerate()
        .find(|(_, name)| name.eq_ignore_ascii_case(trimmed))
    {
        return Some((idx, name.as_str()));
    }

    let needle = trimmed.to_ascii_lowercase();
    ports
        .iter()
        .enumerate()
        .find(|(_, name)| name.to_ascii_lowercase().contains(&needle))
        .map(|(idx, name)| (idx, name.as_str()))
}

impl MidiDoorbell {
    /// Attempt to open an optional MIDI doorbell port.
    ///
    /// Returns `None` gracefully when no matching virtual MIDI port exists (e.g. zero-driver
    /// Studio Pro 8 setups on Windows that rely on `<Timer interval="200"/>`).
    pub fn try_connect(preferred_port: Option<&str>) -> Option<Self> {
        let output = match MidiOutput::new("fsp-bridge-doorbell") {
            Ok(out) => out,
            Err(err) => {
                debug!(error = %err, "midi subsystem unavailable; relying on surface timer");
                return None;
            }
        };

        let ports = output.ports();
        let names: Vec<String> = ports
            .iter()
            .filter_map(|p| output.port_name(p).ok())
            .collect();

        let env_port = env::var("STUDIO_ONE_MCP_MIDI_PORT").ok();
        let candidates: Vec<&str> = if let Some(p) = preferred_port {
            vec![p]
        } else if let Some(ref p) = env_port {
            vec![p.as_str()]
        } else {
            vec!["studio-one-mcp", "IAC"]
        };

        let mut matched: Option<(usize, String)> = None;
        for candidate in candidates {
            if let Some((idx, name)) = match_port_name(&names, candidate) {
                matched = Some((idx, name.to_string()));
                break;
            }
        }

        let (port_idx, port_name) = matched?;
        let port = ports.get(port_idx)?;
        match output.connect(port, "fsp-doorbell") {
            Ok(conn) => {
                debug!(port = %port_name, "connected optional midi doorbell");
                Some(Self { port_name, conn })
            }
            Err(err) => {
                debug!(port = %port_name, error = %err, "failed to connect midi doorbell; using surface timer");
                None
            }
        }
    }

    /// Returns the connected MIDI output port name.
    pub fn port_name(&self) -> &str {
        &self.port_name
    }

    /// Send Note 119 press (`0x90, 0x77, 127`) and release (`0x90, 0x77, 0`).
    ///
    /// Returns `true` when both messages were sent successfully.
    pub fn nudge(&mut self) -> bool {
        let press = [NOTE_ON_CH1, DOORBELL_NOTE, 127];
        let release = [NOTE_ON_CH1, DOORBELL_NOTE, 0];
        if let Err(err) = self.conn.send(&press) {
            debug!(port = %self.port_name, error = %err, "midi doorbell note-on failed");
            return false;
        }
        if let Err(err) = self.conn.send(&release) {
            debug!(port = %self.port_name, error = %err, "midi doorbell note-off failed");
            return false;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_exact_case_insensitive_match_before_substring() {
        let ports = vec![
            "SSL V-MIDI Port 10".to_string(),
            "SSL V-MIDI Port 11".to_string(),
            "SSL V-MIDI Port 1".to_string(),
        ];

        let matched = match_port_name(&ports, "ssl v-midi port 1");
        assert_eq!(matched, Some((2, "SSL V-MIDI Port 1")));
    }

    #[test]
    fn falls_back_to_substring_when_no_exact_match() {
        let ports = vec![
            "Microsoft GS Wavetable Synth".to_string(),
            "IAC Driver Bus 1".to_string(),
        ];

        let matched = match_port_name(&ports, "iac");
        assert_eq!(matched, Some((1, "IAC Driver Bus 1")));
    }

    #[test]
    fn returns_none_for_empty_or_missing_port() {
        let ports = vec!["Microsoft GS Wavetable Synth".to_string()];
        assert_eq!(match_port_name(&ports, ""), None);
        assert_eq!(match_port_name(&ports, "   "), None);
        assert_eq!(match_port_name(&ports, "studio-one-mcp"), None);
    }
}
