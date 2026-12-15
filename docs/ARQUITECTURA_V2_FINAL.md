# Propuesta Arquitectónica Formal Final (v2.0): `fsp-rs` — Ecosistema Rust MCP (`2026-07-28`) + CLI (`CLI-Anything`) de Alcance Máximo para Fender Studio Pro 8

> [!IMPORTANT]
> **Re-evaluación completada:** Tras auditar recursivamente **`rust-engineering-master`** (SSOT Rust 1.100.1 / Edition 2024 + Especialista Rust MCP & Code Mode) y **`mcp-agentic-execution-core`** (v3.7.0, MCP Core `2026-07-28` Stateless-First, Tokenomics/TOON v1.1, MRTR, 2PC Staging, CCR Dual y Observabilidad OTel/Hash Chains), esta **Propuesta Final v2.0** corrige vulnerabilidades críticas de la v1, blinda la concurrencia y el protocolo MCP al estándar vigente de diciembre 2026, y establece un plano de ingeniería listo para ejecutar por sprints.

---

## 1. Auditoría Delta (v1 → v2 Final): 12 Mejoras Críticas Incorporadas

| # | Área | Propuesta v1 | Refuerzo / Corrección en v2 Final | Fuente SSOT |
|---|---|---|---|---|
| **1** | **SDK MCP y CVEs** | `rmcp 1.1+` | **`rmcp >= 3.13.0` obligatorio** (`< 2.0.0` **prohibido** por `CVE-2026-42559` CVSS 8.8 DNS rebinding y `CVE-2026-63127` CVSS 8.2). | `rust-engineering-master` §11 |
| **2** | **Protocolo MCP** | Genérico `stdio`/HTTP | **MCP Core `2026-07-28` Stateless-First + Dual-Era (`2025-11-25`)**: `server/discover` (SEP-2575), orden determinista + `ttlMs`/`cacheScope` (SEP-2549, protege KV cache), cabeceras L7 + `-32020 HeaderMismatch` (SEP-2243), cero features deprecadas. | `rust-engineering-master` §11 · `mcp-agentic-core` §01 |
| **3** | **Frontera Lectura / Escritura** | 18 tools (algunas mixtas `read`+`edit`) | **20 tools con separación estricta Lectura vs. Escritura** (5 `ReadOnly` puras + 13 `Mutating`/`Destructive` + 2 `Composed`), cumpliendo ≤ 25 tools (`mcp-anything` Grade A) y políticas de reintento/auditoría limpias. | `rust-engineering-master` §11 §4.1 |
| **4** | **Contratos, Errores y Tokenomics** | Compacto + `verbose` | **Salida Dual (SEP-834)** (`content` en **TOON v1.1** `-53.1%` tokens / Markdown + `structuredContent` validado contra **`outputSchema`** — evita caídas de −22.7 a −39.5 pts en precisión LLM), **`response_format: "concise" \| "detailed"`** (`-65%`), **Doble Canal de Errores (SEP-1303)** (`Ok(CallToolResult::error)` para autocorrección), `SchemaSettings::draft2020_12()` + `inline_subschemas = true` + `#[serde(deny_unknown_fields)]`. | `rust-engineering-master` §11 §4 · `mcp-agentic-core` §02, §03 |
| **5** | **Operaciones Largas** | Llamadas síncronas bloqueantes | **Extensión Async Tasks (`io.modelcontextprotocol/tasks`, SEP-2663)** con polling `tasks/get` + `tasks/update` para `record`, `write_automation_live`, `audio_capture` y `bounce` largos. | `mcp-agentic-core` §01, §06 |
| **6** | **Confirmación Humana (HITL)** | Flag `confirm: true` simple | **Protocolo Criptográfico MRTR (SEP-2322)**: `InputRequiredResult` + `RequestStateCodec` **HMAC-SHA256** vinculando `ahash = SHA256(args)`, `nonce` single-use y TTL ≤ 300 s (con fallback limpio a `--confirm` en CLI y clientes `2025-11-25`). | `mcp-agentic-core` §06 · `rust-engineering-master` §11 |
| **7** | **Concurrencia y Cancelación** | `tokio::sync::Mutex` en buzón | **Patrón Actor (`mpsc` acotado + `oneshot`)** cancel-safe (`tx.reserve().await?.send()`), **Circuit Breaker** (3 estados), **corrección centralizada de fuga de cancelación en `rmcp`** (`tokio::select! { biased; () = cancelled.cancelled() => ... }`) y Graceful Shutdown (`CancellationToken` + `TaskTracker`). | `rust-engineering-master` §04, §11 §5.2 |
| **8** | **Higiene `stdio` y Seguridad FS** | Permisos básicos de carpeta | **`#![deny(clippy::print_stdout)]`** en `fsp-mcp`, logs exclusivamente en `stderr`, **`cap-std`** (confinamiento anti-TOCTOU/symlink) y **2PC Staging Anti-TOCTOU** (`.staging_<id>/` → verificación → commit atómico / rollback). | `rust-engineering-master` §05, §11 · `mcp-agentic-core` §05 |
| **9** | **Payloads Masivos (.song / 256 ch)** | Devolver todo con `verbose` | **Protocolo CCR Dual**: volcados > 1.200 tokens se persisten en disco LRU (200 MB) con handle SHA-256 (`ccr://<hash>`) devolviendo solo el resumen TOON al LLM (recuperable sin pérdida). | `mcp-agentic-core` §05 |
| **10** | **Observabilidad y Forense** | Logging local | **OTel GenAI (`SEP-414` `traceparent` en `params._meta`, `gen_ai.provider.name`)** con captura de payloads apagada por defecto + **Hash Chain SHA-256 append-only (`forensic_chain.jsonl`)** verificable en frío (`fsp audit verify-chain`). | `mcp-agentic-core` §08 · `rust-engineering-master` §06 |
| **11** | **Estrategia Code Mode (TCO)** | No evaluado explícitamente | **Decisión TCO fundamentada (ADR):** **NO activar Code Mode en v1** (en catálogos de ~20 tools de 1–2 pasos encarece +51 % a +86.5 % con prompt caching y empeora latencia). Usar **MCP Clásico curado + TOON v1.1 + CLI Nativa (`fsp` + `SKILL.md`)** para bucles internos, y reservar Code Mode (`monty` / `wasmtime`) solo si en el futuro se orquesta un gateway multi-DAW/multi-servidor (> 50 tools). | `mcp-agentic-core` §02, §09 · `rust-engineering-master` §11 §7 |
| **12** | **Calidad, Gobernanza y Distribución** | Tests básicos + binario local | **Rust Edition 2024 SSOT** (`[workspace.lints]`, `rust-toolchain.toml` = `1.100.1`, `thiserror 2.0` ≤ 128 B, `mimalloc`, `[profile.min-size]`), **Pirámide 5 niveles + 5 Puertas `pmcp test` + `rust_audit_gate.py` + `mcp-anything grade ≥ 95`**, **`AGENTS.md` + `docs/agents/rust.md`** (anti-alucinación `rmcp` verificando `Cargo.lock`) y distribución **`cargo-dist` + npm `optionalDependencies`** (sin exigir MSVC a usuarios finales). | `rust-engineering-master` §01, §06, §08, §11 |

