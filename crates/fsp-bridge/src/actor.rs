//! Cancel-safe mailbox actor (`mpsc` + `oneshot`), atomic request staging, BOM stripping,
//! and 3-state circuit breaker for Fender Studio Pro 8 / Studio One.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use fsp_core::error::{FspError, Result};
use serde::Deserialize;
use serde_json::Value;
use tokio::fs;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio::time::sleep;
use tokio_util::sync::CancellationToken;
use tracing::{debug, warn};
use uuid::Uuid;

use crate::midi::MidiDoorbell;
use crate::types::{BridgeRequest, BridgeResponse, BridgeStatus};

/// Bounded mailbox actor command queue capacity.
pub const ACTOR_CHANNEL_CAPACITY: usize = 32;

/// Default consecutive bridge transport failures before opening the circuit breaker.
pub const DEFAULT_FAILURE_THRESHOLD: u32 = 5;

/// Default duration the circuit breaker stays open before probing in `HalfOpen`.
pub const DEFAULT_OPEN_DURATION: Duration = Duration::from_secs(15);

/// Poll interval while waiting for `mailbox/response.json`.
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// Interval between optional MIDI doorbell nudges while awaiting a response.
const RENUDGE_INTERVAL: Duration = Duration::from_millis(150);

/// UTF-8 Byte Order Mark written by Studio One's `Host.IO.createTextFile`.
const UTF8_BOM: char = '\u{FEFF}';

/// State of the 3-state bridge circuit breaker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CircuitState {
    /// Requests flow normally; consecutive failures are counted.
    Closed,
    /// Requests fail fast until `open_duration` elapses.
    Open,
    /// Single probe request allowed; success closes, failure re-opens.
    HalfOpen,
}

/// 3-state circuit breaker protecting the bridge against repeated timeout storms.
#[derive(Debug, Clone)]
pub struct CircuitBreaker {
    state: CircuitState,
    consecutive_failures: u32,
    failure_threshold: u32,
    open_duration: Duration,
    opened_at: Option<Instant>,
}

impl Default for CircuitBreaker {
    fn default() -> Self {
        Self::new(DEFAULT_FAILURE_THRESHOLD, DEFAULT_OPEN_DURATION)
    }
}

impl CircuitBreaker {
    /// Create a circuit breaker with custom threshold and open cooldown.
    pub fn new(failure_threshold: u32, open_duration: Duration) -> Self {
        Self {
            state: CircuitState::Closed,
            consecutive_failures: 0,
            failure_threshold: failure_threshold.max(1),
            open_duration,
            opened_at: None,
        }
    }

    /// Returns the current circuit state (without mutating timers).
    pub fn state(&self) -> CircuitState {
        self.state
    }

    /// Returns the consecutive failure count.
    pub fn consecutive_failures(&self) -> u32 {
        self.consecutive_failures
    }

    /// Check whether a request is permitted right now, transitioning `Open -> HalfOpen`
    /// once `open_duration` has elapsed.
    pub fn allow_request(&mut self) -> bool {
        match self.state {
            CircuitState::Closed | CircuitState::HalfOpen => true,
            CircuitState::Open => {
                if let Some(opened_at) = self.opened_at
                    && opened_at.elapsed() >= self.open_duration
                {
                    self.state = CircuitState::HalfOpen;
                    return true;
                }
                false
            }
        }
    }

    /// Record a successful bridge round-trip, resetting the breaker to `Closed`.
    pub fn record_success(&mut self) {
        self.state = CircuitState::Closed;
        self.consecutive_failures = 0;
        self.opened_at = None;
    }

    /// Record a transport/timeout failure, opening the breaker once the threshold is reached.
    pub fn record_failure(&mut self) {
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        if self.state == CircuitState::HalfOpen
            || self.consecutive_failures >= self.failure_threshold
        {
            self.state = CircuitState::Open;
            self.opened_at = Some(Instant::now());
        }
    }
}

