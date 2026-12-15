---
name: fender-studio-pro-mcp
description: Guía operativa SSOT del ecosistema `fsp-rs` (`fsp.exe`) para controlar Fender Studio Pro 8 (`8.2.2+`) vía servidor MCP (`rmcp 3.14.0`, 20 herramientas Grade-A) y CLI/REPL (`CLI-Anything`). Documenta el alcance real en 3 planos + Fase 4, catálogo completo de tools, metodologías (TOON v1.1, CCR Dual, MRTR HMAC-SHA256, 2PC `cap-std`, Hash Chains), requisitos del entorno y configuración paso a paso para vincular Studio Pro 8 con `MCP Bridge` sin `loopMIDI`.
---

# Fender Studio Pro 8 MCP + CLI (`fsp-rs`) — Guía Operativa de Skill

> **Binario único:** `target\release\fsp.exe` (Rust Edition 2024, `rmcp 3.14.0`, protocolo MCP `2026-07-28` + `2025-11-25`, cero dependencias externas de Node.js/Python).  
> **Estado verificado:** **20/20 herramientas MCP certificadas en vivo** sobre Fender Studio Pro `8.2.2.115879` (Windows, perfil multi-idioma `Plugins-es.settings`, `<Timer 200ms>` cero-drivers).

---

## 1. Alcance Actual (Arquitectura Híbrida)

| Plano | Crate | Qué cubre hoy |
|---|---|---|
| **Plano 1 — Vivo Bidireccional** | `fsp-bridge` + `bridge-js/` | Transporte, tempo, loop, metrónomo, ~1.447 comandos nativos, pistas (crear, renombrar, colorear, mutear, solear, armar, duplicar, borrar), mezclador (dB exacto, pan polaridad Studio Pro 8 `-1=L100 .. +1=R100`, panner), plugins nativos y VST3 (inserción deshacible vía `MCP Track Edit`, bypass, parámetros nativos), automatización, marcadores, arreglos, grabación/bounce, Show Page. |
| **Plano 2 — Offline `.song` (2PC CoW)** | `fsp-song` | Lectura completa de `.song` (ZIP + XML + UBJSON), `song_diff`, `History/`, presets `.dsppreset`/VST3 con validación `classID`, parcheo quirúrgico XML (`audiomixer.xml`, `song.xml`, `mediapool.xml`), escritura de **notas y eventos MIDI** (incluso creación desde cero en pistas vacías con `<List x:id="Events"><MusicPart timeFormat="2" .../></List>` + `<Url x:id="dataPath" url="media:///..."/>`) y curvas **MIDI CC / Pitch Bend** (`Control/0..128`) en UBJSON `.musicx`, siempre en copia nueva o con respaldo `.bak`. |
| **Plano 3 — Percepción Auditiva DSP y SMF** | `fsp-dsp` | 100 % Rust (`ebur128` + `rustfft` + `hound` + `symphonia` + `wasapi`): captura WASAPI loopback, LUFS, LRA, True Peak 4×, 6 bandas FFT, correlación estéreo, `analyze_track` ASIO-safe, **análisis rítmico DSP sobre MP3/WAV** (*onsets*, acentos, curva BPM, secciones) y **lector/escritor SMF Tipo 1 (`.mid`)** con Drum Map **EZdrummer 3**. |
| **Plano 4 — Sonda Lock-Free (Núcleo)** | `fsp-probe-vst3` | Procesador de audio lock-free de 3 hilos (`#![forbid(unsafe_code)]`, cero asignaciones en hilo de audio) + servidor TCP local `127.0.0.1:47819` listo para futuro empaquetado `.vst3`. |

> Para los **6 límites duros del DAW (`LD-01`..`LD-06`)** y el **backlog de ampliaciones (`BK-01`..`BK-04`)**, consultar [`docs/LIMITACIONES_Y_BACKLOG.md`](../../../docs/LIMITACIONES_Y_BACKLOG.md).

---

## 2. Catálogo de las 20 Herramientas MCP (`fender-studio-pro`)

### A. Lectura Pura (`readOnlyHint: true`) — 5 Tools
1. **`inspect_session`**: `status`, `song`, `tracks`, `changes`, `io`, `key`, `list_commands`, `list_macros`, `list_plugins`, `ccr_retrieve`.
2. **`inspect_mixer`**: `channels`, `meters`, `inserts`, `note_fx`, `sends`, `panner`, `plugin_params`, `instrument_params`, `list_snapshots`.
3. **`inspect_midi_arrangement`**: `notes`, `events`, `fades`, `takes`, `markers`, `sections`, `chords`, `tempo_map`, `time_signatures`, `midi_cc`.
4. **`inspect_song_file`**: `list_songs`, `read_song`, `history`, `diff`, `mixer`, `instruments`, `presets`, `score` *(sin abrir el DAW)*.
5. **`analyze_audio`**: `capabilities`, `capture_live` (`duration_seconds`), `analyze_wav`, `analyze_rhythm` *(MP3/WAV: onsets, curva BPM, acentos, secciones)*, `analyze_track` *(ASIO-safe)*.

