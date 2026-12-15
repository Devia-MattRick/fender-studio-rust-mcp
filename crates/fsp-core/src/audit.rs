//! Append-only cryptographic SHA-256 Hash Chain (`forensic_chain.jsonl`) for non-repudiation.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::ccr::hex_lower;
use crate::error::{FspError, Result};

const GENESIS_HASH: &str = "0000000000000000000000000000000000000000000000000000000000000000";

/// Single immutable forensic record linked cryptographically to the previous record.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ForensicRecord {
    pub index: u64,
    pub timestamp_ms: u128,
    pub prev_hash: String,
    pub tool: String,
    pub args_hash: String,
    pub handle: Option<String>,
    pub traceparent: Option<String>,
    pub status: String,
    pub record_hash: String,
}

/// Verification summary returned by `AuditChain::verify_chain`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChainVerification {
    pub valid: bool,
    pub records: usize,
    pub head_hash: String,
    pub broken_at_index: Option<u64>,
}

/// Append-only SHA-256 hash chain logger.
#[derive(Debug, Clone)]
pub struct AuditChain {
    path: PathBuf,
}

impl AuditChain {
    /// Open or create a forensic chain at `path`.
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    /// Returns the chain file path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Append a new record linked to the current chain head.
    pub fn append(
        &self,
        tool: &str,
        args_canonical: &str,
        handle: Option<&str>,
        traceparent: Option<&str>,
        status: &str,
    ) -> Result<ForensicRecord> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }

        let (index, prev_hash) = self.read_head()?;
        let timestamp_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        let args_hash = sha256_hex(args_canonical.as_bytes());
        let handle_owned = handle.map(ToOwned::to_owned);
        let trace_owned = traceparent.map(ToOwned::to_owned);

        let record_hash = compute_record_hash(
            index,
            timestamp_ms,
            &prev_hash,
            tool,
            &args_hash,
            handle_owned.as_deref(),
            trace_owned.as_deref(),
            status,
        );

        let record = ForensicRecord {
            index,
            timestamp_ms,
            prev_hash,
            tool: tool.to_string(),
            args_hash,
            handle: handle_owned,
            traceparent: trace_owned,
            status: status.to_string(),
            record_hash,
        };

        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        let line = serde_json::to_string(&record)?;
        writeln!(file, "{line}")?;
        file.flush()?;
        Ok(record)
    }

    /// Verify every hash link from genesis to head.
    pub fn verify_chain(&self) -> Result<ChainVerification> {
        if !self.path.is_file() {
            return Ok(ChainVerification {
                valid: true,
                records: 0,
                head_hash: GENESIS_HASH.to_string(),
                broken_at_index: None,
            });
        }

        let content = fs::read_to_string(&self.path)?;
        let mut expected_prev = GENESIS_HASH.to_string();
        let mut count = 0usize;

        for (line_idx, line) in content.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let rec: ForensicRecord = serde_json::from_str(line).map_err(|e| {
                FspError::security_veto(format!("corrupt forensic chain at line {line_idx}: {e}"))
            })?;
            let expected_index = count as u64;
            let expected_hash = compute_record_hash(
                rec.index,
                rec.timestamp_ms,
                &rec.prev_hash,
                &rec.tool,
                &rec.args_hash,
                rec.handle.as_deref(),
                rec.traceparent.as_deref(),
                &rec.status,
            );

            if rec.index != expected_index
                || rec.prev_hash != expected_prev
                || rec.record_hash != expected_hash
            {
                return Ok(ChainVerification {
                    valid: false,
                    records: count,
                    head_hash: expected_prev,
                    broken_at_index: Some(expected_index),
                });
            }

            expected_prev = rec.record_hash;
            count += 1;
        }

        Ok(ChainVerification {
            valid: true,
            records: count,
            head_hash: expected_prev,
            broken_at_index: None,
        })
    }

    fn read_head(&self) -> Result<(u64, String)> {
        if !self.path.is_file() {
            return Ok((0, GENESIS_HASH.to_string()));
        }
        let content = fs::read_to_string(&self.path)?;
        let Some(last) = content.lines().rev().find(|l| !l.trim().is_empty()) else {
            return Ok((0, GENESIS_HASH.to_string()));
        };
        let rec: ForensicRecord = serde_json::from_str(last)?;
        Ok((rec.index + 1, rec.record_hash))
    }
}

#[allow(
    clippy::too_many_arguments,
    reason = "canonical 7-field forensic hash formula"
)]
fn compute_record_hash(
    index: u64,
    timestamp_ms: u128,
    prev_hash: &str,
    tool: &str,
    args_hash: &str,
    handle: Option<&str>,
    traceparent: Option<&str>,
    status: &str,
) -> String {
    let material = format!(
        "{index}:{timestamp_ms}:{prev_hash}:{tool}:{args_hash}:{}:{}:{status}",
        handle.unwrap_or("-"),
        traceparent.unwrap_or("-")
    );
    sha256_hex(material.as_bytes())
}

/// Compute lowercase hex SHA-256 digest of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex_lower(&hasher.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_tampering_in_hash_chain() {
        let dir = tempfile::tempdir().unwrap();
        let chain = AuditChain::new(dir.path().join("forensic_chain.jsonl"));
        chain
            .append(
                "mutate_tracks",
                r#"{"op":"add"}"#,
                None,
                Some("00-abc"),
                "ok",
            )
            .unwrap();
        chain
            .append(
                "mutate_mixer",
                r#"{"vol":0.8}"#,
                Some("ccr://1234567890ab"),
                None,
                "ok",
            )
            .unwrap();

        let ok = chain.verify_chain().unwrap();
        assert!(ok.valid);
        assert_eq!(ok.records, 2);

        // Tamper with record 0
        let raw = fs::read_to_string(chain.path()).unwrap();
        let tampered = raw.replacen("mutate_tracks", "tampered_tool", 1);
        fs::write(chain.path(), tampered).unwrap();

        let bad = chain.verify_chain().unwrap();
        assert!(!bad.valid);
        assert_eq!(bad.broken_at_index, Some(0));
    }
}
