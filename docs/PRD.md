# PRD — Product Requirements Document: `fsp-rs` (`fsp`)

> **Versión:** 1.0 (Alineado con `docs/ARQUITECTURA_V2_FINAL.md`)  
> **Producto:** `fsp` — Ecosistema Rust unificado (Servidor MCP + CLI Agéntico + REPL) para **Fender Studio Pro 8** (`8.2.2+`, retrocompatible con Studio One 5–7).  
> **Estado:** Aprobado para ejecución (Sprints 0–6).

---

## 1. Visión y Problema a Resolver

**Fender Studio Pro 8** carece de API oficial de automatización de terceros, soporte OSC nativo y modo *headless*. Las soluciones comunitarias existentes están fragmentadas en Node.js y Python, exponen entre 63 y 79 herramientas planas (saturando el presupuesto de contexto de los LLM), dependen de entornos externos (`Node >= 20`, `Python venv`, `loopMIDI` en Windows), fallan en perfiles no-ingleses (`Plugins-es.settings`) y carecen de controles de seguridad criptográficos y auditoría forense.

**`fsp-rs`** resuelve estas brechas entregando **un único binario nativo en Rust (`fsp.exe`)** con cero dependencias de runtime externas, que combina:
1. **Servidor MCP Grade-A (`rmcp 3.14.0`, protocolo `2026-07-28` + `2025-11-25`)** con **20 herramientas curadas** de separación estricta Lectura/Escritura, salida dual **TOON v1.1 + `outputSchema`** y confirmación humana **MRTR HMAC-SHA256**.
2. **CLI agéntico (`CLI-Anything`)** con subcomandos composables, `--json`, `--format toon`, códigos de salida deterministas (`0..4`) y **REPL interactivo con estado**.
3. **Arquitectura híbrida de 3 planos operativos + 1 plano de frontera opcional:**
   - **Plano 1 (Vivo):** Puente SpiderMonkey (`<Timer 200ms>` cero-drivers en Windows + Note 119 opcional) + Extensiones `.package` (`McpEdit` y `McpTrackEdit`) incrustadas en el binario.
   - **Plano 2 (Offline `.song`):** Parcheo quirúrgico Copy-on-Write de archivos ZIP/XML/UBJSON (MIDI CC con formas, envolventes, acordes, envíos a buses existentes, presets VST3, `song_diff` y `liveEditSong` 2PC).
   - **Plano 3 (Percepción Auditiva DSP):** Motor 100 % Rust (`ebur128`, `rustfft`, `hound`, `wasapi`) con `analyze_track` compatible con **ASIO exclusivo**.

---

## 2. Usuarios Objetivo y Escenarios de Uso

| Perfil | Interfaz | Casos de Uso Principales |
|---|---|---|
| **Productor / Ingeniero asistido por LLM** (Antigravity, Claude Code, Cursor) | MCP (`fsp mcp serve`) | Mezcla asistida en bucle cerrado (analizar pista → ajustar EQ/volumen/pan → comparar), edición de notas MIDI y funciones musicales, gestión de pistas/buses/plugins, edición segura de CC/envolventes. |
| **Power User / Automatización de Estudio** | CLI + REPL (`fsp`) | `fsp setup` y `fsp doctor` en 1 comando, auditoría por lotes de carpetas `.song`, medición LUFS/espectral de stems, snapshots de mezcla/plugins, verificación forense `fsp audit verify-chain`. |
| **Estudio con Catálogo Inédito (NDA / ZDR)** | MCP/CLI 100 % local | Operación sin nube ni telemetría saliente; compatible con LLMs locales (Ollama/LM Studio). |

---

## 3. Requisitos Funcionales (RF)

### 3.1 Plano 1 — Control Vivo Bidireccional
- **RF-01 (Zero-Driver Windows):** Operar en Fender Studio Pro 8 sin requerir `loopMIDI` mediante `<Timer interval="200">` en `StudioOneMCP.surface.xml`, con soporte opcional de timbre MIDI Note 119 (`midir`).
- **RF-02 (Introspección en Vivo):** Leer estado de sesión, pistas (con desambiguación `Audio`/`Music`), canales de consola (incluyendo `InputFX` y entradas hardware), medidores de pico/clipping, inserciones, Note FX, envíos, panner (estéreo/Atmos), parámetros de plugins nativos/FocusInstrument, marcadores, secciones Arranger, mapa de tempo/compás, tonalidad, comandos (~1.000) y macros.
- **RF-03 (Transporte y Estructura):** Controlar transporte, loop, tempo, compás, marcadores, secciones Arranger, pistas (crear, renombrar, colorear, mover, rutear, carpetas, delay en ms, duplicar completo, borrar con confirmación), buses/VCAs, tomas/capas, eventos/clips (crear, mover, dividir, recortar, fusionar, ganancia, fades/crossfades, duplicar, borrar) y Show Page.
- **RF-04 (Edición MIDI en Vivo):** Leer, añadir y editar notas MIDI en 1 paso de Undo (`transpose`, `velocity`, `move`, `length`, `quantize`, `humanize`, `legato`, `fixed_length`, `scale`, `delete`) con auto-calibración de offset de escritura en Studio Pro 8.
- **RF-05 (Estabilidad DAW):** Aplicar guardas de asentamiento (`PLUGIN_SETTLE_MS = 1500 ms`, `UNDO_SETTLE_MS = 500 ms`), `deferCommand` para `File/Close`/`Revert`/`Quit`, y política estricta *zero-throw* en SpiderMonkey.

