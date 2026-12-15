---
name: fender-studio-pro-mcp
description: Operate Fender Studio Pro 8 (and Studio One 5-7) via the unified `fsp` Rust MCP server (20 tools, MCP 2026-07-28 + 2025-11-25) and CLI-Anything interface (`fsp` CLI + interactive REPL).
---

# Fender Studio Pro 8 (`fsp`) — Agent Skill Manual

## Overview

`fsp` (`fsp-rs`) is a single-binary Rust control plane for **Fender Studio Pro 8.2.2** (and legacy PreSonus Studio One 5–7) combining:
- **Plane 1 (Live Bridge):** Cancel-safe SpiderMonkey mailbox actor (`mpsc` + `oneshot`) with a 3-state circuit breaker, native `<Timer interval="200">` surface polling (zero-driver on Windows, no `loopMIDI` required), optional `midir` Note 119 doorbell (< 15 ms), and embedded `EditTasks` `.package` extensions.
- **Plane 2 (Offline `.song` Copy-on-Write):** Byte-exact ZIP archive preservation, XML attribute splicing, UBJSON byte-span patching (`Performances/*.musicx`), `Envelopes/*.envelopex`, VST3 `classID`-validated preset transplanting, Krumhansl-Schmuckler key estimation, and structural diffs — all staged via 2PC anti-TOCTOU (`cap-std`).
- **Plane 3 (Pure-Rust DSP):** EBU R128 loudness (`ebur128`: Integrated/Short-Term/Momentary LUFS, LRA, 4x True Peak), dynamics (RMS, crest factor, PLR, clipping), stereo phase correlation / low-end mono ratio (< 120 Hz), 6-band FFT (`rustfft`), Windows WASAPI loopback capture, and ASIO-safe `analyze_track` (bounce → DSP → undo).
- **Control Plane Hardening:** TOON v1.1 dual output (~53% fewer tokens), CCR Dual disk offloading (> 1,200 estimated tokens → `ccr://<12-hex>`), cryptographic MRTR HMAC-SHA256 confirmation for destructive ops, and append-only SHA-256 forensic hash chain (`forensic_chain.jsonl`).

Deterministic CLI exit codes:
- `0`: Success
- `1`: Operational / DAW rejection / I/O / audio error
- `2`: Argument or schema validation error
- `3`: Bridge unavailable / timeout / circuit breaker open
- `4`: Security policy veto / MRTR confirmation required / forensic chain broken

## Tools

### Read-Only MCP Tools (`readOnlyHint: true`, `idempotentHint: true`) — 5 Tools
1. `inspect_session` — `status`, `song`, `tracks`, `changes`, `io`, `key`, `list_commands`, `list_macros`, `list_plugins`, `ccr_retrieve`
2. `inspect_mixer` — `channels`, `meters`, `inserts`, `note_fx`, `sends`, `panner`, `plugin_params`, `instrument_params`, `list_snapshots`
3. `inspect_midi_arrangement` — `notes`, `events`, `fades`, `takes`, `markers`, `sections`, `chords`, `tempo_map`, `time_signatures`, `midi_cc`
4. `inspect_song_file` — `list_songs`, `read_song`, `history`, `diff`, `mixer`, `instruments`, `presets`, `score`
5. `analyze_audio` — `capabilities`, `capture_live` *(Async Task)*, `analyze_wav`, `analyze_track` *(ASIO-safe)*

### Mutating & Control MCP Tools (`readOnlyHint: false`) — 13 Tools
6. `control_transport` — `play`, `stop`, `toggle_play`, `rewind`, `forward`, `rtz`, `set_tempo`, `tempo_edit`, `set_position`, `set_loop`, `time_signature`, `metronome`
7. `manage_session` — `save`, `save_new_version`, `undo`, `redo`, `reload_song`, `run_command`, `run_macro` *(MRTR on destructive)*
8. `mutate_tracks` — `add`, `add_instrument`, `add_bus_vca`, `select`, `state`, `edit`, `takes` *(MRTR on `remove`)*
9. `mutate_mixer` — `set_channel`, `set_panner`, `set_send`, `add_fx_send`, `route_existing_bus`, `set_io`, `snapshot_save`, `snapshot_restore`
10. `mutate_plugins` — `add_insert`, `bypass_insert`, `add_note_fx`, `remove_note_fx`, `set_param`, `set_instrument_param`, `load_sounds`, `snapshot_save`, `snapshot_restore`
11. `mutate_events` — `select`, `create_part`, `edit`, `time_edit` *(MRTR on `delete`)*
12. `mutate_midi_notes` — `add`, `edit` (`transpose/velocity/move/length/quantize/humanize/legato/fixed_length/scale/delete`)
13. `mutate_midi_cc` — `write_points`, `apply_shape` (`ramp/vibrato/scoop/fall`), `clear` *(UBJSON `.musicx` CoW)*
14. `mutate_automation` — `set_mode`, `write_live` *(MRTR + Async)*, `write_envelope_offline`
15. `mutate_arrangement` — `add_marker`, `rename_marker`, `delete_marker`, `section_edit`, `chord_edit`, `set_key` *(MRTR on delete)*
16. `control_recording` — `setup`, `record` *(MRTR + Async)*, `bounce` *(Async)*
17. `control_show_page` — `select_setlist`, `select_patch`, `select_player`, `next`, `prev`, `manage_items`, `perform`, `playback_mode`
18. `edit_song_file` — `mix_edit`, `chord_edit`, `controller_edit`, `load_sounds`, `transplant_preset` *(MRTR + 2PC CoW)*

