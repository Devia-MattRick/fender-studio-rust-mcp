//! Core MCP server state (`FspMcpServer`) and `rmcp 3.14.0` `ServerHandler` implementation.

use std::borrow::Cow;
use std::sync::Arc;
use std::time::Duration;

use fsp_bridge::actor::{BridgeActor, BridgeHandle};
use fsp_bridge::settle::settle_for_op;
use fsp_core::audit::AuditChain;
use fsp_core::ccr::CcrStore;
use fsp_core::error::Result as FspResult;
use fsp_core::mrtr::MrtrCodec;
use fsp_core::paths::FspPaths;
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::tool::ToolCallContext;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation,
    ProtocolVersion, ServerCapabilities, ServerConfig, Tool,
};
use rmcp::service::RequestContext;
use rmcp::{ErrorData as McpError, RoleServer, ServerHandler, tool_handler};
use serde_json::Value;
use tokio::time::sleep;
use tokio_util::sync::CancellationToken;

use crate::response::{
    ResponseFormat, enforce_destructive_gate, format_fsp_error, format_success, record_audit,
};

/// Default timeout for live SpiderMonkey bridge RPC calls.
pub(crate) const DEFAULT_BRIDGE_TIMEOUT: Duration = Duration::from_secs(10);

/// Extended timeout for slow operations (bounces, plugin loading, song reload).
pub(crate) const SLOW_BRIDGE_TIMEOUT: Duration = Duration::from_secs(30);

/// Supported MCP protocol versions advertised in `initialize`, `discover`, and `/.well-known/mcp`.
pub(crate) const SUPPORTED_PROTOCOL_VERSIONS: &[ProtocolVersion] =
    &[ProtocolVersion::V_2026_07_28, ProtocolVersion::V_2025_11_25];

/// Configuration passed by `fsp-cli` (or tests) to initialize [`FspMcpServer`].
#[derive(Debug, Clone)]
pub struct McpServerConfig {
    /// Discovered Studio Pro / Studio One profile, song, mailbox, CCR, and audit paths.
    pub paths: FspPaths,
    /// Whether `live_eval` is permitted (strictly `false` by default).
    pub allow_eval: bool,
    /// Server-only HMAC-SHA256 secret for MRTR confirmation tokens (ephemeral if empty).
    pub mrtr_secret: Vec<u8>,
}

/// Shared interior state owned by [`FspMcpServer`].
#[derive(Debug)]
pub(crate) struct ServerState {
    pub(crate) paths: FspPaths,
    pub(crate) bridge: BridgeHandle,
    pub(crate) ccr: CcrStore,
    pub(crate) audit: AuditChain,
    pub(crate) mrtr: MrtrCodec,
    pub(crate) allow_eval: bool,
    pub(crate) cancel: CancellationToken,
}

/// Curated 20-tool MCP Server for Fender Studio Pro 8 / Studio One (`rmcp 3.14.0`).
#[derive(Debug, Clone)]
pub struct FspMcpServer {
    pub(crate) state: Arc<ServerState>,
    tool_router: ToolRouter<Self>,
}

impl FspMcpServer {
    /// Construct a new [`FspMcpServer`], spawning the single-writer [`BridgeActor`].
    pub fn new(config: McpServerConfig) -> Self {
        let cancel = CancellationToken::new();
        let (bridge, _join) =
            BridgeActor::spawn(config.paths.mailbox_dir.clone(), None, cancel.clone());
        Self::with_bridge(config, bridge, cancel)
    }

    /// Construct a server wired to an externally managed [`BridgeHandle`] and [`CancellationToken`].
    pub fn with_bridge(
        config: McpServerConfig,
        bridge: BridgeHandle,
        cancel: CancellationToken,
    ) -> Self {
        let ccr = CcrStore::new(config.paths.ccr_dir.clone());
        let audit = AuditChain::new(config.paths.audit_log_path.clone());
        let mrtr = MrtrCodec::new(config.mrtr_secret);

        let state = Arc::new(ServerState {
            paths: config.paths,
            bridge,
            ccr,
            audit,
            mrtr,
            allow_eval: config.allow_eval,
            cancel,
        });

        let mut router = ToolRouter::new();
        router.merge(Self::read_tool_router());
        router.merge(Self::write_session_tool_router());
        router.merge(Self::write_edit_tool_router());
        router.merge(Self::workflow_tool_router());

        Self {
            state,
            tool_router: router,
        }
    }

    /// Return all registered MCP tool definitions sorted alphabetically by name.
    pub fn list_registered_tools(&self) -> Vec<Tool> {
        self.tool_router.list_all()
    }