### B. Mutación y Control (`readOnlyHint: false`) — 13 Tools
6. **`control_transport`**: `play`, `stop`, `toggle_play`, `rewind`, `forward`, `rtz`, `set_tempo`, `tempo_edit`, `set_position`, `set_loop`, `time_signature`, `metronome`.
7. **`manage_session`** *(MRTR en destructivas)*: `save`, `save_new_version`, `undo`, `redo`, `reload_song`, `run_command`, `run_macro`.
8. **`mutate_tracks`** *(MRTR en `remove`)*: `add`, `add_instrument`, `add_bus_vca`, `select`, `state`, `edit` (`rename`/`color`/`move`/`route`/`folder`/`remove`), `takes`.
9. **`mutate_mixer`**: `set_channel` (`level_db`, `pan` `-1..1`, `mute`, `solo`), `set_panner`, `set_send`, `add_fx_send`, `route_existing_bus`, `set_io`, `snapshot_save`, `snapshot_restore`.
10. **`mutate_plugins`**: `add_insert` *(vía `MCP Track Edit` deshacible)*, `bypass_insert`, `add_note_fx`, `remove_note_fx`, `set_param`, `set_instrument_param`, `load_sounds`, `snapshot_save`, `snapshot_restore`.
11. **`mutate_events`** *(MRTR en `delete`)*: `select`, `create_part`, `edit`, `time_edit`.
12. **`mutate_midi_notes`**: `add`, `edit`, `export_midi` *(SMF Tipo 1 `.mid` con Tempo Map y Drum Map EZdrummer 3)*, `replace_midi` *(en vivo vía `ops: [delete, add]` o enrutado a Plano 2 `.musicx` UBJSON + creación de `<MusicPart>` en pistas vacías cuando se pasa `song_path` + `output_path` + `start_bar`)*.
13. **`mutate_midi_cc`**: `write_points`, `apply_shape` (`ramp_linear`/`exp`/`log`/`scurve`), `clear` *(enrutado a Plano 2 UBJSON `.musicx` Copy-on-Write cuando se pasa `song_path` + `output_path`, o preview si se omiten)*.
14. **`mutate_automation`** *(MRTR en `write_live`)*: `set_mode` (`off`/`read`/`touch`/`latch`/`write`), `write_live`, `write_envelope_offline`.
15. **`mutate_arrangement`** *(MRTR en borrados)*: `add_marker`, `rename_marker`, `delete_marker`, `section_edit`, `chord_edit`, `set_key`.
16. **`control_recording`** *(MRTR en `record`)*: `setup` (`precount_bars`), `record`, `bounce`.
17. **`control_show_page`**: `select_setlist`, `select_patch`, `select_player`, `next`, `prev`, `manage_items`, `perform`, `playback_mode`.
18. **`edit_song_file`** *(MRTR + 2PC CoW)*: `mix_edit`, `chord_edit`, `controller_edit`, `load_sounds`, `transplant_preset`.

### C. Workflows Compuestos — 2 Tools
19. **`workflow_mix_assistant`**: Analiza pista o WAV contra perfil objetivo (`streaming` −14 LUFS, `club_master` −8 LUFS, `broadcast` −23 LUFS, `mix_bus_headroom` −18 LUFS) o referencia A/B y devuelve diagnóstico TOON + recomendaciones accionables.
20. **`workflow_track_setup`**: En 1 sola llamada atómica crea pista → renombra → aplica color hex → inserta cadena de plugins (con settle guard 1500 ms) → ajusta volumen inicial.

### D. Interfaz CLI (`fsp.exe`)
- Flags globales: `--json`, `--format <human|toon|json>`, `--verbose`, `--dry-run`, `--confirm`, `--profile <dir>`.
- Comandos clave: `fsp setup --yes`, `fsp doctor --json`, `fsp uninstall`, `fsp mcp serve`, `fsp mcp install --client antigravity`, `fsp audit verify-chain --json`, `fsp ccr list|get|prune`, `fsp repl` (o `fsp` sin args), además de `status`, `transport`, `track`, `mixer`, `plugin`, `midi`, `song`, `audio`, `cmd`.
- Códigos de salida deterministas: `0` éxito · `1` error DAW/operativo · `2` argumentos · `3` bridge desconectado/circuit open · `4` veto de seguridad/MRTR.

---

## 3. Metodologías y Prácticas Obligatorias para Estabilidad

