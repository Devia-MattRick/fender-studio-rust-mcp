//! Canonical data types for DSP analysis, reference deltas, capabilities, and loopback capture.

use serde::{Deserialize, Serialize};

/// Spectral energy distribution across six mastering frequency bands (percentages summing to ~100%).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct BandEnergy {
    /// Sub-bass energy share (20–60 Hz) as a percentage (`0.0..=100.0`).
    pub sub: f64,
    /// Low-end energy share (60–200 Hz) as a percentage (`0.0..=100.0`).
    pub low: f64,
    /// Low-mid energy share (200–500 Hz) as a percentage (`0.0..=100.0`).
    pub low_mid: f64,
    /// Midrange energy share (500–2000 Hz) as a percentage (`0.0..=100.0`).
    pub mid: f64,
    /// Presence energy share (2000–6000 Hz) as a percentage (`0.0..=100.0`).
    pub presence: f64,
    /// Air / brilliance energy share (6000–20000 Hz) as a percentage (`0.0..=100.0`).
    pub air: f64,
}

/// Stereo field and phase compatibility metrics.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct StereoMetrics {
    /// Pearson phase correlation between Left and Right channels (`-1.0` anti-phase to `+1.0` mono).
    pub correlation: f64,
    /// Normalized stereo width (`0.0` mono to `1.0` pure side).
    pub width: f64,
    /// Mono compatibility ratio below 120 Hz (`0.0` pure side to `1.0` fully mono).
    pub low_end_mono_ratio: f64,
}

/// Delta comparing a target mix against a reference track (`target - reference`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct ReferenceDelta {
    /// Integrated loudness difference in LU (`target - reference`).
    pub integrated_lufs_delta: f64,
    /// True peak difference in dB (`target - reference`).
    pub true_peak_dbtp_delta: f64,
    /// Loudness range difference in LU (`target - reference`).
    pub lra_lu_delta: f64,
    /// Crest factor difference in dB (`target - reference`).
    pub crest_factor_db_delta: f64,
    /// Stereo width difference (`target - reference`).
    pub stereo_width_delta: f64,
    /// Per-band spectral energy percentage-point delta (`target - reference`).
    pub band_energy_delta: BandEnergy,
}

/// Complete loudness, dynamics, stereo, and spectral analysis report for a WAV file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioAnalysisReport {
    /// Source WAV path that was analyzed.
    pub path: String,
    /// Sample rate in Hz.
    pub sample_rate: u32,
    /// Number of channels (`1` mono or `2` stereo).
    pub channels: u16,
    /// Source bit depth per sample.
    pub bits_per_sample: u16,
    /// Duration in seconds.
    pub duration_secs: f64,
    /// Total number of interleaved audio frames.
    pub frame_count: usize,
    /// Integrated loudness in LUFS (ITU-R BS.1770-4 / EBU R128).
    pub integrated_lufs: f64,
    /// Maximum 3-second short-term loudness in LUFS.
    pub short_term_max_lufs: f64,
    /// Maximum 400 ms momentary loudness in LUFS.
    pub momentary_max_lufs: f64,
    /// Loudness range (LRA) in LU (EBU Tech 3342).
    pub lra_lu: f64,
    /// Maximum 4x oversampled True Peak in dBTP.
    pub true_peak_dbtp: f64,
    /// Maximum sample peak in dBFS.
    pub sample_peak_dbfs: f64,
    /// Count of samples hitting full-scale clipping (`|sample| >= 0.9999`).
    pub clipped_samples: u64,
    /// Overall RMS level in dBFS.
    pub rms_dbfs: f64,
    /// Crest factor (`sample_peak_dbfs - rms_dbfs`) in dB.
    pub crest_factor_db: f64,
    /// Peak-to-Loudness Ratio (`true_peak_dbtp - integrated_lufs`) in LU.
    pub plr_lu: f64,
    /// Stereo correlation, width, and low-end mono compatibility metrics.
    pub stereo: StereoMetrics,
    /// Six-band spectral energy distribution.
    pub bands: BandEnergy,
    /// Actionable mix/mastering diagnostic flags.
    pub flags: Vec<String>,
    /// Optional A/B comparison delta against a reference WAV.
    pub reference_delta: Option<ReferenceDelta>,
}

/// Platform audio capture capabilities and recommended analysis workflow.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioCapabilities {
    /// Capture backend identifier (`"wasapi-loopback"` on Windows, `"bounce-only"` elsewhere).
    pub backend: String,
    /// Whether live loopback capture is ready on the current host.
    pub loopback_ready: bool,
    /// Recommended capture/analysis workflow (`"wasapi-loopback"` or `"bounce-to-analyze"`).
    pub recommended_mode: String,
    /// Default render endpoint friendly name when available.
    pub default_device_name: Option<String>,
    /// Additional operational guidance (e.g., ASIO bypass considerations).
    pub notes: String,
}

/// Metadata returned after capturing audio to a WAV file via WASAPI loopback.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CaptureResult {
    /// Output WAV file path.
    pub path: String,
    /// Captured sample rate in Hz.
    pub sample_rate: u32,
    /// Captured channel count.
    pub channels: u16,
    /// Actual captured duration in seconds.
    pub duration_secs: f64,
    /// Total captured audio frames.
    pub frames_captured: usize,
    /// Peak sample level of the captured audio in dBFS.
    pub peak_dbfs: f64,
    /// True when captured audio is effectively silent (`peak_dbfs <= -140.0`), indicating ASIO bypass.
    pub recommend_bounce: bool,
}