### Composed High-Level MCP Tools — 2 Tools
19. `workflow_mix_assistant` — Saves safety snapshot → runs ASIO-safe `analyze_track` → compares against reference/target → returns TOON diagnostics and concrete mix adjustments.
20. `workflow_track_setup` — Atomically creates track/instrument → loads preset → inserts plugin chain with settle guards → sets name, color, and bus routing.

### CLI & REPL Surface (`fsp`)
- Global flags: `--json`, `--format <human|toon|json>`, `--verbose`, `--dry-run`, `--confirm`, `--profile <dir>`
- Lifecycle & security: `fsp setup [--yes] [--allow-eval]`, `fsp doctor`, `fsp uninstall`, `fsp mcp serve [--transport stdio|http]`, `fsp mcp install --client <antigravity|claude-code|claude-desktop|cursor|vscode>`, `fsp audit verify-chain`, `fsp ccr <list|get|prune>`
- Offline & DSP: `fsp song <list|read|history|diff|presets|chords>`, `fsp audio <capabilities|capture|analyze>`
- Live DAW: `fsp status`, `fsp transport ...`, `fsp track ...`, `fsp mixer ...`, `fsp plugin ...`, `fsp midi ...`, `fsp cmd <category> <name>`
- Interactive stateful REPL: `fsp` (no args) or `fsp repl`

## Usage Patterns

1. **Always check health before live mutations:** Run `inspect_session(operation="status")` or `fsp doctor --json` first to verify Studio Pro 8.2.2 is open with MCP Bridge loaded.
2. **Default to `response_format: "concise"` and TOON v1.1:** Concise mode saves ~65% tokens; homogeneous arrays (tracks, channels, notes, plugins) encode into TOON v1.1 tabular form (~53% savings). If a payload exceeds 1,200 estimated tokens, `fsp` returns a `ccr://<12-hex>` handle — retrieve it only when needed via `inspect_session(operation="ccr_retrieve", handle=...)` or `fsp ccr get <handle>`.
3. **Use `--dry-run` before risky CLI edits:** Every mutating CLI command honors `--dry-run` and prints the exact staged operation without touching disk or DAW state.
4. **Respect MRTR confirmation tokens:** When an MCP tool returns an MRTR challenge (`InputRequiredResult` with HMAC-SHA256 `state` bound to `SHA256(args)` and a 300 s TTL), present the exact impact summary to the human user and resubmit with the returned confirmation token. On the CLI, pass `--confirm`.
5. **Prefer Plane 2 offline tools for bulk inspection/diffs:** Use `inspect_song_file` or `fsp song read/diff/presets/chords` when inspecting large `.song` files or history snapshots without disturbing the open DAW session.

## Gotchas

