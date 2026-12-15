//! Cryptographic MRTR (Multi Round-Trip Requests, SEP-2322) HMAC-SHA256 confirmation tokens
//! and operation impact policies.

use std::collections::HashSet;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use uuid::Uuid;

use crate::audit::sha256_hex;
use crate::ccr::hex_lower;
use crate::error::{FspError, Result};

type HmacSha256 = Hmac<Sha256>;

/// Maximum allowed TTL for MRTR confirmation tokens (5 minutes per SEP-2322).
pub const MAX_MRTR_TTL_SECS: u64 = 300;

/// Operation impact tier governing approval gates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImpactLevel {
    /// Pure read — always allowed without confirmation.
    ReadOnly,
    /// Reversible 1-step undo mutation — allowed with read-after-write verification.
    Reversible,
    /// Destructive, audible real-time write, or process-level action — requires MRTR / `--confirm`.
    Destructive,
}

/// Signed payload carried inside an opaque `requestState` token.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MrtrClaims {
    pub uid: String,
    pub tool: String,
    pub ahash: String,
    pub nonce: String,
    pub exp: u64,
}

/// Stateful HMAC-SHA256 codec enforcing anti-tampering (`ahash`), TTL, and single-use `nonce`.
#[derive(Debug)]
pub struct MrtrCodec {
    secret: Vec<u8>,
    consumed_nonces: Mutex<HashSet<String>>,
}

impl MrtrCodec {
    /// Initialize a codec with a server-only HMAC key (generates ephemeral random key if empty).
    pub fn new(secret: Vec<u8>) -> Self {
        let key = if secret.is_empty() {
            format!("{}{}", Uuid::new_v4(), Uuid::new_v4()).into_bytes()
        } else {
            secret
        };
        Self {
            secret: key,
            consumed_nonces: Mutex::new(HashSet::new()),
        }
    }

    /// Mint an opaque `requestState` token bound to `(uid, tool, canonical_args)` with TTL <= 300s.
    pub fn mint(
        &self,
        uid: &str,
        tool: &str,
        canonical_args: &str,
        ttl_secs: u64,
    ) -> Result<String> {
        let clamped_ttl = ttl_secs.clamp(1, MAX_MRTR_TTL_SECS);
        let now = unix_now_secs();
        let claims = MrtrClaims {
            uid: uid.to_string(),
            tool: tool.to_string(),
            ahash: sha256_hex(canonical_args.as_bytes()),
            nonce: Uuid::new_v4().to_string(),
            exp: now + clamped_ttl,
        };
        let payload = serde_json::to_string(&claims)?;
        let payload_hex = hex_lower(payload.as_bytes());
        let sig_hex = self.sign_hex(&payload_hex)?;
        Ok(format!("{payload_hex}.{sig_hex}"))
    }

    /// Verify signature, TTL, subject (`uid`), `tool`, `ahash`, and consume `nonce` atomically.
    pub fn verify_and_consume(
        &self,
        token: &str,
        uid: &str,
        tool: &str,
        canonical_args: &str,
    ) -> Result<MrtrClaims> {
        let (payload_hex, sig_hex) = token
            .split_once('.')
            .ok_or_else(|| FspError::security_veto("malformed mrtr requestState token"))?;

        let expected_sig = self.sign_hex(payload_hex)?;
        if !constant_time_eq(sig_hex.as_bytes(), expected_sig.as_bytes()) {
            return Err(FspError::security_veto("invalid mrtr hmac signature"));
        }

        let payload_bytes = decode_hex(payload_hex)?;
        let claims: MrtrClaims = serde_json::from_slice(&payload_bytes)
            .map_err(|err| FspError::security_veto("corrupt mrtr claims").with_source(err))?;

        if unix_now_secs() > claims.exp {
            return Err(FspError::security_veto("mrtr requestState token expired"));
        }
        if claims.uid != uid || claims.tool != tool {
            return Err(FspError::security_veto(
                "mrtr subject or tool mismatch (user misbinding rejected)",
            ));
        }
        let actual_ahash = sha256_hex(canonical_args.as_bytes());
        if claims.ahash != actual_ahash {
            return Err(FspError::security_veto(
                "mrtr parameter tampering detected (ahash mismatch)",
            ));
        }

        let mut guard = self
            .consumed_nonces
            .lock()
            .map_err(|_poison| FspError::internal("mrtr nonce store poisoned"))?;
        if !guard.insert(claims.nonce.clone()) {
            return Err(FspError::security_veto(
                "mrtr replay attack detected (nonce already consumed)",
            ));
        }
        Ok(claims)
    }

    fn sign_hex(&self, data: &str) -> Result<String> {
        let mut mac = HmacSha256::new_from_slice(&self.secret)
            .map_err(|_key_err| FspError::internal("hmac key initialization failed"))?;
        mac.update(data.as_bytes());
        Ok(hex_lower(&mac.finalize().into_bytes()))
    }
}

fn unix_now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn decode_hex(s: &str) -> Result<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return Err(FspError::security_veto("odd-length hex in mrtr token"));
    }
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    let (chunks, _) = bytes.as_chunks::<2>();
    for chunk in chunks {
        let hi = from_hex_digit(chunk[0])?;
        let lo = from_hex_digit(chunk[1])?;
        out.push((hi << 4) | lo);
    }
    Ok(out)
}

fn from_hex_digit(b: u8) -> Result<u8> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        b'A'..=b'F' => Ok(b - b'A' + 10),
        _ => Err(FspError::security_veto("invalid hex digit in mrtr token")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_hmac_antitampering_and_single_use_replay() {
        let codec = MrtrCodec::new(b"test-secret-key-2026".to_vec());
        let args = r#"{"track":"Lead Vox","operation":"remove"}"#;
        let token = codec
            .mint("local-user", "mutate_tracks", args, 120)
            .unwrap();

        // Tampered args must fail
        let tampered = r#"{"track":"Master","operation":"remove"}"#;
        assert!(
            codec
                .verify_and_consume(&token, "local-user", "mutate_tracks", tampered)
                .is_err()
        );

        // Valid first consumption succeeds
        let claims = codec
            .verify_and_consume(&token, "local-user", "mutate_tracks", args)
            .unwrap();
        assert_eq!(claims.tool, "mutate_tracks");

        // Replay must fail
        assert!(
            codec
                .verify_and_consume(&token, "local-user", "mutate_tracks", args)
                .is_err()
        );
    }
}
