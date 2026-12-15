//! CCR Dual Store: offloads large payloads (>1,200 estimated tokens) to disk with SHA-256
//! handles (`ccr://<12-hex>`) under an LRU byte budget (default 200 MB).

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::error::{FspError, Result};

/// Default threshold in estimated tokens (`chars / 4`) above which payloads offload to CCR.
pub const DEFAULT_TOKEN_THRESHOLD: usize = 1_200;

/// Default maximum disk budget for the CCR store (200 MiB).
pub const DEFAULT_MAX_BYTES: u64 = 200 * 1024 * 1024;

/// Metadata for a stored CCR artifact.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CcrEntry {
    pub handle: String,
    pub bytes: u64,
    pub estimated_tokens: usize,
    pub path: PathBuf,
}

/// Persistent LRU store for oversized tool results.
#[derive(Debug, Clone)]
pub struct CcrStore {
    root: PathBuf,
    max_bytes: u64,
    token_threshold: usize,
}

impl CcrStore {
    /// Open or initialize a CCR store at `root`.
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            max_bytes: DEFAULT_MAX_BYTES,
            token_threshold: DEFAULT_TOKEN_THRESHOLD,
        }
    }

    /// Override LRU capacity and token threshold (primarily for tests).
    #[must_use]
    pub fn with_limits(mut self, max_bytes: u64, token_threshold: usize) -> Self {
        self.max_bytes = max_bytes;
        self.token_threshold = token_threshold;
        self
    }

    /// Estimate BPE token count conservatively (`len / 4`).
    pub fn estimate_tokens(text: &str) -> usize {
        text.len().div_ceil(4)
    }

    /// Returns `true` if `text` exceeds the CCR offload threshold.
    pub fn should_offload(&self, text: &str) -> bool {
        Self::estimate_tokens(text) > self.token_threshold
    }

    /// Persist a JSON payload and return its deterministic `ccr://<12-hex>` handle.
    pub fn store(&self, payload: &Value) -> Result<CcrEntry> {
        fs::create_dir_all(&self.root)?;
        let raw = serde_json::to_string_pretty(payload)?;
        let mut hasher = Sha256::new();
        hasher.update(raw.as_bytes());
        let digest = hasher.finalize();
        let short = hex_lower(&digest[..6]);
        let handle = format!("ccr://{short}");
        let file_path = self.root.join(format!("{short}.json"));

        fs::write(&file_path, raw.as_bytes())?;
        self.enforce_lru()?;

        Ok(CcrEntry {
            handle,
            bytes: raw.len() as u64,
            estimated_tokens: Self::estimate_tokens(&raw),
            path: file_path,
        })
    }

    /// Retrieve a previously stored payload by handle (`ccr://<12-hex>` or bare `<12-hex>`).
    pub fn retrieve(&self, handle: &str) -> Result<Value> {
        let short = handle.strip_prefix("ccr://").unwrap_or(handle);
        if short.len() != 12 || !short.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(FspError::validation(format!(
                "invalid ccr handle: {handle}"
            )));
        }
        let file_path = self.root.join(format!("{short}.json"));
        if !file_path.is_file() {
            return Err(FspError::not_found(format!(
                "ccr handle not found: {handle}"
            )));
        }
        let raw = fs::read_to_string(&file_path)?;
        let val: Value = serde_json::from_str(&raw)?;
        Ok(val)
    }

    /// List stored CCR entries sorted newest-first.
    pub fn list(&self) -> Result<Vec<CcrEntry>> {
        if !self.root.is_dir() {
            return Ok(Vec::new());
        }
        let mut items: Vec<(SystemTime, CcrEntry)> = Vec::new();
        for entry in fs::read_dir(&self.root)? {
            let entry = entry?;
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let meta = entry.metadata()?;
            let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            items.push((
                mtime,
                CcrEntry {
                    handle: format!("ccr://{stem}"),
                    bytes: meta.len(),
                    estimated_tokens: (meta.len() as usize).div_ceil(4),
                    path,
                },
            ));
        }
        items.sort_by_key(|a| std::cmp::Reverse(a.0));
        Ok(items.into_iter().map(|(_, e)| e).collect())
    }

    /// Remove all entries from the CCR store and return count removed.
    pub fn prune(&self) -> Result<usize> {
        let entries = self.list()?;
        let mut removed = 0;
        for entry in entries {
            if fs::remove_file(&entry.path).is_ok() {
                removed += 1;
            }
        }
        Ok(removed)
    }

    fn enforce_lru(&self) -> Result<()> {
        let mut entries = self.list()?;
        let mut total: u64 = entries.iter().map(|e| e.bytes).sum();
        while total > self.max_bytes {
            let Some(oldest) = entries.pop() else {
                break;
            };
            if fs::remove_file(&oldest.path).is_ok() {
                total = total.saturating_sub(oldest.bytes);
            }
        }
        Ok(())
    }

    /// Returns the store directory path.
    pub fn root(&self) -> &Path {
        &self.root
    }
}

pub(crate) fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn stores_and_retrieves_payload_by_handle() {
        let dir = tempfile::tempdir().unwrap();
        let store = CcrStore::new(dir.path().to_path_buf()).with_limits(1024 * 1024, 10);
        let payload = json!({"tracks": ["Kick", "Snare", "Bass"]});
        let entry = store.store(&payload).unwrap();
        assert!(entry.handle.starts_with("ccr://"));
        assert_eq!(store.retrieve(&entry.handle).unwrap(), payload);
        assert!(store.retrieve("ccr://../evil").is_err());
    }
}
