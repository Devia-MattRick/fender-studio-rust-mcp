//! Pure-Rust WAV analyzer computing EBU R128 loudness, dynamics, stereo metrics, and 6-band FFT.

use std::f64::consts::PI;
use std::path::Path;

use ebur128::{EbuR128, Mode};
use fsp_core::error::{FspError, Result};
use hound::{SampleFormat, WavReader};
use rustfft::FftPlanner;
use rustfft::num_complex::Complex;
use tracing::debug;

use crate::types::{AudioAnalysisReport, BandEnergy, ReferenceDelta, StereoMetrics};

/// Floor in dBFS / LUFS used for digital silence so JSON reports always contain finite numbers.
pub(crate) const SILENCE_FLOOR_DB: f64 = -144.0;

/// Threshold in dBFS at or below which a signal is treated as suspected ASIO/silence.
pub(crate) const SILENCE_ASIO_THRESHOLD_DB: f64 = -140.0;

const CLIP_SAMPLE_THRESHOLD: f32 = 0.9999;
const FFT_SIZE: usize = 4096;
const FFT_HOP: usize = FFT_SIZE / 2;
const LOW_END_CUTOFF_HZ: f64 = 120.0;

/// Convert a linear amplitude (`>= 0.0`) to decibels, clamped to [`SILENCE_FLOOR_DB`].
pub(crate) fn linear_to_db(linear: f64) -> f64 {
    if !linear.is_finite() || linear <= 0.0 {
        SILENCE_FLOOR_DB
    } else {
        (20.0 * linear.log10()).max(SILENCE_FLOOR_DB)
    }
}

fn sanitize_lufs(lufs: f64) -> f64 {
    if !lufs.is_finite() || lufs < SILENCE_FLOOR_DB {
        SILENCE_FLOOR_DB
    } else {
        lufs
    }
}

struct DecodedWav {
    samples: Vec<f32>,
    sample_rate: u32,
    channels: u16,
    bits_per_sample: u16,
}

fn read_wav_f32(path: &Path) -> Result<DecodedWav> {
    let mut reader = WavReader::open(path).map_err(|err| {
        FspError::audio(format!("failed to open wav '{}': {err}", path.display())).with_source(err)
    })?;
    let spec = reader.spec();

    if spec.channels == 0 || spec.channels > 2 {
        return Err(FspError::validation(format!(
            "unsupported channel count {} in '{}': only mono (1) and stereo (2) WAVs are supported",
            spec.channels,
            path.display()
        )));
    }
    if spec.sample_rate == 0 {
        return Err(FspError::validation(format!(
            "invalid sample rate 0 in '{}'",
            path.display()
        )));
    }

    let samples: Vec<f32> = match (spec.sample_format, spec.bits_per_sample) {
        (SampleFormat::Float, 32) => reader
            .samples::<f32>()
            .map(|res| {
                res.map_err(|err| {
                    FspError::audio(format!(
                        "failed to decode 32-bit float sample in '{}': {err}",
                        path.display()
                    ))
                    .with_source(err)
                })
            })
            .collect::<Result<Vec<f32>>>()?,
        (SampleFormat::Int, 16) => reader
            .samples::<i16>()
            .map(|res| {
                res.map(|s| f32::from(s) / 32_768.0).map_err(|err| {
                    FspError::audio(format!(
                        "failed to decode 16-bit int sample in '{}': {err}",
                        path.display()
                    ))
                    .with_source(err)
                })
            })
            .collect::<Result<Vec<f32>>>()?,
        (SampleFormat::Int, 24) => reader
            .samples::<i32>()
            .map(|res| {
                res.map(|s| (s as f32) / 8_388_608.0).map_err(|err| {
                    FspError::audio(format!(
                        "failed to decode 24-bit int sample in '{}': {err}",
                        path.display()
                    ))
                    .with_source(err)
                })
            })
            .collect::<Result<Vec<f32>>>()?,
        (SampleFormat::Int, 32) => reader
            .samples::<i32>()
            .map(|res| {
                res.map(|s| (s as f32) / 2_147_483_648.0).map_err(|err| {
                    FspError::audio(format!(
                        "failed to decode 32-bit int sample in '{}': {err}",
                        path.display()
                    ))
                    .with_source(err)
                })
            })
            .collect::<Result<Vec<f32>>>()?,
        (fmt, bits) => {
            return Err(FspError::validation(format!(
                "unsupported wav format {fmt:?} {bits}-bit in '{}': expected 16/24/32-bit int or 32-bit float",
                path.display()
            )));
        }
    };

    let channels = usize::from(spec.channels);
    if samples.len() < channels || !samples.len().is_multiple_of(channels) {
        return Err(FspError::validation(format!(
            "wav '{}' contains no complete audio frames",
            path.display()
        )));
    }

    Ok(DecodedWav {
        samples,
        sample_rate: spec.sample_rate,
        channels: spec.channels,
        bits_per_sample: spec.bits_per_sample,
    })
}

