# PSD Técnico — Product Specification Document (`fsp-rs`)

> **Contenido:** SDD (System Design Document) · ADRs (`ADR-001`..`ADR-005`) · TDD (Test-Driven & Verification Design) · Roadmap Técnico de Implementación (Sprints 0–7).  
> **Referencia Maestra:** [`docs/ARQUITECTURA_V2_FINAL.md`](ARQUITECTURA_V2_FINAL.md) · [`docs/PRD.md`](PRD.md)

---

## 1. SDD — System Design Document

### 1.1 Topología del Workspace Rust (Clean Modular Architecture)

```text
fsp-cli (binario `fsp`) ──┬──► fsp-mcp (rmcp 3.14.0, 20 tools, stdio + Streamable HTTP)
                          ├──► fsp-bridge (Actor IPC, Circuit Breaker, midir, installer, bridge-js/)
                          ├──► fsp-song (ZIP preserve, XML splice, UBJSON spans, shapes, chords, diff)
                          ├──► fsp-dsp (hound, ebur128, rustfft, wasapi, analyze_track)
                          └──► fsp-core (FspError, paths, TOON v1.1, CCR, HashChain, 2PC cap-std, MRTR)
```

**Regla de dependencias:** `fsp-core` no depende de ningún otro crate del workspace ni de Tokio para lógica pura. `fsp-bridge`, `fsp-song` y `fsp-dsp` solo dependen de `fsp-core` (sin dependencias cruzadas entre sí), permitiendo desarrollo y compilación en paralelo. `fsp-mcp` y `fsp-cli` orquestan los 3 planos sobre `fsp-core`.

### 1.2 Protocolo de Buzón Atómico y Máquina de Estados del Actor IPC (`fsp-bridge`)

```mermaid
sequenceDiagram
    participant Caller as fsp-mcp / fsp-cli
    participant Actor as BridgeActor (mpsc cap=32)
    participant CB as CircuitBreaker (3 estados)
    participant FS as Mailbox Dir (cap-std)
    participant DAW as Studio Pro 8 (SpiderMonkey)

    Caller->>Actor: tx.reserve().await?.send(BridgeRequest + oneshot)
    Actor->>CB: check_allow()
    alt Circuit Open
        CB-->>Actor: Err(BridgeCircuitOpen)
        Actor-->>Caller: Err(exit_code=3)
    else Closed / HalfOpen
        Actor->>FS: write request.<uuid>.tmp -> rename request.json
        opt MIDI Doorbell activo
            Actor->>DAW: Note 119 (vel 127 -> 0) via midir
        end
        DAW->>FS: <Timer 200ms> o MIDI callback lee request.json
        DAW->>FS: escribe response.json (UTF-8 BOM + JSON)
        Actor->>FS: poll 20ms, strip \uFEFF, match req.id
        opt Settle Guard
            Actor->>Actor: sleep(PLUGIN_SETTLE_MS=1500 / UNDO_SETTLE_MS=500)
        end
        Actor->>CB: record_success() / record_failure()
        Actor-->>Caller: oneshot::send(Result<Value, FspError>)
    end
```

- **Cancel-Safety:** Los llamadores reservan permiso con `tx.reserve().await?` antes de enviar. En `fsp-mcp`, `ServerHandler::call_tool` compite con `tokio::select! { biased; () = cancelled.cancelled() => ..., res = ... => res }`.
- **Circuit Breaker:** 5 timeouts consecutivos en 60 s abren el circuito; ventana de enfriamiento de 15 s → estado `HalfOpen` permite 1 sonda `ping`.

### 1.3 Esquema de Datos Offline `.song` y Flujo 2PC (`fsp-song`)