#[derive(Debug)]
enum ActorCommand {
    Call {
        op: String,
        args: Value,
        timeout: Duration,
        reply: oneshot::Sender<Result<Value>>,
    },
    Status {
        reply: oneshot::Sender<BridgeStatus>,
    },
    CircuitState {
        reply: oneshot::Sender<CircuitState>,
    },
}

/// Cloneable, cancel-safe handle for communicating with [`BridgeActor`].
#[derive(Debug, Clone)]
pub struct BridgeHandle {
    tx: mpsc::Sender<ActorCommand>,
}

impl BridgeHandle {
    /// Invoke a SpiderMonkey bridge operation with a bounded timeout.
    ///
    /// Uses two-phase `reserve().await?.send()` so dropping the future before enqueueing
    /// never loses a command.
    pub async fn call(
        &self,
        op: impl Into<String>,
        args: Value,
        timeout: Duration,
    ) -> Result<Value> {
        let permit = self.tx.reserve().await.map_err(|err| {
            FspError::bridge_unavailable(format!("bridge actor channel closed: {err}"))
                .with_hint("restart the bridge actor or fsp server")
        })?;

        let (op, args) = crate::protocol::normalize_request(&op.into(), &args);
        let (reply_tx, reply_rx) = oneshot::channel();
        permit.send(ActorCommand::Call {
            op,
            args,
            timeout,
            reply: reply_tx,
        });

        reply_rx.await.map_err(|err| {
            FspError::bridge_unavailable(format!("bridge actor dropped reply: {err}"))
                .with_hint("bridge actor shut down while processing the request")
        })?
    }

    /// Read the current `status.json` snapshot via the bridge actor.
    pub async fn status(&self) -> Result<BridgeStatus> {
        let permit = self.tx.reserve().await.map_err(|err| {
            FspError::bridge_unavailable(format!("bridge actor channel closed: {err}"))
        })?;
        let (reply_tx, reply_rx) = oneshot::channel();
        permit.send(ActorCommand::Status { reply: reply_tx });

        reply_rx.await.map_err(|err| {
            FspError::bridge_unavailable(format!("bridge actor dropped status reply: {err}"))
        })
    }

    /// Inspect the actor's current [`CircuitState`].
    pub async fn circuit_state(&self) -> Result<CircuitState> {
        let permit = self.tx.reserve().await.map_err(|err| {
            FspError::bridge_unavailable(format!("bridge actor channel closed: {err}"))
        })?;
        let (reply_tx, reply_rx) = oneshot::channel();
        permit.send(ActorCommand::CircuitState { reply: reply_tx });

        reply_rx.await.map_err(|err| {
            FspError::bridge_unavailable(format!("bridge actor dropped circuit state reply: {err}"))
        })
    }
}

/// Single-writer actor owning the filesystem mailbox, optional MIDI doorbell, and circuit breaker.
#[derive(Debug)]
pub struct BridgeActor {
    mailbox_dir: PathBuf,
    rx: mpsc::Receiver<ActorCommand>,
    cancel: CancellationToken,
    doorbell: Option<MidiDoorbell>,
    breaker: CircuitBreaker,
}

impl BridgeActor {
    /// Spawn a [`BridgeActor`] with default circuit breaker settings (5 failures / 15s open).
    pub fn spawn(
        mailbox_dir: PathBuf,
        midi_port: Option<&str>,
        cancel: CancellationToken,
    ) -> (BridgeHandle, JoinHandle<()>) {
        Self::spawn_with_breaker(mailbox_dir, midi_port, cancel, CircuitBreaker::default())
    }

    /// Spawn a [`BridgeActor`] with a custom [`CircuitBreaker`] configuration.
    pub fn spawn_with_breaker(
        mailbox_dir: PathBuf,
        midi_port: Option<&str>,
        cancel: CancellationToken,
        breaker: CircuitBreaker,
    ) -> (BridgeHandle, JoinHandle<()>) {
        let (tx, rx) = mpsc::channel(ACTOR_CHANNEL_CAPACITY);
        let doorbell = MidiDoorbell::try_connect(midi_port);
        let actor = Self {
            mailbox_dir,
            rx,
            cancel,
            doorbell,
            breaker,
        };
        let join = tokio::spawn(actor.run());
        (BridgeHandle { tx }, join)
    }