---

## 2. Entorno Local Verificado y Restricciones Reales de Fender Studio Pro 8.2.2

Verificado directamente sobre este equipo Windows:
- **DAW:** `C:\Program Files\Fender\Studio Pro 8\Studio Pro.exe` — **Fender Studio Pro `8.2.2.115879`**.
- **Perfil y Locale:** `C:\Users\MattRick\AppData\Roaming\Fender\Studio Pro 8\` con **`x64\Plugins-es.settings`** (idioma español → nuestro lector de DB usará glob `Plugins-*.settings` + `DataStore.db`, corrigiendo el bug hardcodeado `Plugins-en.settings` de otros repos).
- **Red UCNET:** `remoteservice.settings` ya tiene `Remote.networkServerEnabled="1"` (habilita investigación opcional en Fase 4).
- **Zero-Driver en Windows:** `loopMIDI` no está instalado y **no es necesario** gracias al `<Timer interval="200" onTick="onTick_bridgePoll"/>` nativo validado en Studio Pro 8 (`fender-studio-mcp` v0.4.0), manteniendo `midir` + Note 119 como acelerador opcional (< 15 ms).
- **Toolchain Rust:** **`rustc 1.100.1` / `cargo 1.100.1`** ya disponibles localmente.

---

## 3. Arquitectura Definitiva: Núcleo Único Rust + 4 Planos + Control Plane Hardened

```mermaid
flowchart TB
    subgraph Clients["Clientes IA y Operadores"]
        LLM["Antigravity / Claude / Cursor\nMCP 2026-07-28 + 2025-11-25"]
        Term["Terminal / CI / Agentes CLI\nCLI-Anything + SKILL.md"]
    end

    subgraph Bin["Binario Único Rust: fsp.exe (Edition 2024 | mimalloc | cargo-dist)"]
        subgraph Frontends["Interfaces Duales (Paridad 100%)"]
            MCP["fsp-mcp (rmcp >= 3.13.0 + schemars 1.x)\n20 Tools Grade-A | Dual-Era | MRTR HMAC\nAsync Tasks SEP-2663 | TOON v1.1 + outputSchema\nstdio (stderr-only) + Streamable HTTP (127.0.0.1)"]
            CLI["fsp-cli (clap v4 + rustyline REPL)\n--json | --format toon | --dry-run | --confirm\nsetup | doctor | audit | uninstall | mcp install"]
        end

        subgraph Core["fsp-core (Control Plane + Seguridad + Resiliencia)"]
            SEC["Políticas de Impacto + MRTR RequestStateCodec\n2PC Staging Anti-TOCTOU (cap-std)\nCCR Dual Store (LRU 200MB) + Hash Chain SHA-256"]
            OBS["OTel GenAI (SEP-414 traceparent) + tracing stderr\nCircuit Breaker + Graceful Shutdown (CancellationToken)"]
        end

        MCP --> Core
        CLI --> Core
    end

    subgraph Planes["Arquitectura Híbrida de 4 Planos"]
        P1["Plano 1: fsp-bridge (Actor mpsc+oneshot)\nSpiderMonkey (<Timer 200ms> + MIDI 119 opcional)\n+ Extensiones .package (McpEdit / McpTrackEdit)\nSettle Guards (1500ms/500ms) + deferCommand"]
        P2["Plano 2: fsp-song (Offline Copy-on-Write)\nZIP Preserve + XML Splice + UBJSON Byte-Span Patcher\nMIDI CC/Shapes | Envelopes | Presets | Chords | Diff"]
        P3["Plano 3: fsp-dsp (100% Rust nativo)\nBounce-to-Analyze (ASIO-safe) + WASAPI Loopback\nebur128 (LUFS/LRA/TruePeak) + rustfft (6 bandas)"]
        P4["Plano 4 [Fase 4 Opcional]: fsp-probe-vst3\nPlugin Sonda VST3 en Rust (nice-plug/nih-plug)\n3 hilos lock-free (rtrb) en Listen Bus + ARA 2 / UCNET"]
    end

    LLM --> MCP
    Term --> CLI
    Core --> P1
    Core --> P2
    Core --> P3
    Core -.-> P4

    P1 <-->|"Buzón JSON atómico\n(cap-std + BOM strip)"| DAW["Fender Studio Pro 8.2.2"]
    P2 <-->|"2PC Staging -> .bak -> Close -> Write -> Reopen"| SONG[".song / .preset / DataStore.db"]
    P3 -->|"WAV / PCM"| DAW
    P4 -.->|"TCP Localhost"| DAW