- **Preservación ZIP:** Se lee la tabla de directorio central guardando `(name, compression_method)` en orden exacto; al re-empaquetar se respeta cada método (`Stored` vs `Deflated`) y los BOM UTF-8 originales.
- **XML Splice:** Localiza offsets exactos de etiquetas (`<ChannelGroup>`, `<Attributes x:id="Sends">`, `<ChordTrack>`, `<AudioIOAssignment>`) y sustituye solo el tramo afectado, manteniendo intacto el resto del archivo byte a byte.
- **UBJSON Byte-Span Patcher:** `spans_at(buf)` mapea cada entrada de `Performances/*.musicx` y `Envelopes/*.envelopex` (`key_start..end`). Las pistas de notas no editadas se copian como `&[u8]` sin decodificar/re-codificar; las nuevas envolventes CC (`Control/<n>`, Pitch Bend `Control/128`) se codifican en big-endian con enteros mínimos (`i`/`U`/`I`/`l`) y `D` (float64) para `start`/`value`.
- **Flujo 2PC Anti-TOCTOU (`cap-std`):**
  1. Validar sesión y construir ZIP completo en memoria.
  2. Escribir en `.staging_<uuid>/target.song` dentro de un `cap_std::fs::Dir` (prohibición estricta de symlinks y `..`).
  3. Crear respaldo numerado `<song>.bak` (o `<song>.bak.N`).
  4. Si la sesión está abierta en Studio Pro 8: `stop` → `save` → `deferCommand("File", "Close")` → esperar cierre.
  5. Promoción atómica `rename` desde staging → destino (o `rollback()` automático si falla).
  6. Reabrir en Studio Pro 8 (`cmd /c start "" <path>`) y sondear `live_song` hasta reconexión.

### 1.4 Tokenomics, CCR Dual, MRTR y Forense (`fsp-core` + `fsp-mcp`)

- **TOON v1.1:** Arrays homogéneos de objetos se serializan como `[N] col1, col2, ...:\n  v1, v2, ...` (`-53.1%` tokens BPE), con escape de strings que contengan `,`, `: `, `\n` o literales `true`/`false`/`null`/números.
- **CCR Dual:** Si un resultado serializado excede `1.200` tokens estimados (`chars / 4`), se persiste en `%LOCALAPPDATA%\fsp-mcp\ccr\<sha256_12>.json` bajo cuota LRU de `200 MB`, devolviendo al LLM un resumen compacto + `ccr_handle: "ccr://<sha256_12>"` consultable vía `inspect_session(operation="ccr_retrieve")`.
- **MRTR (SEP-2322):** Acciones destructivas generan un token `RequestState` firmado con **HMAC-SHA256** sobre `{ uid, tool, ahash: SHA256(canonical_json(args)), nonce, exp }` (TTL ≤ 300 s). La verificación comprueba firma en tiempo constante, expiración, coincidencia exacta de `ahash` (anti-tampering) y consumo único del `nonce` (anti-replay).
- **Hash Chain Forense:** Cada mutación añade una línea JSON a `forensic_chain.jsonl` enlazada mediante `SHA256(index:ts:prev_hash:handle:tool:ahash:traceparent)`.

---

## 2. ADRs — Architecture Decision Records

### ADR-001: Stack Rust Edition 2024 + `rmcp 3.14.0` + Workspace Plano
- **Decisión:** Adoptar **Rust 1.100.1 / Edition 2024** (`resolver = "3"`, MSRV `1.88`) con **`rmcp 3.14.0`** (SDK oficial MCP Tier 1) y 6 crates en `crates/`.
- **Alternativas descartadas:** Node.js/TypeScript (requiere runtime de 127 MB, 67–162 MB RSS y Python venv aparte para DSP), Python FastMCP (arranque 300–800 ms, GIL en DSP), `rmcp < 2.0.0` (prohibido por `CVE-2026-42559` y `CVE-2026-63127`).
- **Consecuencias:** Binario único `fsp.exe` sin dependencias externas, arranque `< 15 ms`, memoria `< 20 MB`, DSP nativo en el mismo proceso. Exige documentar la inspección de `Cargo.lock` en `AGENTS.md` para evitar alucinaciones de APIs `rmcp`.

