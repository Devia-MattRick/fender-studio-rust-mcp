//! Pure-Rust rhythmic DSP analyzer: spectral-flux onset detection, dynamic tempo curve, and sections.

use std::f64::consts::PI;
use std::path::Path;

use fsp_core::error::{ErrorKind, FspError, Result};
use rustfft::FftPlanner;
use rustfft::num_complex::Complex;

use crate::decoder::decode_audio_mono;
use crate::types::{OnsetEvent, RhythmAnalysis, RhythmSection, TempoPoint};

const STFT_SIZE: usize = 1024;
const STFT_HOP: usize = 256;
const DEFAULT_MIN_BPM: f64 = 75.0;
const DEFAULT_MAX_BPM: f64 = 165.0;
const DEFAULT_SENSITIVITY: f64 = 1.35;
const MIN_ONSET_GAP_SECS: f64 = 0.065;

/// Configuration options for rhythmic analysis.
#[derive(Debug, Clone, Copy)]
pub struct RhythmOptions {
    /// Minimum plausible BPM for tempo estimation.
    pub min_bpm: f64,
    /// Maximum plausible BPM for tempo estimation.
    pub max_bpm: f64,
    /// Adaptive peak-picking threshold multiplier (lower = more sensitive, default `1.35`).
    pub sensitivity: f64,
    /// Minimum time gap between consecutive onsets in seconds (default `0.065`).
    pub min_onset_gap_secs: f64,
}

impl Default for RhythmOptions {
    fn default() -> Self {
        Self {
            min_bpm: DEFAULT_MIN_BPM,
            max_bpm: DEFAULT_MAX_BPM,
            sensitivity: DEFAULT_SENSITIVITY,
            min_onset_gap_secs: MIN_ONSET_GAP_SECS,
        }
    }
}

/// Analyzes an `.mp3` or `.wav` file for onsets, dynamic tempo curve, accents, and density sections.
pub fn analyze_rhythm_file(path: &Path, options: RhythmOptions) -> Result<RhythmAnalysis> {
    let decoded = decode_audio_mono(path)?;
    analyze_rhythm_samples(
        &path.display().to_string(),
        &decoded.samples,
        decoded.sample_rate,
        options,
    )
}

/// Analyzes a mono `f32` audio buffer for rhythmic structure.
pub fn analyze_rhythm_samples(
    path: &str,
    samples: &[f32],
    sample_rate: u32,
    options: RhythmOptions,
) -> Result<RhythmAnalysis> {
    if samples.len() < STFT_SIZE || sample_rate == 0 {
        return Err(FspError::new(
            ErrorKind::Validation,
            "audio buffer too short for rhythmic analysis",
        ));
    }

    let min_bpm = options.min_bpm.clamp(40.0, 240.0);
    let max_bpm = options.max_bpm.clamp(min_bpm + 5.0, 280.0);
    let sensitivity = options.sensitivity.clamp(0.5, 4.0);
    let min_gap = options.min_onset_gap_secs.clamp(0.03, 0.5);

    let hop_secs = STFT_HOP as f64 / f64::from(sample_rate);
    let odf = compute_spectral_flux_odf(samples);
    let onsets = pick_onsets(&odf, hop_secs, sensitivity, min_gap);
    let global_bpm = estimate_bpm_window(&odf, hop_secs, min_bpm, max_bpm);
    let tempo_points = estimate_tempo_curve(&odf, hop_secs, min_bpm, max_bpm, global_bpm);
    let sections = segment_sections(&onsets, samples, sample_rate);

    let duration_secs = samples.len() as f64 / f64::from(sample_rate);
    Ok(RhythmAnalysis {
        path: path.to_string(),
        sample_rate,
        duration_secs,
        global_bpm: round2(global_bpm),
        onset_count: onsets.len(),
        tempo_points,
        onsets,
        sections,
    })
}

