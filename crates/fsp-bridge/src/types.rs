//! Canonical data types for the SpiderMonkey bridge protocol, installer, and doctor.

use std::collections::HashMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Request written atomically to `mailbox/request.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BridgeRequest {
    /// Unique correlation identifier (UUID v4).
    pub id: String,
    /// Operation name dispatched by `BridgeCore.js`.
    pub op: String,
    /// JSON arguments object for the operation.
    pub args: Value,
}

/// Response written by SpiderMonkey to `mailbox/response.json` (may carry a UTF-8 BOM).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BridgeResponse {
    /// Correlation identifier matching [`BridgeRequest::id`].
    pub id: String,
    /// Bridge session identifier.
    #[serde(default)]
    pub session: Option<String>,
    /// Whether the DAW operation succeeded.
    pub ok: bool,
    /// Successful operation payload when `ok` is `true`.
    #[serde(default)]
    pub result: Option<Value>,
    /// Error message when `ok` is `false`.
    #[serde(default)]
    pub error: Option<String>,
    /// Execution duration inside SpiderMonkey in milliseconds.
    #[serde(default)]
    pub ms: Option<u64>,
}

/// Status reported by `mailbox/status.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BridgeStatus {
    /// Whether the bridge script is loaded and open in Studio Pro / Studio One.
    pub loaded: bool,
    /// Whether the bridge explicitly closed on song/app shutdown.
    #[serde(default)]
    pub closed: bool,
    /// Bridge protocol version reported by `BridgeCore.js`.
    #[serde(default)]
    pub protocol: Option<u32>,
    /// Active SpiderMonkey session identifier.
    #[serde(default)]
    pub session: Option<String>,
    /// Epoch milliseconds when the bridge started.
    #[serde(default, rename = "startedAt")]
    pub started_at: Option<u64>,
    /// Epoch milliseconds of the last heartbeat.
    #[serde(default)]
    pub heartbeat: Option<u64>,
    /// Whether `live_eval` is enabled in `BridgeConfig.js`.
    #[serde(default, rename = "allowEval")]
    pub allow_eval: bool,
    /// Tick counts per clock source (e.g. `"timer"`, `"midi"`).
    #[serde(default)]
    pub clocks: HashMap<String, u64>,
    /// Human-readable reason when `loaded` is `false`.
    #[serde(default)]
    pub reason: Option<String>,
}

/// Severity outcome of an individual doctor check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CheckStatus {
    Pass,
    Warn,
    Fail,
    Info,
}

/// Single diagnostic check entry produced by `run_doctor`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CheckResult {
    /// Short name of the check.
    pub name: String,
    /// Pass / Warn / Fail / Info status.
    pub status: CheckStatus,
    /// Observed detail string.
    pub detail: String,
    /// Optional actionable remediation instruction.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fix: Option<String>,
}

impl CheckResult {
    /// Construct a passing check result.
    pub fn pass(name: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            status: CheckStatus::Pass,
            detail: detail.into(),
            fix: None,
        }
    }

    /// Construct a warning check result with an optional fix hint.
    pub fn warn(
        name: impl Into<String>,
        detail: impl Into<String>,
        fix: Option<impl Into<String>>,
    ) -> Self {
        Self {
            name: name.into(),
            status: CheckStatus::Warn,
            detail: detail.into(),
            fix: fix.map(Into::into),
        }
    }

    /// Construct a failing check result with an optional fix hint.
    pub fn fail(
        name: impl Into<String>,
        detail: impl Into<String>,
        fix: Option<impl Into<String>>,
    ) -> Self {
        Self {
            name: name.into(),
            status: CheckStatus::Fail,
            detail: detail.into(),
            fix: fix.map(Into::into),
        }
    }

    /// Construct an informational check result.
    pub fn info(name: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            status: CheckStatus::Info,
            detail: detail.into(),
            fix: None,
        }
    }
}

/// Aggregated diagnostic report from `run_doctor`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DoctorReport {
    /// `true` when zero checks have [`CheckStatus::Fail`].
    pub ok: bool,
    /// Embedded 12-char SHA-256 build hash of the bridge scripts.
    pub build_hash: String,
    /// Ordered list of diagnostic checks.
    pub checks: Vec<CheckResult>,
}

/// Summary returned by `install_bridge`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct InstallResult {
    /// Whether installation ran in dry-run mode without mutating disk.
    pub dry_run: bool,
    /// 12-char SHA-256 hash of the embedded bridge assets.
    pub build_hash: String,
    /// Target `User Devices/studio-one-mcp` directory.
    pub device_dir: PathBuf,
    /// Target `Extensions/studio-one-mcp.edittasks` directory.
    pub edit_tasks_dir: PathBuf,
    /// Path to `scripts/studio-one-mcp.package`.
    pub package_path: PathBuf,
    /// Mailbox directory configured in `BridgeConfig.js` and `McpEditConfig.js`.
    pub mailbox_dir: PathBuf,
    /// Whether `allowEval` was enabled in generated configs.
    pub allow_eval: bool,
    /// Paths written (or planned to be written when `dry_run` is `true`).
    pub files_written: Vec<PathBuf>,
}
