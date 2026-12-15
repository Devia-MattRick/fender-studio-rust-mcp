# Postura Autoritativa de Ingeniería Rust (`fsp-rs`)

- **Toolchain fijado:** `rustc 1.100.1` / `cargo 1.100.1` (`rust-toolchain.toml`).
- **Edition & Resolver:** `edition = "2024"`, `resolver = "3"`, MSRV `1.89` (`rmcp 3.14.0`, `rusqlite 0.44`, `zip 9.9`).
- **Runtime Async:** `tokio` (prohibido `async-std`).
- **Política `unsafe`:** `#![forbid(unsafe_code)]` en todo el workspace (salvo aislamiento explícito futuro en Fase 4 VST3/FFI con `// SAFETY:` y Miri).
- **Política de errores:** `clippy::unwrap_used = "deny"`, `clippy::expect_used = "deny"` en librerías; `thiserror 2.0` (`<= 128` bytes) en crates de librería, `anyhow` en `fsp-cli`.
- **Higiene `stdio`:** `#![deny(clippy::print_stdout)]` en `fsp-mcp`; `tracing_subscriber` escribe exclusivamente a `std::io::stderr`.
- **Módulos:** Estilo `foo.rs` + `foo/` (`clippy::mod_module_files = "warn"`), nunca mezclar con `foo/mod.rs`.
- **Overrides de lints:** Usar siempre `#[expect(lint, reason = "...")]`.
- **Reglas `M-DESIGN-FOR-AI`:** Ruta canónica única por ítem (`M-SINGLE-ITEM-PATH`), prohibidos glob re-exports (`pub use foo::*;`) y comentarios de historia editorial.
- **Directiva de Proactividad y Cero Conformismo:** Regida por [`AGENTS.md`](../../AGENTS.md#4-directiva-de-proactividad-y-cero-conformismo) (Protocolo en Dos Niveles: Nivel 1 Hot-Fix/Hot-Develop inmediato certificado vs. Nivel 2 Evaluación técnica y propuesta de adopción).
- **Política de Releases:** Híbrida — **Windows (`x86_64`) se compila localmente** y se sube vía `gh release upload`; **macOS (`aarch64-apple-darwin`)** se compila en GitHub Actions (`.github/workflows/release.yml`).