### ADR-002: Estrategia de Errores Tipados y Doble Canal MCP (SEP-1303)
- **Decisión:** `thiserror 2.0` en librerías (`FspError` con `Box<ErrorInner>` ≤ 128 bytes), `anyhow` en `fsp-cli`, y doble canal en `fsp-mcp`: errores de validación/DAW/política retornan `Ok(CallToolResult::error(...))` (`isError: true`); solo fallos de protocolo JSON-RPC retornan `Err(McpError)`.
- **Reglas:** `unwrap_used = "deny"`, `expect_used = "deny"` en librerías, mensajes en minúscula sin punto final ni stack traces hacia el LLM.

### ADR-003: 20 Herramientas Curadas (Separación Lectura/Escritura) + TOON v1.1 + CLI Nativa (Sin Code Mode en v1)
- **Decisión:** Exponer **20 herramientas directas** (5 `ReadOnly`, 13 `Mutating`/`Destructive`, 2 `Composed`) con `outputSchema`/`structuredContent`, TOON v1.1 y `response_format: "concise" | "detailed"`. **No** habilitar Code Mode en v1.
- **Justificación TCO:** La evidencia empírica (`mcp-agentic-execution-core` §02 y §09) demuestra que en catálogos de ~20 herramientas con llamadas de 1–2 pasos, Code Mode encarece `+51%` a `+86.5%` (con *prompt caching*) y penaliza latencia. El par **MCP Clásico curado + CLI Nativa `fsp` + `SKILL.md`** es económicamente óptimo.

### ADR-004: Actor IPC Cancel-Safe (`mpsc` + `oneshot`) y `<Timer 200ms>` Zero-Driver en Studio Pro 8
- **Decisión:** Reemplazar `tokio::sync::Mutex` (no cancel-safe) por un **Actor dedicado** con canal acotado `mpsc(32)` + `oneshot` y `tx.reserve().await?`. Usar `<Timer interval="200">` en `StudioOneMCP.surface.xml` como transporte por defecto en Studio Pro 8 (eliminando la obligatoriedad de `loopMIDI` en Windows), manteniendo `midir` Note 119 como acelerador opcional.

### ADR-005: Seguridad en Profundidad (MRTR HMAC, `cap-std` 2PC, Hash Chains y OTel SEP-414)
- **Decisión:** Confinar todo I/O de buzón y `.song` con `cap-std` + 2PC Staging Anti-TOCTOU; proteger mutaciones destructivas con MRTR HMAC-SHA256 (`nonce` single-use); registrar auditoría inmutable en `forensic_chain.jsonl`; prohibir `live_eval` salvo bandera explícita `--unsafe-allow-eval`; enlazar HTTP exclusivamente a `127.0.0.1` validando `Host`/`Origin` (`403`) y cabeceras L7 (`-32020`).

---

## 3. TDD — Test-Driven & Verification Design

Disciplina obligatoria: **Red → Green → Refactor**, prohibiendo tests tautológicos (`M-TAUTOLOGICAL-TESTS`).

| Nivel | Herramienta / Mecanismo | Cobertura Verificada |
|---|---|---|
| **Nivel 1 — Unit & Integration** | `cargo test --workspace --locked` + `cargo test --doc` | Errores, paths multi-locale (`Plugins-es.settings`), Actor IPC + Circuit Breaker, XML splice, UBJSON, formas CC, acordes, DSP (seno 1 kHz a −14 LUFS calibrado), CLI exit codes `0..4`. |
| **Nivel 2 — Snapshots & Properties** | `insta` + `proptest` | Congelamiento de los 20 JSON Schemas Draft 2020-12 y salidas TOON; invariantes round-trip `decode(encode(x)) == x` en TOON y UBJSON. |
| **Nivel 3 — Protocolo en Memoria** | `tokio::io::duplex` | Framing `stdio` limpio (cero bytes fuera de JSON-RPC), cancelación `notifications/cancelled`, MRTR anti-tampering y anti-replay, 2PC anti-symlink, `verify-chain`. |
| **Nivel 4 — Quality Gates & Grado MCP** | `cargo clippy`, `cargo deny check`, `rust_audit_gate.py`, `mcp-anything grade` | Cero warnings (`CARGO_BUILD_WARNINGS=deny`), cero `unwrap()` en prod, cero CVEs/licencias prohibidas, **Grado A (≥ 95/100)** en `mcp-anything grade`. |
| **Nivel 5 — E2E Real** | `fsp setup` + `fsp doctor --json` contra **Fender Studio Pro 8.2.2** | Instalación real en `%APPDATA%\Fender\Studio Pro 8`, `ping` vivo, verificación de `MCP Edit` y `MCP Track Edit`. |