fn compute_spectral_flux_odf(samples: &[f32]) -> Vec<f64> {
    let mut planner = FftPlanner::<f64>::new();
    let fft = planner.plan_fft_forward(STFT_SIZE);
    let window: Vec<f64> = (0..STFT_SIZE)
        .map(|i| 0.5 * (1.0 - (2.0 * PI * (i as f64) / (STFT_SIZE as f64)).cos()))
        .collect();

    let frame_count = (samples.len() - STFT_SIZE) / STFT_HOP + 1;
    let bins = STFT_SIZE / 2 + 1;
    let mut prev_mag = vec![0.0_f64; bins];
    let mut buf = vec![Complex::new(0.0_f64, 0.0_f64); STFT_SIZE];
    let mut odf = Vec::with_capacity(frame_count);

    for f in 0..frame_count {
        let start = f * STFT_HOP;
        for i in 0..STFT_SIZE {
            buf[i] = Complex::new(f64::from(samples[start + i]) * window[i], 0.0);
        }
        fft.process(&mut buf);

        let mut flux = 0.0_f64;
        for (b, prev) in prev_mag.iter_mut().enumerate() {
            let mag = (buf[b].re * buf[b].re + buf[b].im * buf[b].im).sqrt();
            let log_mag = (1.0 + 10.0 * mag).ln();
            let diff = log_mag - *prev;
            if diff > 0.0 {
                flux += diff;
            }
            *prev = log_mag;
        }
        odf.push(flux);
    }

    let max_val = odf.iter().copied().fold(0.0_f64, f64::max);
    if max_val > 0.0 {
        for v in &mut odf {
            *v /= max_val;
        }
    }
    odf
}

fn pick_onsets(odf: &[f64], hop_secs: f64, sensitivity: f64, min_gap_secs: f64) -> Vec<OnsetEvent> {
    if odf.len() < 5 {
        return Vec::new();
    }
    let win_radius = ((0.25 / hop_secs).round() as usize).clamp(4, 60);
    let global_mean = odf.iter().sum::<f64>() / odf.len() as f64;
    let noise_floor = (global_mean * 0.65).max(0.035);

    let mut raw = Vec::new();
    let mut last_time = -min_gap_secs;

    for i in 1..(odf.len() - 1) {
        let val = odf[i];
        if val < odf[i - 1] || val < odf[i + 1] || val < noise_floor {
            continue;
        }
        let lo = i.saturating_sub(win_radius);
        let hi = (i + win_radius + 1).min(odf.len());
        let local_mean = odf[lo..hi].iter().sum::<f64>() / (hi - lo) as f64;
        let threshold = (local_mean * sensitivity).max(noise_floor);
        if val >= threshold {
            let t = i as f64 * hop_secs;
            if t - last_time >= min_gap_secs {
                raw.push((t, val));
                last_time = t;
            }
        }
    }

    if raw.is_empty() {
        return Vec::new();
    }
    let avg_strength = raw.iter().map(|(_, s)| *s).sum::<f64>() / raw.len() as f64;
    let accent_thresh = (avg_strength * 1.25).min(0.95);

    raw.into_iter()
        .map(|(t, s)| OnsetEvent {
            time_secs: round4(t),
            strength: round3(s),
            is_accent: s >= accent_thresh,
        })
        .collect()
}

fn estimate_bpm_window(odf: &[f64], hop_secs: f64, min_bpm: f64, max_bpm: f64) -> f64 {
    let min_lag = ((60.0 / max_bpm) / hop_secs).floor() as usize;
    let max_lag = ((60.0 / min_bpm) / hop_secs).ceil() as usize;
    if odf.len() <= max_lag + 2 || min_lag == 0 || min_lag >= max_lag {
        return f64::midpoint(min_bpm, max_bpm);
    }

    let mean = odf.iter().sum::<f64>() / odf.len() as f64;
    let centered: Vec<f64> = odf.iter().map(|v| v - mean).collect();

    let mut best_lag = min_lag;
    let mut best_score = f64::NEG_INFINITY;

    for lag in min_lag..=max_lag {
        let mut acc = 0.0_f64;
        let n = centered.len() - lag;
        for i in 0..n {
            acc += centered[i] * centered[i + lag];
        }
        let norm = acc / (n as f64);
        // Gentle harmonic reinforcement at 2x lag (2 beats) to avoid half/double-time drift.
        let mut harmonic = 0.0_f64;
        if lag * 2 < centered.len() {
            let n2 = centered.len() - lag * 2;
            for i in 0..n2 {
                harmonic += centered[i] * centered[i + lag * 2];
            }
            harmonic /= n2 as f64;
        }
        let score = norm + 0.35 * harmonic;
        if score > best_score {
            best_score = score;
            best_lag = lag;
        }
    }

    60.0 / (best_lag as f64 * hop_secs)
}