```

---

## 4. Estructura del Cargo Workspace (`Edition 2024`, `resolver = "3"`)

Siguiendo `rust-engineering-master/references/01-toolchain-edition-workspace.md` (estructura plana `crates/`, 6–7 crates con límites de dominio reales, dependencias centralizadas con `default-features = false` y lints heredados):

```text
fsp-rs/
├── Cargo.toml                  # Workspace root (edition = "2024", resolver = "3", [workspace.lints])
├── rust-toolchain.toml         # channel = "1.100.1" (MSRV Triple Agreement: 1.88+ para rmcp 3.13)
├── clippy.toml                 # msrv = "1.88", max-fn-params-bools = 1, allow-unwrap-in-tests = true
├── rustfmt.toml                # edition = "2024", max_width = 100
├── deny.toml                   # cargo-deny: licencias, vulnerabilidades, veto de OpenSSL/ring/async-std
├── AGENTS.md                   # Reglas para agentes IA (verificar Cargo.lock / ~/.cargo/registry/src/ antes de usar rmcp)
├── docs/
│   ├── agents/rust.md          # Postura autoritativa del repositorio
│   └── adr/                    # ADR-001 (Stack Rust/rmcp 3.13), ADR-002 (Errores), ADR-003 (No Code Mode v1), ADR-004 (Actor IPC)
├── crates/
│   ├── fsp-core/               # Dominio puro, errores (thiserror 2.0 <= 128B), paths multi-locale, TOON v1.1, CCR, Hash Chain, 2PC (cap-std)
│   ├── fsp-bridge/             # Actor IPC (mpsc + oneshot), Circuit Breaker, MIDI Doorbell (midir), settle/until, ZIP builder (.package)
│   ├── fsp-song/               # Parser/Patcher .song (zip + quick-xml + UBJSON byte-spans + shapes + Krumhansl-Schmuckler + diff + reload)
│   ├── fsp-dsp/                # Analizador DSP puro Rust (hound + ebur128 + rustfft) + captura WASAPI (wasapi)
│   ├── fsp-mcp/                # Servidor MCP (rmcp >= 3.13.0, schemars 1.x, cancel-safe call_tool, MRTR HMAC, SEP-2549/2243/2663/414)
│   ├── fsp-cli/                # Binario único `fsp` (clap v4, rustyline REPL, anyhow, mimalloc, setup/doctor/audit/mcp install)
│   └── fsp-probe-vst3/         # [Fase 4] Plugin sonda VST3 en Rust (nice-plug/nih-plug, 3 hilos lock-free)
├── bridge-js/                  # Scripts SpiderMonkey incrustados vía include_str!() (StudioOneMCP/ + EditTasks/)
├── skills/
│   └── SKILL.md                # Manual semántico 7 secciones (CONTRACT.md + CLI-Anything)
└── evals/
    ├── eval_cases.json         # Casos direct + agent para `mcp-anything eval`
    └── scenarios.yaml          # Escenarios deterministas para `pmcp test` (Puerta 3)
