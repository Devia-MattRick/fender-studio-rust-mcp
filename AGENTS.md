# AGENTS.md — Instrucciones Operativas para Agentes de Código (`fsp-rs`)

## 1. Regla Obligatoria Anti-Alucinación (`rmcp 3.14.0` y Crates Recientes)
Antes de escribir o modificar cualquier código que use `rmcp`, `schemars`, `clap`, `wasapi`, `cap-std`, `symphonia` o `zip`:
1. Verificar la versión exacta resuelta en `Cargo.lock`.
2. Inspeccionar las firmas reales en `~/.cargo/registry/src/` (en Windows: `%USERPROFILE%\.cargo\registry\src\`) o ejecutar `cargo doc --no-deps` para el crate en cuestión.
3. **Prohibido** usar APIs legadas de `rmcp 0.x/1.x` (`RawContent`, `Annotated`, `stateful_mode`). Usar `rmcp >= 3.14.0` (`ContentBlock`, `CallToolResponse`, `legacy_session_mode`, `Parameters<T>`, `Json<T>`).

## 2. Comandos de Verificación Obligatorios
```powershell
cargo fmt --all -- --check
$env:CARGO_BUILD_WARNINGS="deny"; cargo clippy --workspace --all-targets --all-features --keep-going
cargo test --workspace
cargo test --doc --workspace
cargo deny check
```

## 3. Reglas Inmutables del Workspace
- Ver postura completa en [`docs/agents/rust.md`](docs/agents/rust.md) y arquitectura en [`docs/ARQUITECTURA_V2_FINAL.md`](docs/ARQUITECTURA_V2_FINAL.md).
- **Cero `.unwrap()` / `.expect()`** en código de producción (permitidos solo en `#[cfg(test)]`).
- **Cero `println!` / `dbg!`** en `fsp-mcp` (`stdout` es canal exclusivo JSON-RPC).
- **Nunca modificar `archive/`** — contiene los repositorios de referencia de solo lectura.
- **Doble canal MCP (SEP-1303):** Errores de negocio/validación/DAW devuelven `Ok(CallToolResult::error(...))`, nunca `Err(McpError)`.
- **Tests:** Prohibidos tests tautológicos (`M-TAUTOLOGICAL-TESTS`); asertar invariantes reales y rutas de error.

## 4. Directiva de Proactividad y Cero Conformismo
Cuando recibas una solicitud específica que no pueda cumplirse con el estado actual del repositorio o de las tools disponibles, **nunca debes aceptar pasivamente la limitación como un "no se puede"** sin antes evaluar técnicamente la viabilidad de implementar y adoptar la capacidad faltante para romper ese límite y cumplir el objetivo del usuario (respetando siempre las políticas de seguridad, arquitectura y gobernanza del proyecto).

Aplica obligatoriamente este **Protocolo de Acción en Dos Niveles**:
1. **Nivel 1 — Hot-Fix / Hot-Develop inmediato (cambios mínimos sin regresiones):** Si resolver la brecha requiere un ajuste acotado, quirúrgico y seguro (p. ej., ampliar parámetros/esquemas, corregir un bug, añadir un selector/adaptador ligero en `protocol.rs` o habilitar una sub-acción), justifícalo brevemente, impleméntalo y certifícalo con las pruebas y compilación del repositorio (`cargo fmt`, `cargo clippy`, `cargo test`) antes de cerrar la tarea.
2. **Nivel 2 — Evaluación técnica y propuesta de adopción (cambios complejos o arquitectónicos):** Si cubrir el alcance requiere nuevas tools, cambios de contrato, nuevas dependencias o modificaciones estructurales, abstente de improvisar; audita la viabilidad real y presenta de inmediato un diagnóstico con causa raíz, impacto y un plan concreto de implementación y adopción para aprobación del titular.

## 5. Política de Compilación y Releases (Híbrida: Local Windows + Actions macOS)
- **Windows (`x86_64-pc-windows-msvc`):** Compilar y empaquetar **localmente** aprovechando el hardware local (`cargo build --release --bin fsp`, ZIP, `.mcpb` y `fsp-installer.ps1`) y subir/adjuntar los artefactos al Release mediante `gh release upload <tag> ... --clobber`.
- **macOS (`aarch64-apple-darwin`) / Unix:** Compilar mediante **GitHub Actions** (`.github/workflows/release.yml`), evitando consumir minutos de runners Windows en CI.