struct LoudnessStats {
    integrated_lufs: f64,
    short_term_max_lufs: f64,
    momentary_max_lufs: f64,
    lra_lu: f64,
    true_peak_dbtp: f64,
    sample_peak_dbfs: f64,
}

fn compute_ebu_r128(samples: &[f32], channels: u16, sample_rate: u32) -> Result<LoudnessStats> {
    let mode = Mode::I | Mode::S | Mode::M | Mode::LRA | Mode::SAMPLE_PEAK | Mode::TRUE_PEAK;
    let mut ebu = EbuR128::new(u32::from(channels), sample_rate, mode).map_err(|err| {
        FspError::audio(format!("failed to initialize ebur128 analyzer: {err}")).with_source(err)
    })?;

    let ch_usize = usize::from(channels);
    let step_frames = (sample_rate as usize / 10).max(1);
    let step_samples = step_frames * ch_usize;
    let short_term_frames = (sample_rate as usize).saturating_mul(3);
    let momentary_frames = (sample_rate as usize * 4) / 10;

    let mut frames_fed: usize = 0;
    let mut momentary_max = f64::NEG_INFINITY;
    let mut short_term_max = f64::NEG_INFINITY;

    for chunk in samples.chunks(step_samples) {
        ebu.add_frames_f32(chunk).map_err(|err| {
            FspError::audio(format!("ebur128 frame processing failed: {err}")).with_source(err)
        })?;
        frames_fed += chunk.len() / ch_usize;

        if frames_fed >= momentary_frames
            && let Ok(m) = ebu.loudness_momentary()
            && m.is_finite()
            && m > momentary_max
        {
            momentary_max = m;
        }
        if frames_fed >= short_term_frames
            && let Ok(s) = ebu.loudness_shortterm()
            && s.is_finite()
            && s > short_term_max
        {
            short_term_max = s;
        }
    }

    // For short clips (< 400ms or < 3s), sample the final window values if finite.
    if !momentary_max.is_finite()
        && let Ok(m) = ebu.loudness_momentary()
        && m.is_finite()
    {
        momentary_max = m;
    }
    if !short_term_max.is_finite()
        && let Ok(s) = ebu.loudness_shortterm()
        && s.is_finite()
    {
        short_term_max = s;
    }

    let integrated_lufs = sanitize_lufs(ebu.loudness_global().map_err(|err| {
        FspError::audio(format!("ebur128 integrated loudness failed: {err}")).with_source(err)
    })?);
    let lra_raw = ebu.loudness_range().map_err(|err| {
        FspError::audio(format!("ebur128 loudness range failed: {err}")).with_source(err)
    })?;
    let lra_lu = if lra_raw.is_finite() && lra_raw >= 0.0 {
        lra_raw
    } else {
        0.0
    };

    let mut max_true_peak: f64 = 0.0;
    let mut max_sample_peak: f64 = 0.0;
    for ch in 0..u32::from(channels) {
        let tp = ebu.true_peak(ch).map_err(|err| {
            FspError::audio(format!("ebur128 true peak failed: {err}")).with_source(err)
        })?;
        let sp = ebu.sample_peak(ch).map_err(|err| {
            FspError::audio(format!("ebur128 sample peak failed: {err}")).with_source(err)
        })?;
        if tp > max_true_peak {
            max_true_peak = tp;
        }
        if sp > max_sample_peak {
            max_sample_peak = sp;
        }
    }

    Ok(LoudnessStats {
        integrated_lufs,
        short_term_max_lufs: sanitize_lufs(short_term_max),
        momentary_max_lufs: sanitize_lufs(momentary_max),
        lra_lu,
        true_peak_dbtp: linear_to_db(max_true_peak),
        sample_peak_dbfs: linear_to_db(max_sample_peak),
    })
}