```

### Guardarraíles de Compilación (`[workspace.lints]` Obligatorios)
- **`[workspace.lints.rust]`:** `unsafe_code = "forbid"`, `unsafe_op_in_unsafe_fn = "deny"`, `rust_2018_idioms = { level = "warn", priority = -1 }`, `missing_debug_implementations = "warn"`, `unreachable_pub = "warn"`, `unexpected_cfgs = "warn"`.
- **`[workspace.lints.clippy]`:** `pedantic = { level = "warn", priority = -1 }`, `unwrap_used = "deny"`, `expect_used = "deny"` (en libs), `print_stdout = "deny"` (en `fsp-mcp`), `allow_attributes_without_reason = "deny"`, `mod_module_files = "warn"`, `large_futures = "warn"`, `fn_params_excessive_bools = "warn"`, `panic_in_result_fn = "warn"`.
- **`[workspace.lints.cargo]` (Rust 1.100+):** `unused_dependencies = "deny"`.
- **Reglas `M-DESIGN-FOR-AI`:** Ruta canónica única por ítem (`M-SINGLE-ITEM-PATH`), cero glob re-exports (`pub use foo::*;`), cero comentarios de historia editorial, y uso obligatorio de `#[expect(lint, reason = "...")]`.

---

## 5. Catálogo Consolidado Final: 20 Herramientas MCP (Separación Estricta Lectura/Escritura)

