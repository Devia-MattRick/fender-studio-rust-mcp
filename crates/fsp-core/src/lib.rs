//! Core domain primitives for `fsp-rs`: errors, multi-locale paths, TOON v1.1, CCR Dual,
//! SHA-256 forensic hash chains, 2PC anti-TOCTOU staging (`cap-std`), and MRTR HMAC-SHA256.

pub mod audit;
pub mod ccr;
pub mod error;
pub mod mrtr;
pub mod paths;
pub mod staging;
pub mod toon;

/// Returns the crate version string.
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