---

## 4. Roadmap Técnico de Implementación (Sprints 0 → 7)

| Sprint | Responsable | Entregables Principales | Criterio de Aceptación (DoD) |
|---|---|---|---|
| **Sprint 0** | Coordinador | `archive/`, `git init`, `docs/` (`ARQUITECTURA_V2_FINAL.md`, `PRD.md`, `PSD_TECNICO.md`, `agents/rust.md`), `AGENTS.md`, Workspace Cargo Edition 2024 + configs (`clippy.toml`, `deny.toml`, `rust-toolchain.toml`). | `cargo check --workspace` verde; `git status` limpio con `archive/` ignorado. |
| **Sprint 1** | Coordinador | `crates/fsp-core`: `FspError`, `paths` multi-locale, `toon` v1.1, `ccr`, `audit` (HashChain), `staging` (2PC `cap-std`), `mrtr` (HMAC). | Todos los tests unitarios + `proptest` de TOON/MRTR/2PC/HashChain pasan; `clippy` cero warnings. |
| **Sprint 2** | Subagente A *(paralelo)* | `bridge-js/` (StudioOneMCP + EditTasks fusionados) + `crates/fsp-bridge` (Actor `mpsc`, Circuit Breaker, `midir`, `settle`, `installer`, `doctor`). | Empaquetado `.package` válido, tests de Actor/CircuitBreaker/BOM/installer en verde. |
| **Sprint 3** | Subagente B *(paralelo)* | `crates/fsp-song`: ZIP preserve, XML splice, UBJSON byte-spans, CC shapes, Krumhansl-Schmuckler chords, presets VST3, `song_diff`, `reload` 2PC. | Round-trip ZIP/XML/UBJSON + `proptest` + tests de shapes/chords/diff en verde. |
| **Sprint 4** | Subagente C *(paralelo)* | `crates/fsp-dsp`: `ebur128`, `rustfft` 6 bandas, correlación/ancho estéreo, `hound`, `wasapi` loopback, `analyze_track` ASIO-safe. | Tests DSP sobre WAV sintéticos calibrados (LUFS/Peak/bandas/estéreo) en verde. |
| **Sprint 5** | Subagente D *(paralelo)* | `crates/fsp-mcp`: `rmcp 3.14.0`, 20 tools Grade-A (5 ReadOnly, 13 Mutating, 2 Composed), Dual-Era, MRTR, Async Tasks SEP-2663, cancel-safe, OTel SEP-414, `stdio` + HTTP. | Tests `tokio::io::duplex` + `insta` snapshots + `#![deny(clippy::print_stdout)]` en verde. |
| **Sprint 6** | Subagente E *(paralelo)* | `crates/fsp-cli`: binario `fsp`, `clap v4`, `rustyline` REPL, `setup`/`doctor`/`audit`/`ccr`/`mcp install`, `skills/SKILL.md`, `evals/`. | CLI `--json`/`--format toon`, REPL, `fsp doctor --json` y `SKILL.md` completos. |
| **Cierre v1.0** | Coordinador | Integración total, `cargo clippy`, `cargo test`, `cargo deny`, `rust_audit_gate.py`, `cargo build --release`, `mcp-anything grade ≥ 95` y `walkthrough.md`. | 100 % de Quality Gates en verde; binario `target/release/fsp.exe` operativo. |
| **Sprint 7** *(Fase 4 Opcional)* | Futuro | `crates/fsp-probe-vst3` (`nice-plug` 3 hilos lock-free en Listen Bus), ARA 2 y análisis PCAP UCNET. | Definido para ciclo post-v1.0 tras validar v1.0 en estudio. |