Todas las herramientas cumplen:
- Nombres portables **`^[a-z0-9_-]{1,48}$`** (compatibles con Antigravity, Claude, OpenAI, Bedrock y Cursor).
- Esquemas **`SchemaSettings::draft2020_12()` + `inline_subschemas = true` + `#[serde(deny_unknown_fields)]`**.
- **Salida Dual (SEP-834):** `content` en **TOON v1.1** (o Markdown compacto) + `structuredContent` validado contra **`outputSchema`**, con parámetro `response_format: "concise" | "detailed"` (conciso por defecto; payloads > 1.200 tokens derivan automáticamente a **CCR Dual** con handle `ccr://<sha256>`).
- **Doble Canal de Errores (SEP-1303):** Errores de negocio/DAW/validación retornan `Ok(CallToolResult::error(...))` con instrucción accionable.

### A. Herramientas de Lectura Pura (`readOnlyHint: true`, `destructiveHint: false`, `idempotentHint: true`) — 5 Tools

| # | Herramienta MCP | Operaciones (`operation` enum) | Plano |
|---|---|---|---|
| 1 | `inspect_session` | `status`, `song`, `tracks`, `changes`, `io`, `key`, `list_commands`, `list_macros`, `list_plugins`, `ccr_retrieve` | Vivo + DB + CCR |
| 2 | `inspect_mixer` | `channels` (incl. `InputFX` y `hardware`), `meters`, `inserts`, `note_fx`, `sends`, `panner`, `plugin_params`, `instrument_params`, `list_snapshots` | Vivo |
| 3 | `inspect_midi_arrangement` | `notes`, `events`, `fades`, `takes`, `markers`, `sections`, `chords`, `tempo_map`, `time_signatures`, `midi_cc` | Vivo + Offline |
| 4 | `inspect_song_file` | `list_songs`, `read_song`, `history`, `diff`, `mixer`, `instruments`, `presets`, `score` | Offline `.song` |
| 5 | `analyze_audio` | `capabilities`, `capture_live` *(Async Task SEP-2663)*, `analyze_wav`, `analyze_track` *(bounce→DSP→undo, ASIO-safe)* | DSP Rust |

### B. Herramientas de Mutación y Control (`readOnlyHint: false`) — 13 Tools

| # | Herramienta MCP | Impacto / Gate | Operaciones (`operation` enum) | Plano |
|---|---|---|---|---|
| 6 | `control_transport` | Reversible | `play`, `stop`, `toggle_play`, `rewind`, `forward`, `rtz`, `set_tempo`, `tempo_edit`, `set_position`, `set_loop`, `time_signature`, `metronome` | Vivo |
| 7 | `manage_session` | **MRTR / Confirm** en destructivas | `save`, `save_new_version`, `undo`, `redo`, `reload_song`, `run_command`, `run_macro` | Vivo |
| 8 | `mutate_tracks` | **MRTR / Confirm** en `remove` | `add`, `add_instrument`, `add_bus_vca`, `select`, `state` (`arm/monitor/mute/solo/hide/duplicate/showAll`), `edit` (`rename/color/move/route/folder/delay/set_instrument/remove`), `takes` | Vivo + `.package` |
| 9 | `mutate_mixer` | Reversible | `set_channel` (`volume/pan/mute/solo/arm/monitor/inputFX`), `set_panner`, `set_send`, `add_fx_send`, `route_existing_bus`, `set_io`, `snapshot_save`, `snapshot_restore` | Vivo + Offline |
| 10 | `mutate_plugins` | Reversible | `add_insert`, `bypass_insert`, `add_note_fx`, `remove_note_fx`, `set_param`, `set_instrument_param`, `load_sounds`, `snapshot_save`, `snapshot_restore` | Vivo + Offline |
| 11 | `mutate_events` | **MRTR / Confirm** en `delete` | `select`, `create_part`, `edit` (`move/gain/fade/crossfade/mute/split/trim/merge/duplicate/copy/shared/separate/delete`), `time_edit` | Vivo + `.package` |
| 12 | `mutate_midi_notes` | Reversible (1 undo) | `add`, `edit` (`transpose/velocity/move/length/quantize/humanize/legato/fixed_length/scale/delete`) | Vivo + `.package` |
| 13 | `mutate_midi_cc` | Copy-on-Write / Reload | `write_points`, `apply_shape` (`ramp/vibrato/scoop/fall`), `clear` *(parcheo UBJSON `.musicx`)* | Offline / Reload |
| 14 | `mutate_automation` | **MRTR / Confirm** + Async Task | `set_mode`, `write_live` *(MRTR + SEP-2663)*, `write_envelope_offline` (`Envelopes/*.envelopex`) | Vivo + Offline |
| 15 | `mutate_arrangement` | **MRTR / Confirm** en borrados | `add_marker`, `rename_marker`, `delete_marker`, `section_edit` (`add/rename/resize/move/copy/delete/goto/sync/from_markers`), `chord_edit`, `set_key` | Vivo + Offline |
| 16 | `control_recording` | **MRTR / Confirm** + Async Task | `setup` (punch, modos, puerto entrada), `record` *(MRTR + SEP-2663)*, `bounce` (`inPlace`/`toNewTrack`, *SEP-2663*) | Vivo |
| 17 | `control_show_page` | Reversible | `select_setlist`, `select_patch`, `select_player`, `next`, `prev`, `manage_items`, `perform`, `playback_mode` | Vivo |
| 18 | `edit_song_file` | **MRTR / Confirm** (2PC CoW) | Mutación offline estrictamente a ruta nueva (`.staging_<id>` + `cap-std`): `mix_edit`, `chord_edit`, `controller_edit`, `load_sounds`, `transplant_preset` (valida `classID` VST3) | Offline `.song` |

