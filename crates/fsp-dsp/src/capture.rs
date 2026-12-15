//! Audio capture capabilities and Windows WASAPI loopback WAV capture.

use std::path::Path;

use fsp_core::error::{FspError, Result};

use crate::types::{AudioCapabilities, CaptureResult};

#[cfg(windows)]
use crate::analyzer::{SILENCE_ASIO_THRESHOLD_DB, linear_to_db};

/// Query host audio capture capabilities and recommended analysis mode.
pub fn audio_capabilities() -> AudioCapabilities {
    #[cfg(windows)]
    {
        windows_impl::audio_capabilities()
    }
    #[cfg(not(windows))]
    {
        AudioCapabilities {
            backend: "bounce-only".to_owned(),
            loopback_ready: false,
            recommended_mode: "bounce-to-analyze".to_owned(),
            default_device_name: None,
            notes: "WASAPI loopback is only available on Windows; bounce or export a WAV from Studio Pro and analyze it with analyze_wav.".to_owned(),
        }
    }
}

/// Capture system loopback audio into a 32-bit float WAV file for `seconds` seconds.
///
/// On Windows, uses WASAPI shared-mode loopback on the default render endpoint. If the captured
/// signal is effectively silent (`peak_dbfs <= -140.0`), `recommend_bounce` is set to `true`
/// because the DAW is likely outputting directly via ASIO.
pub fn capture_loopback_wav(out_path: &Path, seconds: f64) -> Result<CaptureResult> {
    if !seconds.is_finite() || seconds <= 0.0 || seconds > 300.0 {
        return Err(FspError::validation(format!(
            "capture duration must be finite and in (0, 300] seconds, got {seconds}"
        )));
    }

    #[cfg(windows)]
    {
        windows_impl::capture_loopback_wav(out_path, seconds)
    }
    #[cfg(not(windows))]
    {
        let _ = out_path;
        Err(
            FspError::audio("wasapi loopback capture is only supported on windows").with_hint(
                "export or bounce a wav from studio pro and analyze it with analyze_wav",
            ),
        )
    }
}

#[cfg(windows)]
mod windows_impl {
    use std::collections::VecDeque;
    use std::path::Path;
    use std::thread;
    use std::time::{Duration, Instant};

    use fsp_core::error::{FspError, Result};
    use hound::{SampleFormat, WavSpec, WavWriter};
    use tracing::debug;
    use wasapi::{DeviceEnumerator, Direction, SampleType, StreamMode, WaveFormat, initialize_mta};

    use super::{SILENCE_ASIO_THRESHOLD_DB, linear_to_db};
    use crate::types::{AudioCapabilities, CaptureResult};

    pub(super) fn audio_capabilities() -> AudioCapabilities {
        // Initialize COM on this thread if not already initialized; ignore HRESULT if already STA/MTA.
        let _ = initialize_mta();

        let probe = DeviceEnumerator::new()
            .and_then(|enumerator| enumerator.get_default_device(Direction::Render))
            .map(|device| device.get_friendlyname().ok());

        match probe {
            Ok(device_name) => AudioCapabilities {
                backend: "wasapi-loopback".to_owned(),
                loopback_ready: true,
                recommended_mode: "wasapi-loopback".to_owned(),
                default_device_name: device_name,
                notes: "WASAPI loopback ready on default render endpoint; use bounce-to-analyze if Studio Pro is configured for exclusive ASIO.".to_owned(),
            },
            Err(err) => AudioCapabilities {
                backend: "wasapi-loopback".to_owned(),
                loopback_ready: false,
                recommended_mode: "bounce-to-analyze".to_owned(),
                default_device_name: None,
                notes: format!(
                    "WASAPI default render endpoint unavailable ({err}); use bounce-to-analyze."
                ),
            },
        }
    }

    struct LoopbackSession {
        audio_client: wasapi::AudioClient,
        capture_client: wasapi::AudioCaptureClient,
        sample_rate: u32,
        channels: u16,
    }