    async fn run(mut self) {
        loop {
            tokio::select! {
                biased;
                () = self.cancel.cancelled() => {
                    debug!("bridge actor received cancellation; shutting down cleanly");
                    break;
                }
                maybe_cmd = self.rx.recv() => {
                    let Some(cmd) = maybe_cmd else {
                        debug!("bridge actor command channel closed; exiting");
                        break;
                    };
                    match cmd {
                        ActorCommand::Call { op, args, timeout, reply } => {
                            let outcome = self.execute_call(&op, args, timeout, &reply).await;
                            let _ = reply.send(outcome);
                        }
                        ActorCommand::Status { reply } => {
                            let status = read_bridge_status_async(&self.mailbox_dir).await;
                            let _ = reply.send(status);
                        }
                        ActorCommand::CircuitState { reply } => {
                            let _ = reply.send(self.breaker.state());
                        }
                    }
                }
            }
        }
    }

    async fn execute_call(
        &mut self,
        op: &str,
        args: Value,
        timeout: Duration,
        reply: &oneshot::Sender<Result<Value>>,
    ) -> Result<Value> {
        if !self.breaker.allow_request() {
            return Err(
                FspError::bridge_unavailable("bridge circuit breaker is open").with_hint(
                    "wait for cooldown or verify Fender Studio Pro is running with MCP Bridge enabled",
                ),
            );
        }

        let current_status = read_bridge_status_async(&self.mailbox_dir).await;
        if current_status.closed {
            self.breaker.record_failure();
            return Err(FspError::bridge_unavailable(
                "studio pro closed the bridge (song or application closed)",
            )
            .with_hint("open a song in Fender Studio Pro and retry"));
        }

        let req_id = stage_request(&self.mailbox_dir, op, args).await?;
        let resp_path = self.mailbox_dir.join("response.json");
        let deadline = Instant::now() + timeout;
        let mut last_nudge: Option<Instant> = None;

        loop {
            if reply.is_closed() {
                debug!(op, id = %req_id, "caller cancelled before bridge response arrived");
                return Err(FspError::bridge_unavailable("bridge request cancelled"));
            }

            if let Some(doorbell) = self.doorbell.as_mut() {
                let should_nudge = last_nudge.is_none_or(|prev| prev.elapsed() >= RENUDGE_INTERVAL);
                if should_nudge {
                    let _ = doorbell.nudge();
                    last_nudge = Some(Instant::now());
                }
            }

            if let Some(resp) = read_response_async(&resp_path).await
                && resp.id == req_id
            {
                // The bridge answered, so transport connectivity is healthy.
                self.breaker.record_success();
                if resp.ok {
                    return Ok(resp.result.unwrap_or(Value::Null));
                }
                let msg = resp
                    .error
                    .unwrap_or_else(|| format!("studio pro rejected operation '{op}'"));
                return Err(FspError::daw_rejected(msg));
            }

            if Instant::now() >= deadline {
                self.breaker.record_failure();
                warn!(
                    op,
                    timeout_ms = timeout.as_millis(),
                    failures = self.breaker.consecutive_failures(),
                    state = ?self.breaker.state(),
                    "bridge request timed out"
                );
                return Err(FspError::bridge_unavailable(format!(
                    "studio pro did not answer '{op}' within {}ms",
                    timeout.as_millis()
                ))
                .with_hint(
                    "verify Fender Studio Pro is running with a song open and MCP Bridge enabled",
                ));
            }

            let remaining = deadline.saturating_duration_since(Instant::now());
            let step = POLL_INTERVAL.min(remaining);
            tokio::select! {
                biased;
                () = self.cancel.cancelled() => {
                    return Err(FspError::bridge_unavailable("bridge actor cancelled while awaiting response"));
                }
                () = sleep(step) => {}
            }
        }
    }
}

