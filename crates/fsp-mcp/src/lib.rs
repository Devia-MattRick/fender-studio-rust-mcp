//! MCP Server (`rmcp 3.14.0`, protocol `2026-07-28` + `2025-11-25`) for Fender Studio Pro 8.

#![forbid(unsafe_code)]
#![deny(clippy::print_stdout)]

mod response;
mod server;
#[cfg(test)]
mod tests;
mod tools;
mod transport;

pub use response::ResponseFormat;
pub use server::{FspMcpServer, McpServerConfig};
pub use transport::{serve_http, serve_stdio};

/// Returns the canonical crate name.
pub fn crate_name() -> &'static str {
    "fsp-mcp"
}