### C. Herramientas Compuestas de Alto Nivel (`ComposedTool`) — 2 Tools

| # | Herramienta MCP | Flujo Compuesto | Plano |
|---|---|---|---|
| 19 | `workflow_mix_assistant` | Guarda snapshot de seguridad → ejecuta `analyze_track` (ASIO-safe) → compara contra objetivo/referencia → devuelve diagnóstico TOON + recomendaciones accionables listas para aplicar | Compuesta |
| 20 | `workflow_track_setup` | En 1 paso atómico: crea pista/instrumento → carga preset/sonido → inserta cadena de plugins (con settle guards) → aplica color, nombre y ruteo a bus | Compuesta |

*(Nota: `live_eval` permanece estrictamente fuera del catálogo; solo se inyecta si el usuario lanza explícitamente `fsp mcp serve --unsafe-allow-eval` en desarrollo).*

---

## 6. Interfaz CLI (`fsp` bajo Estándar `CLI-Anything`)

El mismo binario `fsp.exe` expone toda la superficie anterior más comandos operativos exclusivos de consola:
- **Flags globales obligatorios:** `--json`, `--format <human|toon|json>`, `--verbose`, `--dry-run`, `--confirm`, códigos de salida deterministas (`0` OK, `1` error DAW/operativo, `2` argumentos, `3` DAW desconectado/circuit open, `4` veto de seguridad/MRTR).
- **Gestión, Diagnóstico y Forense:**
  - `fsp setup [--yes] [--profile <dir>] [--midi-port <name>] [--dry-run]`
  - `fsp doctor [--json]` (verifica Studio Pro `8.2.2`, `Plugins-*.settings`, frescura `.package` vs `ping.build`, `<Timer>`/MIDI, WASAPI/ASIO, registro de clientes MCP y cadena forense)
  - `fsp mcp serve [--transport stdio|http] [--host 127.0.0.1] [--port 8787]`
  - `fsp mcp install --client <antigravity|claude-code|claude-desktop|cursor|vscode>` (merge idempotente con `.bak`)
  - `fsp audit verify-chain [--json]` (verifica integridad criptográfica de `forensic_chain.jsonl`)
  - `fsp ccr list | get <handle> | prune` (inspección del almacén CCR)
  - `fsp uninstall`