async fn stage_request(mailbox_dir: &Path, op: &str, args: Value) -> Result<String> {
    fs::create_dir_all(mailbox_dir).await.map_err(|err| {
        FspError::io(
            format!(
                "failed to create mailbox directory {}",
                mailbox_dir.display()
            ),
            err,
        )
    })?;

    let req_id = Uuid::new_v4().to_string();
    let req = BridgeRequest {
        id: req_id.clone(),
        op: op.to_string(),
        args,
    };
    let mut payload = serde_json::to_string(&req)?;
    payload.push('\n');

    let tmp_path = mailbox_dir.join(format!("request.{req_id}.tmp"));
    let req_path = mailbox_dir.join("request.json");

    fs::write(&tmp_path, payload.as_bytes())
        .await
        .map_err(|err| {
            FspError::io(
                format!("failed to write staged request {}", tmp_path.display()),
                err,
            )
        })?;

    let mut last_err = None;
    for delay_ms in [0_u64, 15, 30, 60, 120] {
        if delay_ms > 0 {
            sleep(Duration::from_millis(delay_ms)).await;
        }
        match fs::rename(&tmp_path, &req_path).await {
            Ok(()) => {
                last_err = None;
                break;
            }
            Err(err) => {
                let retryable = err.kind() == std::io::ErrorKind::PermissionDenied
                    || matches!(err.raw_os_error(), Some(5 | 32));
                last_err = Some(err);
                if !retryable {
                    break;
                }
            }
        }
    }
    if let Some(err) = last_err {
        let _ = fs::remove_file(&tmp_path).await;
        return Err(FspError::io(
            format!(
                "failed to atomically rename {} to {}",
                tmp_path.display(),
                req_path.display()
            ),
            err,
        ));
    }

    Ok(req_id)
}

/// Strip a leading UTF-8 BOM (`\u{FEFF}`) written by Studio One's `createTextFile`.
pub fn strip_utf8_bom(input: &str) -> &str {
    input.strip_prefix(UTF8_BOM).unwrap_or(input)
}

#[derive(Debug, Deserialize)]
struct RawStatusFile {
    #[serde(default)]
    closed: bool,
    #[serde(default)]
    protocol: Option<u32>,
    #[serde(default)]
    session: Option<String>,
    #[serde(default, rename = "startedAt")]
    started_at: Option<u64>,
    #[serde(default)]
    heartbeat: Option<u64>,
    #[serde(default, rename = "allowEval")]
    allow_eval: bool,
    #[serde(default)]
    clocks: HashMap<String, u64>,
}

/// Parse `mailbox/status.json` synchronously (used by `run_doctor` and diagnostics).
pub fn read_bridge_status(mailbox_dir: &Path) -> BridgeStatus {
    let status_path = mailbox_dir.join("status.json");
    match std::fs::read_to_string(&status_path) {
        Ok(raw) => parse_status_text(&raw),
        Err(err) => BridgeStatus {
            loaded: false,
            closed: false,
            protocol: None,
            session: None,
            started_at: None,
            heartbeat: None,
            allow_eval: false,
            clocks: HashMap::new(),
            reason: Some(format!(
                "status.json unavailable ({err}) — add MCP Bridge in Studio Pro External Devices"
            )),
        },
    }
}

async fn read_bridge_status_async(mailbox_dir: &Path) -> BridgeStatus {
    let status_path = mailbox_dir.join("status.json");
    match fs::read_to_string(&status_path).await {
        Ok(raw) => parse_status_text(&raw),
        Err(err) => BridgeStatus {
            loaded: false,
            closed: false,
            protocol: None,
            session: None,
            started_at: None,
            heartbeat: None,
            allow_eval: false,
            clocks: HashMap::new(),
            reason: Some(format!(
                "status.json unavailable ({err}) — add MCP Bridge in Studio Pro External Devices"
            )),
        },
    }
}

