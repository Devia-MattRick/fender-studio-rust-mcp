//! Typed domain errors (`thiserror 2.0`), exit code mapping, and retry classification.

use std::fmt;

/// Convenient result alias for `fsp-core` and dependent crates.
pub type Result<T> = std::result::Result<T, FspError>;

/// High-level error classification for CLI exit codes and MCP dual-channel mapping (SEP-1303).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    /// Invalid user/agent input or schema violation.
    Validation,
    /// Requested entity (track, channel, song, plugin, handle) not found.
    NotFound,
    /// DAW bridge unreachable, timed out, or circuit breaker open.
    BridgeUnavailable,
    /// DAW returned a structured business/operational error.
    DawRejected,
    /// Blocked by security policy, MRTR confirmation required, or anti-TOCTOU veto.
    SecurityVeto,
    /// Filesystem, ZIP, XML, UBJSON, or SQLite I/O failure.
    Io,
    /// DSP or audio capture failure.
    Audio,
    /// Internal invariant or serialization error.
    Internal,
}

#[derive(Debug)]
struct FspErrorInner {
    kind: ErrorKind,
    message: String,
    remediation: Option<String>,
    source: Option<Box<dyn std::error::Error + Send + Sync + 'static>>,
}

/// Compact canonical error struct (`size_of::<FspError>() == size_of::<Box<_>>()` <= 128 bytes).
#[derive(Debug, thiserror::Error)]
pub struct FspError(Box<FspErrorInner>);

impl fmt::Display for FspError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0.message)?;
        if let Some(hint) = &self.0.remediation {
            write!(f, " (hint: {hint})")?;
        }
        Ok(())
    }
}

impl FspError {
    /// Create a new typed error with a lowercase, single-clause message.
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self(Box::new(FspErrorInner {
            kind,
            message: message.into(),
            remediation: None,
            source: None,
        }))
    }

    /// Attach an actionable remediation hint for the LLM or CLI user.
    #[must_use]
    pub fn with_hint(mut self, hint: impl Into<String>) -> Self {
        self.0.remediation = Some(hint.into());
        self
    }

    /// Attach an underlying source error (logged internally, never leaked as stack trace).
    #[must_use]
    pub fn with_source<E>(mut self, source: E) -> Self
    where
        E: std::error::Error + Send + Sync + 'static,
    {
        self.0.source = Some(Box::new(source));
        self
    }

    /// Returns the error classification.
    pub fn kind(&self) -> ErrorKind {
        self.0.kind
    }

    /// Returns the raw message without hint.
    pub fn message(&self) -> &str {
        &self.0.message
    }

    /// Returns the optional remediation hint.
    pub fn hint(&self) -> Option<&str> {
        self.0.remediation.as_deref()
    }

    /// Whether this error is transient and safe to retry automatically.
    pub fn is_retryable(&self) -> bool {
        matches!(self.0.kind, ErrorKind::BridgeUnavailable)
    }

    /// Deterministic CLI-Anything exit code mapping (`0` reserved for success).
    pub fn exit_code(&self) -> u8 {
        match self.0.kind {
            ErrorKind::Validation => 2,
            ErrorKind::BridgeUnavailable => 3,
            ErrorKind::SecurityVeto => 4,
            ErrorKind::NotFound
            | ErrorKind::DawRejected
            | ErrorKind::Io
            | ErrorKind::Audio
            | ErrorKind::Internal => 1,
        }
    }

    /// Convenience constructor for validation errors.
    pub fn validation(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Validation, message)
    }

    /// Convenience constructor for not-found errors.
    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::NotFound, message)
    }

    /// Convenience constructor for bridge unavailability errors.
    pub fn bridge_unavailable(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::BridgeUnavailable, message)
    }

    /// Convenience constructor for DAW operational rejections.
    pub fn daw_rejected(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::DawRejected, message)
    }

    /// Convenience constructor for security/MRTR vetoes.
    pub fn security_veto(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::SecurityVeto, message)
    }

    /// Convenience constructor for I/O errors.
    pub fn io(message: impl Into<String>, source: std::io::Error) -> Self {
        Self::new(ErrorKind::Io, message).with_source(source)
    }

    /// Convenience constructor for audio/DSP errors.
    pub fn audio(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Audio, message)
    }

    /// Convenience constructor for internal errors.
    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Internal, message)
    }
}

impl From<std::io::Error> for FspError {
    fn from(err: std::io::Error) -> Self {
        Self::new(ErrorKind::Io, format!("i/o failure: {err}")).with_source(err)
    }
}

impl From<serde_json::Error> for FspError {
    fn from(err: serde_json::Error) -> Self {
        Self::new(
            ErrorKind::Validation,
            format!("json serialization error: {err}"),
        )
        .with_source(err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_size_stays_compact() {
        assert!(
            std::mem::size_of::<FspError>() <= 128,
            "FspError must stay <= 128 bytes"
        );
    }

    #[test]
    fn exit_codes_are_deterministic() {
        assert_eq!(FspError::validation("bad arg").exit_code(), 2);
        assert_eq!(FspError::bridge_unavailable("timeout").exit_code(), 3);
        assert_eq!(FspError::security_veto("mrtr required").exit_code(), 4);
        assert_eq!(FspError::not_found("missing track").exit_code(), 1);
        assert!(FspError::bridge_unavailable("timeout").is_retryable());
        assert!(!FspError::validation("bad").is_retryable());
    }
}
