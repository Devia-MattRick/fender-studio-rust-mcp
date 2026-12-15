//! Phase 4 (`fsp-probe-vst3`): Lock-free 3-thread audio telemetry probe core for Fender Studio Pro 8.
//!
//! Designed for strict real-time safety inside a DAW Listen Bus / Master Bus (where Studio Pro 8
//! does not sandbox VST3 plugins):
//! 1. **Audio Thread ([`processor::AudioProbeProcessor`]):** Zero heap allocations, zero locks,
//!    zero syscalls — publishes peak, RMS, stereo correlation, and `ProcessContext` via atomics.
//! 2. **UI / Host Thread:** Lock-free atomic reads.
//! 3. **Network Thread ([`server::ProbeTelemetryServer`]):** Localhost-only (`127.0.0.1`) JSON
//!    telemetry server enabling real-time ASIO-independent metering for `fsp-mcp` / `fsp-cli`.
#![forbid(unsafe_code)]

pub mod processor;
pub mod server;