fn estimate_tempo_curve(
    odf: &[f64],
    hop_secs: f64,
    min_bpm: f64,
    max_bpm: f64,
    global_bpm: f64,
) -> Vec<TempoPoint> {
    let win_frames = ((6.0 / hop_secs).round() as usize).max(64);
    let step_frames = ((3.0 / hop_secs).round() as usize).max(32);

    if odf.len() < win_frames {
        return vec![TempoPoint {
            time_secs: 0.0,
            bpm: round2(global_bpm),
        }];
    }

    let local_min = (global_bpm * 0.85).max(min_bpm);
    let local_max = (global_bpm * 1.15).min(max_bpm);
    let mut points = Vec::new();
    let mut start = 0;

    while start + win_frames <= odf.len() {
        let bpm = estimate_bpm_window(
            &odf[start..start + win_frames],
            hop_secs,
            local_min,
            local_max,
        );
        let time_secs = round3(start as f64 * hop_secs);
        points.push(TempoPoint {
            time_secs,
            bpm: round2(bpm),
        });
        start += step_frames;
    }

    if points.is_empty() {
        points.push(TempoPoint {
            time_secs: 0.0,
            bpm: round2(global_bpm),
        });
    }
    points
}

fn segment_sections(
    onsets: &[OnsetEvent],
    samples: &[f32],
    sample_rate: u32,
) -> Vec<RhythmSection> {
    let duration = samples.len() as f64 / f64::from(sample_rate);
    let block_secs = 4.0_f64;
    let block_count = (duration / block_secs).ceil() as usize;
    let mut sections = Vec::with_capacity(block_count);

    for b in 0..block_count {
        let start_s = b as f64 * block_secs;
        let end_s = ((b + 1) as f64 * block_secs).min(duration);
        let len_s = (end_s - start_s).max(0.001);

        let count = onsets
            .iter()
            .filter(|o| o.time_secs >= start_s && o.time_secs < end_s)
            .count();
        let onset_density_hz = count as f64 / len_s;

        let s_idx = ((start_s * f64::from(sample_rate)) as usize).min(samples.len());
        let e_idx = ((end_s * f64::from(sample_rate)) as usize).min(samples.len());
        let rms = if e_idx > s_idx {
            let sum_sq: f64 = samples[s_idx..e_idx]
                .iter()
                .map(|&v| f64::from(v) * f64::from(v))
                .sum();
            (sum_sq / (e_idx - s_idx) as f64).sqrt()
        } else {
            0.0
        };
        let rms_dbfs = if rms > 1e-7 {
            20.0 * rms.log10()
        } else {
            -144.0
        };

        sections.push(RhythmSection {
            start_secs: round2(start_s),
            end_secs: round2(end_s),
            onset_count: count,
            onset_density_hz: round2(onset_density_hz),
            rms_dbfs: round2(rms_dbfs),
        });
    }
    sections
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

fn round4(v: f64) -> f64 {
    (v * 10_000.0).round() / 10_000.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_105_bpm_synthetic_pulses() {
        let sr = 44_100_u32;
        let duration_secs = 8.0_f64;
        let total = (duration_secs * f64::from(sr)) as usize;
        let mut samples = vec![0.0_f32; total];

        let beat_secs = 60.0 / 105.0;
        let mut t = 0.2_f64;
        while t < duration_secs - 0.1 {
            let idx = (t * f64::from(sr)) as usize;
            for k in 0..800 {
                if idx + k < total {
                    let env = (-f64::from(k as u32) / 160.0).exp();
                    let osc = (2.0 * PI * 180.0 * (k as f64) / f64::from(sr)).sin();
                    samples[idx + k] += (0.85 * env * osc) as f32;
                }
            }
            t += beat_secs;
        }

        let report =
            analyze_rhythm_samples("synthetic_105.wav", &samples, sr, RhythmOptions::default())
                .expect("rhythm analysis");
        assert!(
            (report.global_bpm - 105.0).abs() <= 2.5,
            "expected ~105 BPM, got {}",
            report.global_bpm
        );
        assert!(
            report.onset_count >= 12,
            "expected >=12 onsets, got {}",
            report.onset_count
        );
    }
}