    /// Cancel the server's background [`BridgeActor`].
    pub fn shutdown(&self) {
        self.state.cancel.cancel();
    }

    /// Access the underlying CCR store (used by unit/integration tests and tools).
    pub fn ccr_store(&self) -> &CcrStore {
        &self.state.ccr
    }

    /// Access the MRTR codec (used by tests and destructive tools).
    pub fn mrtr_codec(&self) -> &MrtrCodec {
        &self.state.mrtr
    }

    /// Access the forensic audit chain.
    pub fn audit_chain(&self) -> &AuditChain {
        &self.state.audit
    }

    /// Whether unsafe `eval` mode is enabled in configuration.
    pub fn allow_eval(&self) -> bool {
        self.state.allow_eval
    }

    /// Dispatch a live SpiderMonkey bridge RPC and apply any required settle delay.
    pub(crate) async fn bridge_call(
        &self,
        op: &str,
        args: Value,
        timeout: Duration,
    ) -> FspResult<Value> {
        let res = self.state.bridge.call(op, args, timeout).await?;
        let settle = settle_for_op(op);
        if !settle.is_zero() {
            sleep(settle).await;
        }
        Ok(res)
    }

    /// Execute a read-only bridge RPC and format the response through TOON/CCR/SEP-1303.
    pub(crate) async fn bridge_read(
        &self,
        op: &str,
        args: Value,
        format: Option<ResponseFormat>,
    ) -> CallToolResult {
        match self.bridge_call(op, args, DEFAULT_BRIDGE_TIMEOUT).await {
            Ok(val) => format_success(&self.state.ccr, &val, format),
            Err(err) => format_fsp_error(&err),
        }
    }

    /// Execute a mutating bridge RPC with optional destructive MRTR/confirm gate and forensic audit.
    pub(crate) async fn bridge_mutate(&self, req: BridgeMutation<'_>) -> CallToolResult {
        let canonical = serde_json::to_string(&req.args).unwrap_or_else(|_| "{}".to_owned());

        if req.destructive
            && let Err(veto) = enforce_destructive_gate(
                &self.state.mrtr,
                req.tool,
                &canonical,
                req.confirm,
                req.request_state,
            )
        {
            record_audit(&self.state.audit, req.tool, &canonical, "mrtr_veto");
            return veto;
        }

        match self.bridge_call(req.op, req.args, req.timeout).await {
            Ok(val) => {
                record_audit(&self.state.audit, req.tool, &canonical, "ok");
                format_success(&self.state.ccr, &val, req.format)
            }
            Err(err) => {
                record_audit(&self.state.audit, req.tool, &canonical, "error");
                format_fsp_error(&err)
            }
        }
    }
}

/// Parameters for executing a guarded live bridge mutation.
#[derive(Debug)]
pub(crate) struct BridgeMutation<'a> {
    pub(crate) tool: &'a str,
    pub(crate) op: &'a str,
    pub(crate) args: Value,
    pub(crate) destructive: bool,
    pub(crate) confirm: Option<bool>,
    pub(crate) request_state: Option<&'a str>,
    pub(crate) timeout: Duration,
    pub(crate) format: Option<ResponseFormat>,
}

#[expect(
    clippy::unused_async_trait_impl,
    reason = "rmcp #[tool_handler] generates async fn list_tools without await"
)]
#[tool_handler(router = self.tool_router)]
impl ServerHandler for FspMcpServer {
    /// Centralized cancellation-leak fix: races `context.ct.cancelled()` against tool execution
    /// so client cancellations drop the in-flight future immediately without leaking tasks.
    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        let ct = context.ct.clone();
        let tcc = ToolCallContext::new(self, request, context);
        tokio::select! {
            biased;
            () = ct.cancelled() => {
                Ok(CallToolResult::error(vec![ContentBlock::text(
                    r#"{"ok":false,"error_kind":"cancelled","message":"tool call cancelled by client"}"#,
                )])
                .into())
            }
            res = self.tool_router.call(tcc) => res,
        }
    }

    fn supported_protocol_versions(&self) -> Cow<'static, [ProtocolVersion]> {
        Cow::Borrowed(SUPPORTED_PROTOCOL_VERSIONS)
    }

    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new(
                "fender-studio-pro-mcp",
                env!("CARGO_PKG_VERSION"),
            ))
            .with_instructions(
                "Fender Studio Pro 8 / Studio One MCP server (20 curated tools across Live Bridge, \
                 Offline .song Copy-on-Write, and Pure-Rust DSP). Prefer read-only inspect_* tools \
                 before mutating; destructive operations require confirm=true or an MRTR request_state token."
                    .to_owned(),
            )
    }
}