fn compute_dynamics(samples: &[f32]) -> (u64, f64) {
    let mut clipped: u64 = 0;
    let mut sum_sq: f64 = 0.0;
    for &s in samples {
        if s.abs() >= CLIP_SAMPLE_THRESHOLD {
            clipped += 1;
        }
        let v = f64::from(s);
        sum_sq += v * v;
    }
    let rms_linear = if samples.is_empty() {
        0.0
    } else {
        (sum_sq / samples.len() as f64).sqrt()
    };
    (clipped, linear_to_db(rms_linear))
}

fn compute_stereo_time_domain(samples: &[f32], channels: u16) -> (f64, f64) {
    if channels == 1 {
        return (1.0, 0.0);
    }

    let mut cross_product: f64 = 0.0;
    let mut left_energy: f64 = 0.0;
    let mut right_energy: f64 = 0.0;
    let mut mid_energy: f64 = 0.0;
    let mut side_energy: f64 = 0.0;
    let mut frames: usize = 0;

    for &[left_sample, right_sample] in samples.as_chunks::<2>().0 {
        let left = f64::from(left_sample);
        let right = f64::from(right_sample);
        let mid = f64::midpoint(left, right);
        let side = 0.5 * (left - right);
        cross_product += left * right;
        left_energy += left * left;
        right_energy += right * right;
        mid_energy += mid * mid;
        side_energy += side * side;
        frames += 1;
    }

    let corr_denom = (left_energy * right_energy).sqrt();
    let correlation = if corr_denom > 1e-18 {
        (cross_product / corr_denom).clamp(-1.0, 1.0)
    } else {
        1.0
    };

    let width = if frames > 0 {
        let mid_rms = (mid_energy / frames as f64).sqrt();
        let side_rms = (side_energy / frames as f64).sqrt();
        let denom = mid_rms + side_rms;
        if denom > 1e-12 {
            (side_rms / denom).clamp(0.0, 1.0)
        } else {
            0.0
        }
    } else {
        0.0
    };

    (correlation, width)
}

fn compute_spectral_and_low_end(
    samples: &[f32],
    channels: u16,
    sample_rate: u32,
) -> (BandEnergy, f64) {
    let ch = usize::from(channels);
    let frame_count = samples.len() / ch;

    let mut planner = FftPlanner::<f64>::new();
    let fft = planner.plan_fft_forward(FFT_SIZE);

    let hann: Vec<f64> = (0..FFT_SIZE)
        .map(|i| 0.5 * (1.0 - (2.0 * PI * i as f64 / (FFT_SIZE - 1) as f64).cos()))
        .collect();

    let mut mid_buf = vec![Complex::new(0.0_f64, 0.0_f64); FFT_SIZE];
    let mut side_buf = vec![Complex::new(0.0_f64, 0.0_f64); FFT_SIZE];

    let mut sub_e = 0.0_f64;
    let mut low_e = 0.0_f64;
    let mut low_mid_e = 0.0_f64;
    let mut mid_e = 0.0_f64;
    let mut presence_e = 0.0_f64;
    let mut air_e = 0.0_f64;

    let mut low_end_mid_e = 0.0_f64;
    let mut low_end_side_e = 0.0_f64;

    let bin_hz = f64::from(sample_rate) / FFT_SIZE as f64;
    let nyquist_bin = FFT_SIZE / 2;

    let mut start = 0usize;
    loop {
        for i in 0..FFT_SIZE {
            let idx = start + i;
            let (m, s) = if idx < frame_count {
                if ch == 2 {
                    let l = f64::from(samples[idx * 2]);
                    let r = f64::from(samples[idx * 2 + 1]);
                    (f64::midpoint(l, r), 0.5 * (l - r))
                } else {
                    (f64::from(samples[idx]), 0.0)
                }
            } else {
                (0.0, 0.0)
            };
            let w = hann[i];
            mid_buf[i] = Complex::new(m * w, 0.0);
            side_buf[i] = Complex::new(s * w, 0.0);
        }

        fft.process(&mut mid_buf);
        if ch == 2 {
            fft.process(&mut side_buf);
        }

        for k in 1..=nyquist_bin {
            let freq = k as f64 * bin_hz;
            let m_pow = mid_buf[k].norm_sqr();
            let s_pow = if ch == 2 { side_buf[k].norm_sqr() } else { 0.0 };
            let total_pow = m_pow + s_pow;

            if (20.0..LOW_END_CUTOFF_HZ).contains(&freq) {
                low_end_mid_e += m_pow;
                low_end_side_e += s_pow;
            }

            if (20.0..60.0).contains(&freq) {
                sub_e += total_pow;
            } else if (60.0..200.0).contains(&freq) {
                low_e += total_pow;
            } else if (200.0..500.0).contains(&freq) {
                low_mid_e += total_pow;
            } else if (500.0..2000.0).contains(&freq) {
                mid_e += total_pow;
            } else if (2000.0..6000.0).contains(&freq) {
                presence_e += total_pow;
            } else if (6000.0..=20000.0).contains(&freq) {
                air_e += total_pow;
            }
        }

        if start + FFT_SIZE >= frame_count {
            break;
        }
        start += FFT_HOP;
    }

    let total_band_e = sub_e + low_e + low_mid_e + mid_e + presence_e + air_e;
    let bands = if total_band_e > 1e-18 {
        let scale = 100.0 / total_band_e;
        BandEnergy {
            sub: sub_e * scale,
            low: low_e * scale,
            low_mid: low_mid_e * scale,
            mid: mid_e * scale,
            presence: presence_e * scale,
            air: air_e * scale,
        }
    } else {
        BandEnergy::default()
    };

    let low_end_mono_ratio = if ch == 1 {
        1.0
    } else {
        let low_total = low_end_mid_e + low_end_side_e;
        if low_total > 1e-12 && low_total > total_band_e * 1e-6 {
            (low_end_mid_e / low_total).clamp(0.0, 1.0)
        } else {
            1.0
        }
    };

    (bands, low_end_mono_ratio)
}

