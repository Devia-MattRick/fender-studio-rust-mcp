//! Plane 3: Pure-Rust DSP loudness/spectral/stereo/rhythmic analyzer, SMF writer, and WASAPI capture.

#![forbid(unsafe_code)]

pub mod analyzer;
pub mod capture;
pub mod decoder;
pub mod rhythm;
pub mod smf;
pub mod types;

/// Returns the canonical crate identifier.
pub fn crate_name() -> &'static str {
    "fsp-dsp"
}