### 3.2 Plano 2 — Motor Offline `.song` (Copy-on-Write)
- **RF-06 (Preservación Quirúrgica):** Leer y parchear archivos `.song` preservando orden de entradas ZIP, compresión por archivo, BOM UTF-8 y bytes intactos en XML/UBJSON.
- **RF-07 (Cobertura de Vacíos del Puente Vivo):** Soportar lectura/escritura de MIDI CC y Pitch Bend (`Performances/*.musicx`) con generadores de curvas (`ramp`, `vibrato`, `scoop`, `fall`), envolventes (`Envelopes/*.envelopex`), envíos a buses existentes (`audiomixer.xml`), I/O (`audioiomanager.xml`), acordes y estimación de tonalidad (Krumhansl-Schmuckler), trasplante de presets VST3 validando `classID`, lectura de partituras y `song_diff`.
- **RF-08 (Ciclo Seguro `liveEditSong`):** Ejecutar stop → save → validar/construir en memoria → 2PC staging (`cap-std`) + `.song.bak` → `deferCommand(Close)` → escribir → reabrir en Studio Pro 8 → verificar reconexión.

### 3.3 Plano 3 — Percepción Auditiva DSP (100 % Rust)
- **RF-09 (Análisis DSP Nativo):** Calcular LUFS (integrated/short-term/momentary), LRA, True Peak 4×, clipping, cresta/PLR, energía en 6 bandas (`sub`, `low`, `low_mid`, `mid`, `presence`, `air`), correlación L/R, ancho estéreo por banda, mono en graves (< 120 Hz) y comparación A/B contra referencia.
- **RF-10 (Compatibilidad ASIO Exclusivo):** Proveer `analyze_track` (`live_bounce` → análisis DSP → `live_undo` opcional) y captura WASAPI loopback con detección de silencio (`<= -140 dBFS`) que recomienda `bounce`.

### 3.4 Interfaces MCP, CLI y Gobernanza
- **RF-11 (Catálogo MCP Grade-A):** Exponer exactamente **20 herramientas** (5 `ReadOnly`, 13 `Mutating`/`Destructive`, 2 `Composed`) con nombres `^[a-z0-9_-]{1,48}$`, esquemas Draft 2020-12 inlined, `outputSchema`/`structuredContent`, TOON v1.1 y `response_format`.
- **RF-12 (Confirmación MRTR y Async Tasks):** Proteger mutaciones destructivas con **MRTR HMAC-SHA256** (SEP-2322) y operaciones largas con **Async Tasks** (SEP-2663).
- **RF-13 (CLI-Anything + REPL):** Proveer paridad completa en `fsp`, flags `--json`/`--format toon`/`--dry-run`/`--confirm`, `setup`, `doctor`, `uninstall`, `mcp install`, `audit verify-chain`, `ccr`, y REPL interactivo `rustyline`.
- **RF-14 (Multi-Idioma):** Descubrir plugins desde `Plugins-*.settings` (incluyendo `Plugins-es.settings`) y `DataStore.db`.

---

## 4. Requisitos No Funcionales (RNF) y KPIs

| Categoría | Requisito / Umbral Medible |
|---|---|
| **Arranque y Memoria** | Arranque en frío MCP `stdio` `< 15 ms`; memoria en reposo `< 20 MB` RSS. |
| **Calidad de Código Rust** | Edition 2024, `#![forbid(unsafe_code)]`, cero `.unwrap()` en producción, `CARGO_BUILD_WARNINGS=deny`, `cargo deny check` en verde. |
| **Calidad MCP** | Puntaje **`>= 95/100` (Grado A)** en `mcp-anything grade`; 100 % de esquemas validados por snapshots `insta`. |
| **Seguridad** | `rmcp >= 3.14.0` (cero CVEs `< 2.0`), `live_eval` deshabilitado salvo `--unsafe-allow-eval`, `cap-std` anti-TOCTOU, Hash Chain SHA-256 verificable, cero telemetría saliente por defecto. |
| **Higiene `stdio`** | Cero bytes ajenos a JSON-RPC en `stdout` (`#![deny(clippy::print_stdout)]` en `fsp-mcp`). |

---

## 5. Alcance Excluido (v1.0)

- Ejecución *headless* de Fender Studio Pro 8 en servidores/Docker (imposible por diseño del DAW).
- Parámetros internos de plugins VST3/CLAP de terceros en vivo (no expuestos por Studio Pro 8.2.2; se cubren vía trasplante de presets en Plano 2).
- Plugin sonda VST3 (`fsp-probe-vst3`), ARA 2 y cliente UCNET nativo (planificados como **Fase 4 / Sprint 7 opcional**).