fn build_flags(
    channels: u16,
    sample_peak_dbfs: f64,
    true_peak_dbtp: f64,
    clipped_samples: u64,
    stereo: &StereoMetrics,
) -> Vec<String> {
    let mut flags = Vec::new();
    let is_silent = sample_peak_dbfs <= SILENCE_ASIO_THRESHOLD_DB;

    if is_silent {
        flags.push("silence_asio_suspected".to_owned());
        return flags;
    }

    if clipped_samples > 0 {
        flags.push("clipping_detected".to_owned());
    }
    if true_peak_dbtp > -1.0 {
        flags.push("high_true_peak".to_owned());
    }
    if channels == 2 && stereo.correlation < 0.2 {
        flags.push("phase_correlation_low".to_owned());
    }
    if channels == 2 && stereo.low_end_mono_ratio < 0.7 {
        flags.push("low_end_not_mono".to_owned());
    }

    flags
}

fn compute_reference_delta(
    target: &AudioAnalysisReport,
    reference: &AudioAnalysisReport,
) -> ReferenceDelta {
    ReferenceDelta {
        integrated_lufs_delta: target.integrated_lufs - reference.integrated_lufs,
        true_peak_dbtp_delta: target.true_peak_dbtp - reference.true_peak_dbtp,
        lra_lu_delta: target.lra_lu - reference.lra_lu,
        crest_factor_db_delta: target.crest_factor_db - reference.crest_factor_db,
        stereo_width_delta: target.stereo.width - reference.stereo.width,
        band_energy_delta: BandEnergy {
            sub: target.bands.sub - reference.bands.sub,
            low: target.bands.low - reference.bands.low,
            low_mid: target.bands.low_mid - reference.bands.low_mid,
            mid: target.bands.mid - reference.bands.mid,
            presence: target.bands.presence - reference.bands.presence,
            air: target.bands.air - reference.bands.air,
        },
    }
}