    fn init_loopback_session() -> Result<LoopbackSession> {
        let _ = initialize_mta();

        let enumerator = DeviceEnumerator::new().map_err(|err| {
            FspError::audio(format!("failed to create wasapi device enumerator: {err}"))
                .with_source(err)
        })?;
        let device = enumerator
            .get_default_device(Direction::Render)
            .map_err(|err| {
                FspError::audio(format!(
                    "failed to acquire default wasapi render device: {err}"
                ))
                .with_source(err)
            })?;
        let mut audio_client = device.get_iaudioclient().map_err(|err| {
            FspError::audio(format!("failed to activate wasapi audio client: {err}"))
                .with_source(err)
        })?;

        let mix_format = audio_client.get_mixformat().map_err(|err| {
            FspError::audio(format!("failed to query wasapi mix format: {err}")).with_source(err)
        })?;
        let sample_rate = mix_format.get_samplespersec();
        let channels = mix_format.get_nchannels().clamp(1, 2);

        let desired_format = WaveFormat::new(
            32,
            32,
            SampleType::Float,
            sample_rate as usize,
            usize::from(channels),
            None,
        );
        let (default_period, _min_period) = audio_client.get_device_period().map_err(|err| {
            FspError::audio(format!("failed to query wasapi device period: {err}")).with_source(err)
        })?;

        let mode = StreamMode::PollingShared {
            autoconvert: true,
            buffer_duration_hns: default_period.max(200_000),
        };
        audio_client
            .initialize_client(&desired_format, Direction::Capture, mode, None)
            .map_err(|err| {
                FspError::audio(format!(
                    "failed to initialize wasapi loopback client: {err}"
                ))
                .with_source(err)
            })?;

        let capture_client = audio_client.get_audiocaptureclient().map_err(|err| {
            FspError::audio(format!("failed to acquire wasapi capture client: {err}"))
                .with_source(err)
        })?;

        Ok(LoopbackSession {
            audio_client,
            capture_client,
            sample_rate,
            channels,
        })
    }

    fn drain_deque_to_wav<W: std::io::Write + std::io::Seek>(
        deque: &mut VecDeque<u8>,
        writer: &mut WavWriter<W>,
        channels: u16,
        bytes_per_frame: usize,
        target_frames: usize,
        frames_written: &mut usize,
        peak_linear: &mut f64,
    ) -> Result<()> {
        while deque.len() >= bytes_per_frame && *frames_written < target_frames {
            for _ in 0..channels {
                let b0 = deque.pop_front().unwrap_or(0);
                let b1 = deque.pop_front().unwrap_or(0);
                let b2 = deque.pop_front().unwrap_or(0);
                let b3 = deque.pop_front().unwrap_or(0);
                let sample = f32::from_le_bytes([b0, b1, b2, b3]);
                let abs = f64::from(sample).abs();
                if abs > *peak_linear {
                    *peak_linear = abs;
                }
                writer.write_sample(sample).map_err(|err| {
                    FspError::audio(format!("failed writing captured sample: {err}"))
                        .with_source(err)
                })?;
            }
            *frames_written += 1;
        }
        Ok(())
    }