fn parse_status_text(raw: &str) -> BridgeStatus {
    let clean = strip_utf8_bom(raw).trim();
    match serde_json::from_str::<RawStatusFile>(clean) {
        Ok(parsed) => {
            let loaded = !parsed.closed;
            let reason = if parsed.closed {
                Some("Studio Pro closed the bridge (song or app closed).".to_string())
            } else {
                None
            };
            BridgeStatus {
                loaded,
                closed: parsed.closed,
                protocol: parsed.protocol,
                session: parsed.session,
                started_at: parsed.started_at,
                heartbeat: parsed.heartbeat,
                allow_eval: parsed.allow_eval,
                clocks: parsed.clocks,
                reason,
            }
        }
        Err(err) => BridgeStatus {
            loaded: false,
            closed: false,
            protocol: None,
            session: None,
            started_at: None,
            heartbeat: None,
            allow_eval: false,
            clocks: HashMap::new(),
            reason: Some(format!("invalid status.json: {err}")),
        },
    }
}

async fn read_response_async(path: &Path) -> Option<BridgeResponse> {
    let raw = fs::read_to_string(path).await.ok()?;
    let clean = strip_utf8_bom(&raw).trim();
    if clean.is_empty() {
        return None;
    }
    serde_json::from_str::<BridgeResponse>(clean).ok()
}

#[cfg(test)]
mod tests {
    use fsp_core::error::ErrorKind;
    use serde_json::json;
    use tempfile::tempdir;

    use super::*;

    #[tokio::test]
    async fn actor_round_trip_strips_utf8_bom_and_returns_result() {
        let dir = tempdir().unwrap();
        let mailbox = dir.path().to_path_buf();
        let cancel = CancellationToken::new();

        // Write a BOM-prefixed status.json to simulate Studio Pro 8.
        let status_payload = format!(
            "{UTF8_BOM}{}",
            json!({
                "protocol": 1,
                "session": "sess-1",
                "startedAt": 1000,
                "heartbeat": 2000,
                "allowEval": false,
                "clocks": { "timer": 12 }
            })
        );
        std::fs::write(mailbox.join("status.json"), status_payload).unwrap();

        let (handle, join) =
            BridgeActor::spawn(mailbox.clone(), Some("__nonexistent__"), cancel.clone());

        let status = handle.status().await.unwrap();
        assert!(status.loaded);
        assert_eq!(status.session.as_deref(), Some("sess-1"));
        assert_eq!(status.clocks.get("timer"), Some(&12));

        // Spawn mock SpiderMonkey responder writing BOM-prefixed response.json.
        let responder_dir = mailbox.clone();
        let responder = tokio::spawn(async move {
            let req_path = responder_dir.join("request.json");
            for _ in 0..100 {
                if let Ok(text) = fs::read_to_string(&req_path).await
                    && let Ok(req) = serde_json::from_str::<BridgeRequest>(text.trim())
                {
                    let resp = BridgeResponse {
                        id: req.id,
                        session: Some("sess-1".to_string()),
                        ok: true,
                        result: Some(json!({ "pong": true, "echo": req.args })),
                        error: None,
                        ms: Some(3),
                    };
                    let bom_json = format!("{UTF8_BOM}{}\n", serde_json::to_string(&resp).unwrap());
                    fs::write(responder_dir.join("response.json"), bom_json)
                        .await
                        .unwrap();
                    break;
                }
                sleep(Duration::from_millis(10)).await;
            }
        });

        let result = handle
            .call("ping", json!({ "v": 1 }), Duration::from_secs(2))
            .await
            .unwrap();
        assert_eq!(result["pong"], json!(true));
        assert_eq!(result["echo"]["v"], json!(1));
        assert_eq!(handle.circuit_state().await.unwrap(), CircuitState::Closed);

        responder.await.unwrap();
        cancel.cancel();
        join.await.unwrap();
    }

