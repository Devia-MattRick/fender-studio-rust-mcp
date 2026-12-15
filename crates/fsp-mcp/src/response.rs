//! Unified MCP tool response formatting (JSON, TOON v1.1), CCR Dual offloading,
//! SEP-1303 dual error channel helpers, MRTR confirmation gating, and forensic audit logging.

use fsp_core::audit::AuditChain;
use fsp_core::ccr::CcrStore;
use fsp_core::error::{ErrorKind, FspError};
use fsp_core::mrtr::MrtrCodec;
use fsp_core::toon;
use rmcp::model::{CallToolResult, ContentBlock};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tracing::warn;

/// Default MRTR subject identifier for local studio sessions.
pub(crate) const LOCAL_MRTR_UID: &str = "local-studio-user";

/// Default MRTR token TTL in seconds (SEP-2322 max 300s).
const DEFAULT_MRTR_TTL_SECS: u64 = 180;

/// Output verbosity and wire representation for tool responses.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ResponseFormat {
    /// Compact JSON payload optimized for low token usage (default).
    #[default]
    Concise,
    /// Full pretty-printed JSON payload with all metadata fields.
    Detailed,
    /// Token-Oriented Object Notation (TOON v1.1) tabular format (~53% fewer tokens on lists).
    Toon,
}

/// Format a successful payload into a [`CallToolResult`], automatically offloading oversized
/// responses (> 1,200 estimated tokens) into the CCR Dual store.
pub(crate) fn format_success(
    ccr: &CcrStore,
    payload: &Value,
    format: Option<ResponseFormat>,
) -> CallToolResult {
    let fmt = format.unwrap_or_default();
    let rendered = match fmt {
        ResponseFormat::Concise => {
            serde_json::to_string(payload).unwrap_or_else(|err| format!(r#"{{"error":"{err}"}}"#))
        }
        ResponseFormat::Detailed => serde_json::to_string_pretty(payload)
            .unwrap_or_else(|err| format!(r#"{{"error":"{err}"}}"#)),
        ResponseFormat::Toon => toon::encode(payload),
    };

    if ccr.should_offload(&rendered) {
        match ccr.store(payload) {
            Ok(entry) => {
                let preview: String = rendered.chars().take(480).collect();
                let pointer = json!({
                    "ccr_offloaded": true,
                    "handle": entry.handle,
                    "bytes": entry.bytes,
                    "estimated_tokens": entry.estimated_tokens,
                    "retrieve_with": {
                        "tool": "inspect_session",
                        "operation": "ccr_retrieve",
                        "handle": entry.handle,
                    },
                    "preview": preview,
                });
                let text = match fmt {
                    ResponseFormat::Toon => toon::encode(&pointer),
                    ResponseFormat::Concise | ResponseFormat::Detailed => {
                        serde_json::to_string(&pointer)
                            .unwrap_or_else(|err| format!(r#"{{"error":"{err}"}}"#))
                    }
                };
                return CallToolResult::success(vec![ContentBlock::text(text)]);
            }
            Err(err) => {
                warn!(error = %err, "failed to offload large response to CCR store; returning inline");
            }
        }
    }

    CallToolResult::success(vec![ContentBlock::text(rendered)])
}

/// Convert any [`FspError`] into a SEP-1303 tool-level error result (`isError: true`).
///
/// Never produces a JSON-RPC protocol error (`Err(McpError)`), ensuring the LLM and user
/// always receive the structured message and actionable remediation hint.
pub(crate) fn format_fsp_error(err: &FspError) -> CallToolResult {
    let kind_str = match err.kind() {
        ErrorKind::Validation => "validation",
        ErrorKind::NotFound => "not_found",
        ErrorKind::BridgeUnavailable => "bridge_unavailable",
        ErrorKind::DawRejected => "daw_rejected",
        ErrorKind::SecurityVeto => "security_veto",
        ErrorKind::Io => "io",
        ErrorKind::Audio => "audio",
        ErrorKind::Internal => "internal",
    };

    let body = json!({
        "ok": false,
        "error_kind": kind_str,
        "retryable": err.is_retryable(),
        "message": err.message(),
        "hint": err.hint(),
    });
    let text = serde_json::to_string(&body).unwrap_or_else(|_| err.to_string());
    CallToolResult::error(vec![ContentBlock::text(text)])
}

/// Convert a plain validation message into a SEP-1303 tool-level error result.
pub(crate) fn validation_error(message: impl Into<String>, hint: Option<&str>) -> CallToolResult {
    let mut err = FspError::validation(message);
    if let Some(h) = hint {
        err = err.with_hint(h);
    }
    format_fsp_error(&err)
}

/// Enforce confirmation / cryptographic MRTR (SEP-2322) gate on destructive operations.
///
/// - If `request_state` is provided, verifies the HMAC-SHA256 signature, TTL, subject, tool,
///   canonical argument hash (`ahash`), and consumes the single-use `nonce`.
/// - Otherwise, if `confirm == Some(true)`, allows the operation (CLI `--confirm` or explicit
///   confirmed tool call).
/// - Otherwise, mints a fresh single-use `request_state` token bound to `(tool, canonical_args)`
///   and returns `Err(CallToolResult::error(...))` instructing the caller to confirm.
pub(crate) fn enforce_destructive_gate(
    mrtr: &MrtrCodec,
    tool: &str,
    canonical_args: &str,
    confirm: Option<bool>,
    request_state: Option<&str>,
) -> Result<(), CallToolResult> {
    if let Some(token) = request_state {
        return mrtr
            .verify_and_consume(token, LOCAL_MRTR_UID, tool, canonical_args)
            .map(|_claims| ())
            .map_err(|err| format_fsp_error(&err));
    }

    if confirm == Some(true) {
        return Ok(());
    }

    let minted = mrtr
        .mint(LOCAL_MRTR_UID, tool, canonical_args, DEFAULT_MRTR_TTL_SECS)
        .map_err(|err| format_fsp_error(&err))?;

    let challenge = json!({
        "ok": false,
        "error_kind": "security_veto",
        "mrtr_required": true,
        "tool": tool,
        "request_state": minted,
        "ttl_seconds": DEFAULT_MRTR_TTL_SECS,
        "message": format!("destructive operation in '{tool}' requires explicit confirmation"),
        "hint": "Re-invoke with the exact same arguments and either request_state=<token> or confirm=true after user approval.",
    });
    let text =
        serde_json::to_string(&challenge).unwrap_or_else(|err| format!(r#"{{"error":"{err}"}}"#));
    Err(CallToolResult::error(vec![ContentBlock::text(text)]))
}

/// Append a mutation record to the SHA-256 forensic hash chain, logging a warning on I/O failure.
pub(crate) fn record_audit(audit: &AuditChain, tool: &str, canonical_args: &str, status: &str) {
    if let Err(err) = audit.append(tool, canonical_args, None, None, status) {
        warn!(tool, error = %err, "failed to append forensic audit record");
    }
}