1. **TOON v1.1 + `response_format`:** Usar `response_format: "toon"` o `"concise"` en lecturas extensas (`tracks`, `channels`, `meters`, `list_commands`) para ahorrar ~53–65 % de tokens.
2. **CCR Dual (`ccr://<12-hex>`):** Respuestas > 1.200 tokens (como los 1.447 comandos nativos) se descargan automáticamente a `%LOCALAPPDATA%\fsp-mcp\ccr\` (LRU 200 MB); recuperar bajo demanda con `inspect_session(operation="ccr_retrieve", ccr_handle="...")`.
3. **Confirmación Criptográfica MRTR (SEP-2322):** Toda operación destructiva sin `confirm: true` ni `request_state` devuelve `error_kind: "security_veto"` con un token HMAC-SHA256 vinculado a `ahash` + `nonce` de uso único (TTL 180 s).
4. **Doble Canal de Errores (SEP-1303):** Los rechazos de negocio/DAW/validación retornan `CallToolResult::error(...)` (`isError: true`) para autocorrección del agente, nunca `Err(McpError)`.
5. **Auditoría Forense Inmutable:** Toda mutación se encadena en `%LOCALAPPDATA%\fsp-mcp\forensic_chain.jsonl` (SHA-256 append-only). Verificar en frío con `fsp audit verify-chain --json`.
6. **Seguridad SpiderMonkey y Settle Guards:** Los scripts en `bridge-js/` aplican disciplina *zero-throw*, `deferCommand` para cerrar sesión, `PLUGIN_SETTLE_MS = 1500 ms` y `UNDO_SETTLE_MS = 500 ms` para prevenir crashes de `dspshell`.
7. **Directiva de Proactividad y Cero Conformismo (`AGENTS.md` §4):** Ante cualquier brecha nueva, aplicar **Nivel 1** (Hot-Fix/Hot-Develop acotado certificado con `fmt`/`clippy`/`test`) o **Nivel 2** (diagnóstico + plan arquitectónico para aprobación).

---

## 4. Requisitos y Configuración del Usuario (Vinculación Studio Pro 8 ↔ MCP Bridge)

### Requisitos Previos
- **Fender Studio Pro 8** (`8.2.2+`) instalado en Windows (`C:\Program Files\Fender\Studio Pro 8\`) con perfil en `%APPDATA%\Fender\Studio Pro 8\`.
- **No requiere `loopMIDI` ni drivers MIDI virtuales** en Studio Pro 8 (usa `<Timer interval="200" onTick="onTick_bridgePoll"/>` nativo).
- **No requiere Node.js ni Python** en ejecución (todo corre en el binario único `fsp.exe`).
- **Multi-idioma soportado:** Detecta automáticamente `Plugins-es.settings`, `Plugins-en.settings`, etc.

### Configuración Inicial Paso a Paso (Una Sola Vez)

1. **Con Fender Studio Pro 8 CERRADO**, instalar el dispositivo `MCP Bridge` y la extensión `.package`:
   ```powershell
   .\target\release\fsp.exe setup --yes
   ```
   *(Escribe `User Devices\studio-one-mcp\*` y `Extensions\studio-one-mcp.edittasks\scripts\studio-one-mcp.package` e inicializa `%LOCALAPPDATA%\fsp-mcp\mailbox`).*

2. **Registrar el servidor MCP en Antigravity** (hace respaldo automático `.bak` en `C:\Users\MattRick\.gemini\config\mcp_config.json`):
   ```powershell
   .\target\release\fsp.exe mcp install --client antigravity
   ```

3. **Abrir Fender Studio Pro 8 y vincular `MCP Bridge`:**
   - Ir a **Opciones → Dispositivos externos → Agregar...**
   - Desplegar la carpeta **`studio-one-mcp`** (entre `Steinberg` y `TASCAM`) y seleccionar **`MCP Bridge`**.
   - Dejar **Recibir desde = `Ninguno`** y **Enviar a = `Ninguno`** y pulsar **OK**.
   - Abrir o crear una sesión `.song`.

4. **Verificar conectividad completa y recargar MCP en Antigravity:**
   ```powershell
   .\target\release\fsp.exe doctor --json
   .\target\release\fsp.exe status --json
   ```
   Confirmar `"ok": true`, `"loaded": true` y `clocks.timer > 0`. Luego recargar el servidor `fender-studio-pro` en Antigravity.

### Troubleshooting Rápido
- **Recompilar `fsp.exe` mientras el servidor MCP está activo en Windows (`os error 5`):** Renombrar primero `target\release\fsp.exe` a `target\release\fsp.old.exe`, ejecutar `cargo build --release --bin fsp`, recargar el servidor MCP en Antigravity y borrar `fsp.old.exe`.
- **`audio_capture` reporta silencio (`<= -140 dBFS`):** Studio Pro está usando un driver **ASIO exclusivo** que esquiva WASAPI; usar `analyze_audio(operation="analyze_track")` (bounce → DSP → undo).
- **No aparece `studio-one-mcp` en *Agregar dispositivo*:** Reiniciar Fender Studio Pro 8 después de ejecutar `fsp setup --yes` (el DAW solo escanea `User Devices` al arrancar).