- **Fender Studio Pro 8.2.2 `<Timer 200ms>` polling:** On Windows without `loopMIDI`, the bridge polls `mailbox/request.json` every 200 ms via `<Timer interval="200" onTick="onTick_bridgePoll"/>`. Expect ~200–350 ms round-trip latency per live command; do not spam rapid-fire single-parameter calls when a batched operation exists.
- **Localized `Plugins-*.settings`:** Studio Pro 8 writes locale-specific plugin caches (e.g., `x64/Plugins-es.settings`, `x64/Plugins-en.settings`). Always query plugins through `inspect_session(operation="list_plugins")` or `fsp plugin list` — never hardcode `Plugins-en.settings`.
- **UTF-8 BOM in mailbox responses:** SpiderMonkey's `Host.IO.createTextFile` prepends `\u{FEFF}` to `status.json` and `response.json`. `fsp-bridge` strips this automatically; do not read mailbox files raw from shell scripts without stripping BOM.
- **ASIO exclusive mode & WASAPI silence:** When Studio Pro uses an ASIO driver, Windows WASAPI loopback captures digital silence (`peak_dbfs <= -140.0`), which `fsp-dsp` flags as `silence_asio_suspected` (`recommend_bounce: true`). Use `analyze_audio(operation="analyze_track")` (bounce → DSP → undo) instead of `capture_live` on ASIO rigs.
- **VST3 `classID` validation on preset transplant:** `edit_song_file(operation="transplant_preset")` strictly verifies that source and destination plugins share the exact `classID` GUID. Cross-plugin transplants are rejected to prevent DAW crashes.
- **`stdio` hygiene:** Never mix logs into `stdout` when running `fsp mcp serve --transport stdio`. All tracing goes strictly to `stderr`.
- **`live_eval` is disabled by default:** Only available when explicitly launched with `fsp mcp serve --unsafe-allow-eval` AND installed with `fsp setup --allow-eval`.

## Recipe Workflows

### 1. First-Time Installation & Verification
```powershell
fsp setup --yes
fsp mcp install --client antigravity
fsp doctor --json
fsp audit verify-chain --json
```
Then open Fender Studio Pro 8 → **External Devices → Add → Studio One MCP Bridge** (no MIDI port required), open a song, and verify `fsp status --json` shows `"loaded": true`.

### 2. ASIO-Safe Mix Audit & Reference A/B
1. Run `fsp audio capabilities --json` (or `analyze_audio(operation="capabilities")`).
2. If Studio Pro uses ASIO, invoke `workflow_mix_assistant` (or `analyze_audio(operation="analyze_track")` with optional `reference` WAV).
3. Inspect `integrated_lufs`, `true_peak_dbtp`, `lra_lu`, `stereo.low_end_mono_ratio`, and `flags` (`clipping_detected`, `high_true_peak`, `phase_correlation_low`, `low_end_not_mono`).
4. Apply targeted EQ/gain changes via `mutate_mixer` / `mutate_plugins`, then re-measure.

### 3. Safe Offline `.song` Diff & Preset Transplant
```powershell
fsp song history "C:\Users\Me\Documents\Studio Pro\Songs\Track1\Track1.song" --format toon
fsp song diff older.song newer.song --format toon
fsp song presets donor.song --format toon
```
Then call `edit_song_file(operation="transplant_preset", ...)` to write a new Copy-on-Write `.song` output path (never overwriting the original in place without `.bak`).

## Composed-Call Examples

### Example 1: Track Setup in One Atomic Call (`workflow_track_setup`)
```json
{
  "tool": "workflow_track_setup",
  "arguments": {
    "track_name": "Lead Vox",
    "track_kind": "audio",
    "bus": "Vocals Bus",
    "color": "#E05A47",
    "inserts": ["Pro EQ3", "Compressor", "Room Reverb"],
    "response_format": "concise"
  }
}
```

### Example 2: Mix Assistant Against a Reference Master (`workflow_mix_assistant`)
```json
{
  "tool": "workflow_mix_assistant",
  "arguments": {
    "track": "Master",
    "reference_wav": "C:\\References\\TargetMaster.wav",
    "target_lufs": -14.0,
    "response_format": "concise"
  }
}
```

### Example 3: CLI Batch Inspection with TOON Output
```powershell
fsp --format toon song list --limit 10
fsp --format toon plugin list --query "EQ"
fsp --json audio analyze mix.wav --reference ref.wav
```

## Anti-patterns

- **Do NOT bypass MRTR or `--confirm` on destructive operations:** Never blindly auto-confirm track deletion, event deletion, or `.song` overwrites without explicit user approval.
- **Do NOT use `capture_live` when `silence_asio_suspected` is flagged:** Switch immediately to `analyze_track` (bounce → DSP → undo) or offline `analyze_wav`.
- **Do NOT overwrite an open `.song` file in place:** Always write via 2PC CoW to a new path or trigger `reload_song` through the safe save/close/write/reopen lifecycle.
- **Do NOT pass unknown JSON fields to MCP tools:** All tool schemas enforce `#[serde(deny_unknown_fields)]` and return a structured `CallToolResult::error` on schema mismatch.
- **Do NOT poll the bridge in a tight loop when circuit breaker is open (exit code `3`):** Wait for the 15 s cooldown or instruct the user to open a song in Studio Pro 8.
- **Do NOT hardcode `Plugins-en.settings` or `Studio One` paths:** Always rely on `FspPaths::discover` which prioritizes `Fender\Studio Pro 8` and globs `Plugins-*.settings`.