    pub(super) fn capture_loopback_wav(out_path: &Path, seconds: f64) -> Result<CaptureResult> {
        let session = init_loopback_session()?;
        let spec = WavSpec {
            channels: session.channels,
            sample_rate: session.sample_rate,
            bits_per_sample: 32,
            sample_format: SampleFormat::Float,
        };
        let mut writer = WavWriter::create(out_path, spec).map_err(|err| {
            FspError::audio(format!(
                "failed to create output wav '{}': {err}",
                out_path.display()
            ))
            .with_source(err)
        })?;

        let bytes_per_frame = std::mem::size_of::<f32>() * usize::from(session.channels);
        let target_frames = (f64::from(session.sample_rate) * seconds).round().max(1.0) as usize;
        let mut deque: VecDeque<u8> = VecDeque::with_capacity(bytes_per_frame * 4096);
        let mut frames_written: usize = 0;
        let mut peak_linear: f64 = 0.0;

        debug!(
            out_path = %out_path.display(),
            sample_rate = session.sample_rate,
            channels = session.channels,
            seconds,
            "starting wasapi loopback capture"
        );

        session.audio_client.start_stream().map_err(|err| {
            FspError::audio(format!("failed to start wasapi loopback stream: {err}"))
                .with_source(err)
        })?;

        let deadline = Instant::now() + Duration::from_secs_f64(seconds + 0.25);

        while frames_written < target_frames && Instant::now() < deadline {
            let mut got_packet = false;
            loop {
                let next_frames = session
                    .capture_client
                    .get_next_packet_size()
                    .map_err(|err| {
                        let _ = session.audio_client.stop_stream();
                        FspError::audio(format!("wasapi get_next_packet_size failed: {err}"))
                            .with_source(err)
                    })?;
                if next_frames.unwrap_or(0) == 0 {
                    break;
                }
                got_packet = true;
                session
                    .capture_client
                    .read_from_device_to_deque(&mut deque)
                    .map_err(|err| {
                        let _ = session.audio_client.stop_stream();
                        FspError::audio(format!("wasapi read_from_device failed: {err}"))
                            .with_source(err)
                    })?;

                if let Err(err) = drain_deque_to_wav(
                    &mut deque,
                    &mut writer,
                    session.channels,
                    bytes_per_frame,
                    target_frames,
                    &mut frames_written,
                    &mut peak_linear,
                ) {
                    let _ = session.audio_client.stop_stream();
                    return Err(err);
                }
            }

            if !got_packet {
                thread::sleep(Duration::from_millis(10));
            }
        }

        let _ = session.audio_client.stop_stream();

        while frames_written < target_frames {
            for _ in 0..session.channels {
                writer.write_sample(0.0_f32).map_err(|err| {
                    FspError::audio(format!("failed writing silence padding sample: {err}"))
                        .with_source(err)
                })?;
            }
            frames_written += 1;
        }

        writer.finalize().map_err(|err| {
            FspError::audio(format!(
                "failed finalizing wav '{}': {err}",
                out_path.display()
            ))
            .with_source(err)
        })?;

        let peak_dbfs = linear_to_db(peak_linear);
        let duration_secs = frames_written as f64 / f64::from(session.sample_rate);

        Ok(CaptureResult {
            path: out_path.display().to_string(),
            sample_rate: session.sample_rate,
            channels: session.channels,
            duration_secs,
            frames_captured: frames_written,
            peak_dbfs,
            recommend_bounce: peak_dbfs <= SILENCE_ASIO_THRESHOLD_DB,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fsp_core::error::ErrorKind;

    #[test]
    fn capabilities_reports_expected_platform_backend() {
        let caps = audio_capabilities();
        #[cfg(windows)]
        assert_eq!(caps.backend, "wasapi-loopback");
        #[cfg(not(windows))]
        {
            assert_eq!(caps.backend, "bounce-only");
            assert!(!caps.loopback_ready);
        }
        assert_ne!(caps.recommended_mode, "");
    }

    #[test]
    fn capture_rejects_invalid_duration() {
        let dir = tempfile::tempdir().expect("tempdir");
        let out = dir.path().join("bad.wav");

        let err_zero = capture_loopback_wav(&out, 0.0).expect_err("zero seconds must fail");
        assert_eq!(err_zero.kind(), ErrorKind::Validation);

        let err_neg = capture_loopback_wav(&out, -1.0).expect_err("negative seconds must fail");
        assert_eq!(err_neg.kind(), ErrorKind::Validation);

        let err_huge = capture_loopback_wav(&out, 999.0).expect_err("huge seconds must fail");
        assert_eq!(err_huge.kind(), ErrorKind::Validation);
    }
}