    #[tokio::test]
    async fn actor_maps_daw_error_without_tripping_circuit_breaker() {
        let dir = tempdir().unwrap();
        let mailbox = dir.path().to_path_buf();
        let cancel = CancellationToken::new();
        let (handle, join) = BridgeActor::spawn_with_breaker(
            mailbox.clone(),
            Some("__none__"),
            cancel.clone(),
            CircuitBreaker::new(2, Duration::from_secs(10)),
        );

        let responder_dir = mailbox.clone();
        let responder = tokio::spawn(async move {
            let req_path = responder_dir.join("request.json");
            for _ in 0..100 {
                if let Ok(text) = fs::read_to_string(&req_path).await
                    && let Ok(req) = serde_json::from_str::<BridgeRequest>(text.trim())
                {
                    let resp = BridgeResponse {
                        id: req.id,
                        session: Some("sess-1".to_string()),
                        ok: false,
                        result: None,
                        error: Some("track not found".to_string()),
                        ms: Some(1),
                    };
                    let bom_json = format!("{UTF8_BOM}{}\n", serde_json::to_string(&resp).unwrap());
                    fs::write(responder_dir.join("response.json"), bom_json)
                        .await
                        .unwrap();
                    break;
                }
                sleep(Duration::from_millis(10)).await;
            }
        });

        let err = handle
            .call(
                "selectTrack",
                json!({ "name": "Missing" }),
                Duration::from_secs(2),
            )
            .await
            .unwrap_err();
        assert_eq!(err.kind(), ErrorKind::DawRejected);
        assert!(err.message().contains("track not found"));
        assert_eq!(handle.circuit_state().await.unwrap(), CircuitState::Closed);

        responder.await.unwrap();
        cancel.cancel();
        join.await.unwrap();
    }

    #[tokio::test]
    async fn circuit_breaker_opens_after_five_failures_and_recovers_after_cooldown() {
        let dir = tempdir().unwrap();
        let mailbox = dir.path().to_path_buf();
        let cancel = CancellationToken::new();
        let breaker = CircuitBreaker::new(5, Duration::from_millis(80));
        let (handle, join) = BridgeActor::spawn_with_breaker(
            mailbox.clone(),
            Some("__none__"),
            cancel.clone(),
            breaker,
        );

        // 5 consecutive timeouts open the circuit.
        for _ in 0..5 {
            let err = handle
                .call("ping", json!({}), Duration::from_millis(25))
                .await
                .unwrap_err();
            assert_eq!(err.kind(), ErrorKind::BridgeUnavailable);
        }
        assert_eq!(handle.circuit_state().await.unwrap(), CircuitState::Open);

        // 6th call fails fast while Open.
        let fast_err = handle
            .call("ping", json!({}), Duration::from_secs(1))
            .await
            .unwrap_err();
        assert_eq!(fast_err.kind(), ErrorKind::BridgeUnavailable);
        assert!(fast_err.message().contains("circuit breaker is open"));

        // Wait for cooldown -> HalfOpen probe succeeds -> Closed.
        sleep(Duration::from_millis(100)).await;

        let stale_id = fs::read_to_string(mailbox.join("request.json"))
            .await
            .ok()
            .and_then(|t| serde_json::from_str::<BridgeRequest>(t.trim()).ok())
            .map(|r| r.id)
            .unwrap_or_default();

        let responder_dir = mailbox.clone();
        let responder = tokio::spawn(async move {
            let req_path = responder_dir.join("request.json");
            for _ in 0..100 {
                if let Ok(text) = fs::read_to_string(&req_path).await
                    && let Ok(req) = serde_json::from_str::<BridgeRequest>(text.trim())
                    && req.id != stale_id
                {
                    let resp = BridgeResponse {
                        id: req.id,
                        session: Some("sess-2".to_string()),
                        ok: true,
                        result: Some(json!({ "pong": true })),
                        error: None,
                        ms: Some(1),
                    };
                    let payload = format!("{}\n", serde_json::to_string(&resp).unwrap());
                    fs::write(responder_dir.join("response.json"), payload)
                        .await
                        .unwrap();
                    break;
                }
                sleep(Duration::from_millis(10)).await;
            }
        });

        let ok = handle
            .call("ping", json!({}), Duration::from_secs(2))
            .await
            .unwrap();
        assert_eq!(ok["pong"], json!(true));
        assert_eq!(handle.circuit_state().await.unwrap(), CircuitState::Closed);

        responder.await.unwrap();
        cancel.cancel();
        join.await.unwrap();
    }
}
