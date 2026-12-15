# `fender-studio-rust-mcp` (`fsp-rs`)

**Ecosistema nativo en Rust (Servidor MCP + CLI Agéntico + REPL) de alcance máximo, alta velocidad y grado industrial para Fender Studio Pro 8 (`8.2.2+`) y Studio One 5–7.**

[![Rust Edition 2024](https://img.shields.io/badge/Rust-Edition%202024%20%7C%201.100.1-orange?logo=rust)](https://www.rust-lang.org/)
[![MCP Protocol](https://img.shields.io/badge/MCP-2026--07--28%20%2B%202025--11--25-blue)](https://modelcontextprotocol.io/)
[![rmcp](https://img.shields.io/badge/rmcp-3.14.0-informational)](https://crates.io/crates/rmcp)
[![Safety](https://img.shields.io/badge/unsafe__code-forbid-brightgreen)](#estándares-y-metodologías-únicas-en-el-mercado)
[![Tests](https://img.shields.io/badge/tests-75%2F75%20passing-brightgreen)](#verificación-y-calidad)
[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](#licencia)

---

## Por qué `fsp-rs` es Único e Inigualable en el Mercado

Mientras las integraciones convencionales para DAWs dependen de cadenas pesadas de Node.js + entornos virtuales de Python, exponen 60–80 herramientas planas que saturan el contexto del LLM y carecen de garantías de seguridad o auditoría, **`fsp-rs`** fue diseñado desde cero en **Rust Edition 2024** como **un único binario nativo (`fsp.exe`, 12.78 MB)** con **cero dependencias externas en ejecución**:

- **Velocidad y eficiencia nativas:** Arranque en frío `< 15 ms`, consumo `< 20 MB` RSS (`MiMalloc` + LTO), **DSP 100 % Rust en proceso** (`ebur128` + `rustfft` + `hound` + `symphonia` + `wasapi`, sin Python ni `ffmpeg`).
- **Zero-Driver en Windows (Studio Pro 8):** Opera en vivo mediante `<Timer interval="200">` nativo en SpiderMonkey **sin instalar `loopMIDI`** (con `midir` Note 119 como acelerador opcional `< 15 ms`), y detecta perfiles multi-idioma (`Plugins-es.settings`, `Plugins-en.settings`, `DataStore.db`).
- **Certificado 20/20 en vivo:** Las **20 herramientas MCP** han sido probadas empíricamente contra una instalación real de **Fender Studio Pro `8.2.2.115879`**.

---

## Estándares y Metodologías Únicas en el Mercado

`fsp-rs` combina prácticas de ingeniería de sistemas, tokenomics y ciberseguridad agéntica que no existen juntas en ninguna otra integración de DAW:

| Pilar | Implementación en `fsp-rs` | Beneficio Práctico |
|---|---|---|
| **MCP Core `2026-07-28` + Dual-Era** | SDK oficial **`rmcp 3.14.0`** (`stdio` con `#![deny(clippy::print_stdout)]` + Streamable HTTP `127.0.0.1` con validación `Host`/`Origin` `403` y `/.well-known/mcp`). | Cero CVEs legados (`<2.0` vetado), orden determinista de esquemas y corrección centralizada de fuga de cancelación (`tokio::select! { biased; }`). |
| **Ergonomía Grade-A (20 Tools)** | Separación estricta **Lectura (5)** vs. **Escritura (13)** + **Workflows Compuestos (2)** con `#[serde(deny_unknown_fields)]` y doble canal de errores **SEP-1303**. | Máxima precisión del LLM sin saturar la ventana de contexto ni mezclar políticas de reintento/confirmación. |
| **Tokenomics: TOON v1.1 + CCR Dual** | Codificador/decodificador **TOON v1.1** (`-53.1%` tokens en tablas homogéneas) + descarga automática **CCR Dual** a disco (> 1.200 tokens → `ccr://<sha256>` LRU 200 MB). | Permite consultar los **1.447 comandos nativos** de Studio Pro sin explotar el contexto ni perder un solo dato. |
| **Confirmación MRTR HMAC-SHA256 (SEP-2322)** | Tokens `request_state` firmados vinculando `ahash = SHA256(args)`, `nonce` de uso único y TTL ≤ 300 s. | Protección criptográfica anti-tampering y anti-replay en borrados, grabación y mutaciones críticas. |
| **Transaccionalidad 2PC (`cap-std`)** | Toda escritura `.song` pasa por `.staging_<uuid>/` confinado con `cap-std` (anti-TOCTOU, prohibición de symlinks, Copy-on-Write). | Nunca sobrescribe ni corrompe tu sesión original. |
| **Auditoría Forense Inmutable** | Cadena de hashes **SHA-256 append-only** (`forensic_chain.jsonl`) verificable en frío (`fsp audit verify-chain`). | Trazabilidad criptográfica de cada mutación ejecutada por agentes IA. |
| **Concurrencia Cancel-Safe** | **Actor IPC (`mpsc` + `oneshot`)** con reserva en 2 fases + **Circuit Breaker** de 3 estados + settle guards (`1500 ms` plugins / `500 ms` undo). | Cero deadlocks y protección contra crashes de `dspshell` en Studio Pro 8. |
| **CLI-Anything + REPL con Estado** | El mismo binario `fsp.exe` expone subcomandos `--json` / `--format toon`, códigos de salida deterministas (`0..4`) y **REPL interactivo `rustyline`**. | Igual de potente para humanos, scripts CI y agentes de terminal. |

---

## Arquitectura Híbrida de 4 Planos

```mermaid
flowchart TB
    LLM["Antigravity / Claude / Cursor (MCP)"] --> MCP["fsp-mcp (rmcp 3.14.0 | 20 Tools Grade-A)"]
    CLI_U["Terminal / Scripts / REPL"] --> CLI["fsp-cli (CLI-Anything + rustyline)"]
    MCP --> CORE["fsp-core (TOON v1.1 | CCR Dual | MRTR HMAC | 2PC cap-std | HashChain)"]
    CLI --> CORE
    CORE --> P1["Plano 1: fsp-bridge + bridge-js/\nSpiderMonkey (<Timer 200ms>) + .package (MCP Edit / MCP Track Edit)"]
    CORE --> P2["Plano 2: fsp-song\nZIP Preserve + XML Splice + UBJSON (.musicx MIDI Notes/CC, Presets, Diff)"]
    CORE --> P3["Plano 3: fsp-dsp (100% Rust)\nebur128 + rustfft + symphonia (MP3/WAV Rhythm DSP) + SMF Tipo 1 (EZdrummer 3) + WASAPI"]
    CORE -.-> P4["Plano 4: fsp-probe-vst3\nNúcleo lock-free de 3 hilos + servidor TCP 127.0.0.1:47819"]
```

---

## Catálogo Completo de las 20 Herramientas MCP

| Categoría | Herramientas | Alcance Principal |
|---|---|---|
| **Lectura Pura (5)** | `inspect_session`, `inspect_mixer`, `inspect_midi_arrangement`, `inspect_song_file`, `analyze_audio` | Estado vivo, sesión, pistas, canales, medidores, inserts, sends, panner, marcadores, secciones, `.song` offline (parámetros internos de plugins y presets), captura WASAPI, análisis DSP EBU R128 + FFT 6 bandas y **análisis rítmico DSP MP3/WAV** (`analyze_rhythm`: *onsets*, curva BPM, acentos y secciones). |
| **Mutación y Control (13)** | `control_transport`, `manage_session`, `mutate_tracks`, `mutate_mixer`, `mutate_plugins`, `mutate_events`, `mutate_midi_notes`, `mutate_midi_cc`, `mutate_automation`, `mutate_arrangement`, `control_recording`, `control_show_page`, `edit_song_file` | Transporte, tempo, loop, metrónomo, guardado/undo, pistas/buses/renombrado/color/borrado (MRTR), volumen dB exacto y pan con polaridad calibrada Studio Pro 8, inserción deshacible de plugins (`DeviceEditFunctions.insertDevice`), bypass, automatización, marcadores, **exportación SMF Tipo 1 (`.mid` EZdrummer 3) y reemplazo/creación de eventos MIDI en Plano 2 (`.musicx` UBJSON + `Song/song.xml` 2PC CoW)**, curvas MIDI CC/Pitch Bend y edición offline `.song` 2PC. |
| **Workflows Compuestos (2)** | `workflow_track_setup`, `workflow_mix_assistant` | Creación completa de pista (añadir + renombrar + color + cadena de plugins + volumen en 1 llamada) y diagnóstico de mezcla contra perfiles objetivo (`streaming`, `club_master`, `broadcast`, `mix_bus_headroom`) o referencia A/B. |

---

## Inicio Rápido (3 Pasos)

### 1. Instalar `fsp.exe` (sin compilar ni instalar Rust)
**Instalador Windows PowerShell (1 línea):**
```powershell
irm https://github.com/Devia-MattRick/fender-studio-rust-mcp/releases/latest/download/fsp-installer.ps1 | iex
```
*(También disponible como instalador nativo Windows **[`.msi`](https://github.com/Devia-MattRick/fender-studio-rust-mcp/releases/latest/download/fsp-0.1.0-x86_64.msi)**, paquete de escritorio **`.mcpb`** en [GitHub Releases](https://github.com/Devia-MattRick/fender-studio-rust-mcp/releases), manifiesto oficial [`server.json`](server.json) para el MCP Registry, o compilación local con `cargo build --release --bin fsp`).*

### 2. Instalar el puente en Fender Studio Pro 8 y registrar en tu cliente MCP
Con **Fender Studio Pro 8 cerrado**:
```powershell
.\target\release\fsp.exe setup --yes
.\target\release\fsp.exe mcp install --client antigravity
# También soporta: claude-code, claude-desktop, cursor, vscode
```

### 3. Vincular `MCP Bridge` en Studio Pro 8 (una sola vez, sin `loopMIDI`)
1. Abre **Fender Studio Pro 8** → **Opciones → Dispositivos externos → Agregar...**
2. Selecciona **`studio-one-mcp` → `MCP Bridge`**, deja *Recibir desde* y *Enviar a* en **`Ninguno`**, y pulsa **OK**.
3. Abre una sesión y verifica:
```powershell
.\target\release\fsp.exe doctor --json
.\target\release\fsp.exe status --json
.\target\release\fsp.exe audit verify-chain --json
```

---

## Documentación y Guías del Repositorio

- **Arquitectura Maestra:** [`docs/ARQUITECTURA_V2_FINAL.md`](docs/ARQUITECTURA_V2_FINAL.md)
- **Requisitos (PRD):** [`docs/PRD.md`](docs/PRD.md)
- **Especificación Técnica (SDD, ADRs, TDD y Roadmap):** [`docs/PSD_TECNICO.md`](docs/PSD_TECNICO.md)
- **Límites Duros del DAW y Backlog:** [`docs/LIMITACIONES_Y_BACKLOG.md`](docs/LIMITACIONES_Y_BACKLOG.md)
- **Skill Operativa para Agentes IA:** [`.agents/skills/fender-studio-pro-mcp/SKILL.md`](.agents/skills/fender-studio-pro-mcp/SKILL.md) · [`skills/SKILL.md`](skills/SKILL.md)
- **Gobernanza Rust y Reglas Agénticas:** [`AGENTS.md`](AGENTS.md) · [`docs/agents/rust.md`](docs/agents/rust.md)

---

## Verificación y Calidad

```powershell
cargo fmt --all -- --check
$env:CARGO_BUILD_WARNINGS = "deny"
cargo clippy --workspace --all-targets --all-features --keep-going
cargo test --workspace
cargo deny check
```

## Licencia

Distribuido bajo licencia **MIT**.
