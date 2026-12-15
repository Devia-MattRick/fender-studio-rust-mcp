# `fsp` 4-Layer Test Plan (CLI-Anything Standard)

This document defines the 4-layer verification plan for `fsp-rs` (`fsp-core`, `fsp-bridge`, `fsp-song`, `fsp-dsp`, `fsp-mcp`, `fsp-cli`) targeting **Fender Studio Pro 8.2.2**.

---

## Layer 1 — Unit & Property-Based Tests (Pure Rust, Offline)

**Goal:** Guarantee mathematical, cryptographic, serialization, and parser invariants with zero external dependencies or DAW process.

- **`fsp-core`**:
  - `FspError` compactness (`size_of::<FspError>() <= 128`) and deterministic exit codes (`1/2/3/4`).
  - `proptest` round-trip invariants for **TOON v1.1** (`decode(&encode(&v)) == v`).
  - **CCR Dual** offload, handle validation (`ccr://<12-hex>`, path traversal rejection), and LRU eviction.
  - **AuditChain** SHA-256 hash chain append, verification, and tamper detection (`broken_at_index`).
  - **MRTR** HMAC-SHA256 `RequestStateCodec` binding to `SHA256(args)`, single-use nonce replay rejection, and TTL expiry.
  - **2PC Staging** (`cap-std`) anti-TOCTOU confinement and atomic commit/rollback.
  - Multi-locale `Plugins-*.settings` XML parsing and Windows/POSIX `file:///` URI conversion.
- **`fsp-bridge`**:
  - `BridgeActor` round-trip with UTF-8 BOM stripping, DAW error passthrough without tripping breaker, and 3-state `CircuitBreaker` (`Closed -> Open -> HalfOpen -> Closed`).
  - `install_bridge` dry-run vs real install, valid `studio-one-mcp.package` ZIP structure, deterministic 12-char build hash, `uninstall_bridge`, and `run_doctor`.
- **`fsp-song`**:
  - Byte-exact ZIP preservation (entry order, `Stored` vs `Deflated`, UTF-8 BOM).
  - XML attribute splicing, UBJSON byte-span patching, MIDI CC shape generators (`ramp/vibrato/scoop/fall`), Krumhansl-Schmuckler key estimation, `classID`-validated preset transplanting, and structural `.song` diff.
- **`fsp-dsp`**:
  - EBU R128 loudness (`-14 LUFS` 1 kHz sine verification), anti-phase stereo correlation (`-1.0` -> `phase_correlation_low`), low-end mono check (`80 Hz` anti-phase -> `low_end_not_mono`), digital silence (`<= -140 dBFS` -> `silence_asio_suspected`), and A/B reference delta accuracy.

**Command:**
```powershell
cargo test --workspace
cargo test --doc --workspace
```

---

## Layer 2 — CLI & REPL Contract Tests (`fsp-cli`)

**Goal:** Verify CLI-Anything compliance: argument parsing, global flags, dual-mode output (`human`/`json`/`toon`), deterministic exit codes, safety gates, and idempotent client installation.

- **Argument Parsing (`cli.rs`)**:
  - Global flags `--json`, `--format <human|toon|json>`, `--verbose`, `--dry-run`, `--confirm`, `--profile <dir>`.
  - `--json` overrides `--format`.
  - No subcommand launches REPL (`command == None`).
  - Invalid enum values and missing required arguments fail cleanly with exit code `2`.
- **Output Formatting (`output.rs`)**:
  - Homogeneous arrays render as aligned ASCII tables in `human`, pretty JSON in `json`, and tabular TOON v1.1 (`[N] cols:`) in `toon` with lossless round-trip.
  - `DoctorReport` renders `[PASS]`/`[WARN]`/`[FAIL]`/`[INFO]` badges and `fix:` hints.
- **MCP Client Installer (`mcp_install.rs`)**:
  - Idempotent JSON merge into `mcpServers` (`antigravity`, `claude-code`, `claude-desktop`, `cursor`) and `servers` (`vscode`).
  - Preserves unrelated keys and existing MCP servers.
  - Creates a one-time `.bak` backup on first modification; second run reports `already_configured: true` without clobbering `.bak`.
  - `--dry-run` performs zero filesystem writes.
  - Rejects corrupt JSON with `ErrorKind::Validation` (exit code `2`).
- **Safety Gates & Exit Codes (`main.rs`)**:
  - `fsp track remove <name>` without `--confirm` returns exit code `4` (`SecurityVeto`).
  - `fsp audit verify-chain` returns `0` on valid chain and `4` on tampered chain.
  - `tracing_subscriber` writes strictly to `stderr` (`stdout` stays 100% pure JSON/TOON/JSON-RPC).

**Command:**
```powershell
cargo test -p fsp-cli
```

---

## Layer 3 — MCP Protocol & Eval Harness (`fsp-mcp` + `evals/eval_cases.json`)

**Goal:** Verify `rmcp 3.14.0` protocol conformance (`2026-07-28` + `2025-11-25`), cancel safety, schema strictness, dual output, and MRTR gates in-memory (no live DAW required).

- **In-memory `tokio::io::duplex` transport tests**:
  - `initialize` → `tools/list` returns exactly 20 curated tools in deterministic order (never `live_eval` unless `--unsafe-allow-eval`).
  - `notifications/cancelled` aborts in-flight calls cleanly via `tokio::select! { biased; ... }`.
  - `EOF` on client stream triggers graceful shutdown without panic.
- **Schema & Error Channel (SEP-1303 / SEP-834)**:
  - All 20 tools reject unknown fields (`#[serde(deny_unknown_fields)]`) via `Ok(CallToolResult::error(...))`, never `Err(McpError)`.
  - Every `evals/eval_cases.json` case passes against mock bridge responder.
- **Security & Supply Chain Gates**:
  - `cargo fmt --all -- --check`
  - `$env:CARGO_BUILD_WARNINGS="deny"; cargo clippy --workspace --all-targets --all-features --keep-going`
  - `cargo deny check`

---

## Layer 4 — Live E2E Verification (Fender Studio Pro 8.2.2)

**Goal:** Validate real-world interoperability against an active Windows **Fender Studio Pro 8.2.2** installation in a sandbox `.song` session.

1. Run `fsp setup --yes` and verify `fsp doctor --json` passes profile, `Plugins-*.settings` (e.g., `Plugins-es.settings`), device freshness, and `.package` ZIP checks.
2. Launch Fender Studio Pro 8.2.2 with a temporary sandbox `.song` open and **Studio One MCP Bridge** added in External Devices.
3. Verify zero-driver `<Timer interval="200">` polling via `fsp status --json` (`loaded: true`) and `fsp transport tempo 120`.
4. Verify live track creation (`fsp track add "E2E Vox"`), mixer control (`fsp mixer set "E2E Vox" --volume-db -6`), and destructive guard (`fsp track remove "E2E Vox"` blocked with exit code `4` until `--confirm` is passed).
5. Verify ASIO-safe audio analysis (`analyze_audio(operation="analyze_track")`) and confirm `fsp audit verify-chain` reports `valid: true` across all mutations.
