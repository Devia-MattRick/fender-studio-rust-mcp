//! Plane 3: Pure-Rust DSP loudness/spectral/stereo analyzer and Windows WASAPI loopback capture.

#![forbid(unsafe_code)]

pub mod analyzer;
pub mod capture;
pub mod types;

/// Returns the canonical crate identifier.
pub fn crate_name() -> &'static str {
    "fsp-dsp"
}