- **Operación DAW y Batch:** `fsp inspect ...`, `fsp transport ...`, `fsp track ...`, `fsp mixer ...`, `fsp plugin ...`, `fsp midi ...`, `fsp cc ...`, `fsp auto ...`, `fsp arrange ...`, `fsp song ...`, `fsp audio ...`, `fsp snapshot ...`, `fsp cmd <cat> <name>`.
- **REPL Interactivo (`fsp` sin argumentos o `fsp repl`):** Contexto persistente (`session`, `selected_track`, `active_song`), historial, autocompletado por `Tab`, y comandos `status`, `undo`, `redo`, `diff`, `history`, `exit`.

---

## 7. Verificación, CI/CD en 3 Cadencias y Distribución

1. **Pirámide de Verificación (5 Niveles) + 5 Puertas (`pmcp test`):**
   - **Nivel 1:** `cargo nextest run --workspace --locked` + `cargo test --doc` + snapshots **`cargo insta`** (JSON Schemas y salidas TOON/Markdown) + pruebas de integración en memoria con **`tokio::io::duplex`** (incluyendo cancelación `notifications/cancelled` y cierre `EOF`).
   - **Nivel 2:** **`proptest`** (invariantes round-trip TOON v1.1, XML splice, UBJSON byte-spans) + **`cargo-mutants --test-tool=nextest`** en `fsp-song` y `fsp-core`.
   - **Nivel 3:** **`cargo-fuzz`** sobre parsers XML/UBJSON/ZIP y decodificador de `response.json`.
   - **Nivel 4 (Calidad y Conformidad MCP):** **`mcp-anything grade --min-score 95`**, **`mcp-anything eval`**, `@modelcontextprotocol/conformance` (eras `legacy` y `modern`), y las **5 Puertas `pmcp test`** (`smoke`, `conformance`, `scenarios`, `load`, `pentest`).
   - **Nivel 5 (E2E Real):** Suite opt-in contra tu **Fender Studio Pro 8.2.2** en sesión sandbox temporal.
2. **Quality Gate Local y Supply Chain:**
   - Script `rust_audit_gate.py` + `cargo-deny` + `cargo-audit` + `cargo-vet` + `CARGO_BUILD_WARNINGS=deny` en PRs.
3. **Empaquetado Zero-Friction (`cargo-dist`):**
   - Perfil `[profile.min-size]` (`opt-level = "z"`, `lto = true`, `codegen-units = 1`, `strip = true`), publicación multiplataforma con **`cargo-dist`** (Windows/macOS/Linux) + lanzador opcional npm (`optionalDependencies`) y manifiesto `server.json` / `.mcpb`.

---

## 8. Confirmación Final para Iniciar Roadmap y Sprints

Con esta **Propuesta Formal Final v2.0**, el diseño queda cerrado a nivel arquitectónico, de protocolo, de seguridad y de calidad Rust. Solo confírmame si damos luz verde a las 4 bases operativas para que redacte de inmediato el **Roadmap detallado y el plan de Sprints (en formato ejecutable por tareas atómicas)**:

1. **Binario y Workspace:** `fsp` (`fsp.exe`) en Cargo Workspace `k:\fender-studio-pro-mcp\` (Edition 2024, `rmcp >= 3.13.0`, moviendo/ignorando los 4 repos de referencia en `references/`).
2. **Catálogo MCP:** **20 herramientas** con separación estricta Lectura/Escritura, salida dual **TOON v1.1 + `outputSchema`**, **MRTR HMAC-SHA256** y **Async Tasks SEP-2663** (sin Code Mode en v1 por TCO).
3. **Estrategia Windows:** `<Timer>` nativo de Studio Pro 8 como modo cero-drivers por defecto + `midir` opcional + `Plugins-*.settings` multi-idioma + `analyze_track` ASIO-safe.
4. **Fases 1 → 4:** Fase 1 (Fundaciones + Plano 1 Vivo + CLI/REPL) → Fase 2 (Plano 2 `.song` UBJSON/XML 2PC) → Fase 3 (Plano 3 DSP Rust + Certificación Grade-A/5 Puertas) → Fase 4 Opcional (Plugin Sonda VST3 en Rust `nice-plug` 3 hilos lock-free / ARA 2 / UCNET).
