# Limitaciones Estructurales y Backlog de Capacidades Alcanzables (`fsp-rs`)

> **Versión:** 1.0 (Corte `c8a364c` — Certificación 20/20 MCP sobre Fender Studio Pro `8.2.2.115879`)  
> **Gobernanza:** Clasificado conforme a la **Directiva de Proactividad y Cero Conformismo** de [`AGENTS.md`](../AGENTS.md#4-directiva-de-proactividad-y-cero-conformismo) (Protocolo en Dos Niveles).

---

## 1. Límites Duros Estructurales de Fender Studio Pro `8.2.2`

Estas fronteras pertenecen al diseño interno del motor CCL/SpiderMonkey de Fender Studio Pro 8 y **no admiten atajos limpios** sin inyección binaria frágil (descartada por seguridad y mantenimiento):

| # | Limitación del DAW | Causa Raíz Técnica | Workaround Operativo Hoy en `fsp-rs` |
|---|---|---|---|
| **LD-01** | **Parámetros internos de VST3/CLAP de terceros en vivo** | `Device.findParameter` en Studio Pro `8.2.2` solo expone parámetros de plugins nativos Fender/PreSonus (`Fat Channel`, `Studio Verb`, `Pro EQ3`, `Mustang Native`, `Rumble Native`, `Vocal Tune`, etc.). | Inserción y bypass en vivo (`mutate_plugins`) + lectura y trasplante completo de presets validando `classID` en `.song` (`inspect_song_file` / `edit_song_file`). |
| **LD-02** | **Diálogos modales nativos (`Export Mixdown`, `Export Stems`, `Load Preset` en vivo) y vistas web (`Moises AI`, `Splice`, `Chord Assistant`)** | `cclgui` abre ventanas modales propietarias sin árbol de accesibilidad completo ni API de confirmación desde SpiderMonkey. | `Bounce Selection` / `Bounce To New Track` (sin diálogos) para render de pistas/stems; edición/trasplante de presets vía Plano 2 (`.song`). |
| **LD-03** | **Ejecución *headless* (sin ventana gráfica / Docker)** | Studio Pro 8 exige entorno gráfico activo y validación periódica de licencia. | Toda automatización por lotes sin abrir el DAW se ejecuta en Plano 2 (`fsp song ...` / `fsp-song`) y Plano 3 (`fsp audio ...` / `fsp-dsp`). |
| **LD-04** | **Eventos *push* reactivos (`Host.Signals.advise`)** | Inestabilidad severa documentada en pruebas comunitarias (crashes al cerrar sesión o salir). | Detección de cambios por diff de instantáneas (`inspect_session(operation="changes")`). |
| **LD-05** | **Mastering Page (`.project`)** | Sin cobertura madura de scripting en vivo en SpiderMonkey. | Inspección offline futura posible al compartir empaquetado ZIP + XML. |
| **LD-06** | **Captura WASAPI bajo driver ASIO exclusivo** | Los drivers ASIO exclusivos esquivan el mezclador WASAPI de Windows (capturando silencio `<= -140 dBFS`). | `analyze_audio(operation="analyze_track")` (bounce → análisis DSP Rust → undo) funciona bajo cualquier driver ASIO; para escucha continua en vivo ver **`BK-03`**. |

---

## 2. Backlog de Capacidades Alcanzables (Pendientes de Adopción)

Capacidades técnicamente viables hoy para expandir aún más el alcance de `fsp-rs`:

| ID | Capacidad Pendiente | Nivel (`AGENTS.md`) | Prioridad | Recomendación de Adopción |
|---|---|---|---|---|
| **`BK-01`** | **Adaptador completo de `mutate_midi_notes` + creación de partes MIDI en vivo** | **Nivel 1** *(Hot-Develop)* | **Alta** | **Adoptar primero si vas a componer/editar MIDI desde el chat.** `McpEdit.js` ya está instalado en Studio Pro 8; solo falta mapear en `crates/fsp-bridge/src/protocol.rs` los parámetros planos (`semitones`, `velocity`, `quantize_grid`, `add_notes`) al array `ops: [...]` que espera `McpEdit.js` y habilitar `createPart` vía `trackTask`. |
| **`BK-02`** | **Orquestación automática `liveEditSong` en `manage_session(reload_song)`** | **Nivel 1–2** | **Media-Alta** | **Adoptar como segundo paso.** Hoy `edit_song_file` y `mutate_midi_cc` ya escriben copias 2PC Copy-on-Write seguras en disco, pero requieren cerrar/reabrir manualmente en el DAW. Automatizar el flujo `stop → save → build en RAM → 2PC + .song.bak → deferCommand(File/Close) → promote → cmd /c start → poll` elimina la fricción en ediciones offline repetitivas. |
| **`BK-03`** | **Bundle `.vst3` instalable de `fsp-probe-vst3` (+ extensión ARA 2 opcional)** | **Nivel 2** *(Fase 4)* | **Media** | **Adoptar solo si pasas a usar ASIO exclusivo con necesidad de telemetría continua sin bounce.** El núcleo lock-free de 3 hilos y el servidor local `127.0.0.1:47819` ya están implementados y probados en [`crates/fsp-probe-vst3`](../crates/fsp-probe-vst3); restaría envolverlo en un bundle `.vst3` con `nice-plug`/`nih-plug` (y opcionalmente ARA 2 para lectura instantánea de PCM sin reproducir). |
| **`BK-04`** | **Cliente de red Fender UCNET (`Remote.networkServerEnabled="1"`)** | **Nivel 2** *(Opcional)* | **Baja** | **Diferir salvo necesidad de control LAN/Wi-Fi remoto.** Tu instalación ya tiene `Remote.networkServerEnabled="1"`, pero no existe cliente UCNET open-source verificado contra Studio Pro 8; requeriría captura PCAP en Wireshark frente a *Fender Studio Pro Remote v2.0* (UDP `47809` / TCP `53000`). |

---

## 3. Criterio de Activación

- Para cualquier ítem **Nivel 1** (`BK-01`), se puede ejecutar directamente con verificación completa (`cargo fmt`, `cargo clippy`, `cargo test`, `cargo build --release --bin fsp`) y recarga del servidor MCP.
- Para ítems **Nivel 2** (`BK-02` completo, `BK-03`, `BK-04`), abrir primero `/plan` con alcance, dependencias nuevas y criterios de aceptación antes de tocar el workspace.
