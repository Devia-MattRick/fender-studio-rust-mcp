# AGENTS.md — Instrucciones Operativas para Agentes de Código (`fsp-rs`)

## 1. Regla Obligatoria Anti-Alucinación (`rmcp 3.14.0` y Crates Recientes)
Antes de escribir o modificar cualquier código que use `rmcp`, `schemars`, `clap`, `wasapi`, `cap-std` o `zip`:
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