/// Analyze a mono or stereo WAV file and optionally compare it against a reference WAV.
pub fn analyze_wav(path: &Path, reference_opt: Option<&Path>) -> Result<AudioAnalysisReport> {
    debug!(path = %path.display(), "analyzing wav file");

    let decoded = read_wav_f32(path)?;
    let frame_count = decoded.samples.len() / usize::from(decoded.channels);
    let duration_secs = frame_count as f64 / f64::from(decoded.sample_rate);

    let loudness = compute_ebu_r128(&decoded.samples, decoded.channels, decoded.sample_rate)?;
    let (clipped_samples, rms_dbfs) = compute_dynamics(&decoded.samples);
    let (correlation, width) = compute_stereo_time_domain(&decoded.samples, decoded.channels);
    let (bands, low_end_mono_ratio) =
        compute_spectral_and_low_end(&decoded.samples, decoded.channels, decoded.sample_rate);

    let is_silent = loudness.sample_peak_dbfs <= SILENCE_ASIO_THRESHOLD_DB;
    let crest_factor_db = if is_silent {
        0.0
    } else {
        (loudness.sample_peak_dbfs - rms_dbfs).max(0.0)
    };
    let plr_lu = if is_silent || loudness.integrated_lufs <= SILENCE_FLOOR_DB + 0.1 {
        0.0
    } else {
        loudness.true_peak_dbtp - loudness.integrated_lufs
    };

    let stereo = StereoMetrics {
        correlation,
        width,
        low_end_mono_ratio,
    };
    let flags = build_flags(
        decoded.channels,
        loudness.sample_peak_dbfs,
        loudness.true_peak_dbtp,
        clipped_samples,
        &stereo,
    );

    let mut report = AudioAnalysisReport {
        path: path.display().to_string(),
        sample_rate: decoded.sample_rate,
        channels: decoded.channels,
        bits_per_sample: decoded.bits_per_sample,
        duration_secs,
        frame_count,
        integrated_lufs: loudness.integrated_lufs,
        short_term_max_lufs: loudness.short_term_max_lufs,
        momentary_max_lufs: loudness.momentary_max_lufs,
        lra_lu: loudness.lra_lu,
        true_peak_dbtp: loudness.true_peak_dbtp,
        sample_peak_dbfs: loudness.sample_peak_dbfs,
        clipped_samples,
        rms_dbfs,
        crest_factor_db,
        plr_lu,
        stereo,
        bands,
        flags,
        reference_delta: None,
    };

    if let Some(ref_path) = reference_opt {
        let ref_report = analyze_wav(ref_path, None)?;
        report.reference_delta = Some(compute_reference_delta(&report, &ref_report));
    }

    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hound::{WavSpec, WavWriter};
    use tempfile::tempdir;

    fn write_stereo_f32_wav(
        path: &Path,
        sample_rate: u32,
        duration_secs: f64,
        mut sample_fn: impl FnMut(f64) -> (f32, f32),
    ) {
        let spec = WavSpec {
            channels: 2,
            sample_rate,
            bits_per_sample: 32,
            sample_format: SampleFormat::Float,
        };
        let mut writer = WavWriter::create(path, spec).expect("create wav");
        let total_frames = (f64::from(sample_rate) * duration_secs) as usize;
        for i in 0..total_frames {
            let t = i as f64 / f64::from(sample_rate);
            let (l, r) = sample_fn(t);
            writer.write_sample(l).expect("write L");
            writer.write_sample(r).expect("write R");
        }
        writer.finalize().expect("finalize wav");
    }

    #[test]
    fn stereo_1khz_sine_minus_14_dbfs() {
        let dir = tempdir().expect("tempdir");
        let wav_path = dir.path().join("sine_1khz_m14.wav");
        let amp = 10.0_f64.powf(-14.0 / 20.0) as f32;

        write_stereo_f32_wav(&wav_path, 48_000, 4.0, |t| {
            let s = amp * (2.0 * PI * 1000.0 * t).sin() as f32;
            (s, s)
        });

        let report = analyze_wav(&wav_path, None).expect("analyze sine");

        assert_eq!(report.sample_rate, 48_000);
        assert_eq!(report.channels, 2);
        assert!(
            (-15.5..=-13.5).contains(&report.integrated_lufs),
            "expected ~-14 LUFS, got {}",
            report.integrated_lufs
        );
        assert!(
            (-14.5..=-13.5).contains(&report.true_peak_dbtp),
            "expected ~-14 dBTP, got {}",
            report.true_peak_dbtp
        );
        assert!(
            (report.stereo.correlation - 1.0).abs() < 0.01,
            "expected correlation ~+1.0, got {}",
            report.stereo.correlation
        );
        assert!(
            report.stereo.width < 0.01,
            "expected near-zero stereo width, got {}",
            report.stereo.width
        );
        assert!(
            report.bands.mid > 90.0,
            "expected mid band dominance > 90%, got {}",
            report.bands.mid
        );
        assert!(
            report.flags.is_empty(),
            "expected no warning flags, got {:?}",
            report.flags
        );
    }

    #[test]
    fn antiphase_stereo_sine_flags_low_correlation() {
        let dir = tempdir().expect("tempdir");
        let wav_path = dir.path().join("antiphase_1khz.wav");
        let amp = 10.0_f64.powf(-14.0 / 20.0) as f32;

        write_stereo_f32_wav(&wav_path, 48_000, 2.0, |t| {
            let s = amp * (2.0 * PI * 1000.0 * t).sin() as f32;
            (s, -s)
        });

        let report = analyze_wav(&wav_path, None).expect("analyze antiphase");

        assert!(
            (report.stereo.correlation + 1.0).abs() < 0.01,
            "expected correlation ~-1.0, got {}",
            report.stereo.correlation
        );
        assert!(
            report.stereo.width > 0.99,
            "expected width ~1.0, got {}",
            report.stereo.width
        );
        assert!(
            report.flags.iter().any(|f| f == "phase_correlation_low"),
            "expected phase_correlation_low flag, got {:?}",
            report.flags
        );
        assert!(
            report.bands.mid > 90.0,
            "expected mid band energy preserved even in anti-phase, got {}",
            report.bands.mid
        );
    }

    #[test]
    fn silence_wav_flags_asio_suspected() {
        let dir = tempdir().expect("tempdir");
        let wav_path = dir.path().join("silence.wav");

        write_stereo_f32_wav(&wav_path, 48_000, 1.0, |_| (0.0, 0.0));

        let report = analyze_wav(&wav_path, None).expect("analyze silence");

        assert!(
            report.sample_peak_dbfs <= SILENCE_ASIO_THRESHOLD_DB,
            "expected peak <= -140 dBFS, got {}",
            report.sample_peak_dbfs
        );
        assert!(
            report.flags.iter().any(|f| f == "silence_asio_suspected"),
            "expected silence_asio_suspected flag, got {:?}",
            report.flags
        );
        assert!(report.integrated_lufs.is_finite());
        assert!(report.true_peak_dbtp.is_finite());
    }

    #[test]
    fn reference_ab_comparison_delta_accuracy() {
        let dir = tempdir().expect("tempdir");
        let target_path = dir.path().join("target_m10.wav");
        let ref_path = dir.path().join("ref_m16.wav");

        let amp_target = 10.0_f64.powf(-10.0 / 20.0) as f32;
        let amp_ref = 10.0_f64.powf(-16.0 / 20.0) as f32;

        write_stereo_f32_wav(&target_path, 48_000, 4.0, |t| {
            let s = amp_target * (2.0 * PI * 1000.0 * t).sin() as f32;
            (s, s)
        });
        write_stereo_f32_wav(&ref_path, 48_000, 4.0, |t| {
            let s = amp_ref * (2.0 * PI * 1000.0 * t).sin() as f32;
            (s, s)
        });

        let report = analyze_wav(&target_path, Some(&ref_path)).expect("analyze with ref");
        let delta = report.reference_delta.expect("reference delta present");

        assert!(
            (delta.integrated_lufs_delta - 6.0).abs() < 0.25,
            "expected +6.0 LU delta, got {}",
            delta.integrated_lufs_delta
        );
        assert!(
            (delta.true_peak_dbtp_delta - 6.0).abs() < 0.25,
            "expected +6.0 dBTP delta, got {}",
            delta.true_peak_dbtp_delta
        );
        assert!(
            delta.band_energy_delta.mid.abs() < 1.0,
            "expected near-zero mid band delta for identical tone, got {}",
            delta.band_energy_delta.mid
        );
    }

    #[test]
    fn low_end_antiphase_flags_low_end_not_mono() {
        let dir = tempdir().expect("tempdir");
        let wav_path = dir.path().join("antiphase_80hz.wav");
        let amp = 10.0_f64.powf(-14.0 / 20.0) as f32;

        write_stereo_f32_wav(&wav_path, 48_000, 2.0, |t| {
            let s = amp * (2.0 * PI * 80.0 * t).sin() as f32;
            (s, -s)
        });

        let report = analyze_wav(&wav_path, None).expect("analyze low end antiphase");
        assert!(
            report.stereo.low_end_mono_ratio < 0.1,
            "expected low_end_mono_ratio < 0.1, got {}",
            report.stereo.low_end_mono_ratio
        );
        assert!(
            report.flags.iter().any(|f| f == "low_end_not_mono"),
            "expected low_end_not_mono flag, got {:?}",
            report.flags
        );
        assert!(
            report.bands.low > 80.0,
            "expected low band dominance > 80%, got {}",
            report.bands.low
        );
    }
}
