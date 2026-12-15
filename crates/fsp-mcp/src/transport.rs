//! MCP server transports: `stdio` (newline-delimited JSON-RPC) and Streamable HTTP (`axum`).

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::header::{CONTENT_TYPE, HOST, ORIGIN};
use axum::http::{HeaderMap, Request, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use fsp_core::error::{FspError, Result as FspResult};
use rmcp::ServiceExt;
use rmcp::transport::io::stdio;
use rmcp::transport::streamable_http_server::session::never::NeverSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use serde_json::json;
use tokio::net::TcpListener;
use tracing::info;

use crate::server::{FspMcpServer, McpServerConfig};

/// Run the MCP server over `stdin`/`stdout` (newline-delimited JSON-RPC).
///
/// Logs MUST be directed to `stderr`; `stdout` is reserved exclusively for JSON-RPC frames.
pub async fn serve_stdio(config: McpServerConfig) -> FspResult<()> {
    let server = FspMcpServer::new(config);
    info!(
        tools = server.list_registered_tools().len(),
        "starting fsp-mcp over stdio"
    );

    let running =
        server.clone().serve(stdio()).await.map_err(|err| {
            FspError::internal(format!("failed to start mcp stdio transport: {err}"))
        })?;

    let _quit_reason = running.waiting().await.map_err(|err| {
        FspError::internal(format!("mcp stdio service exited with join error: {err}"))
    })?;

    server.shutdown();
    Ok(())
}

/// Run the MCP server over Streamable HTTP (`POST /mcp`, `GET /.well-known/mcp`) on `host:port`.
///
/// Configures `legacy_session_mode(false)` and enforces strict localhost `Host` / `Origin`
/// validation (returning `403 Forbidden` for non-localhost origins).
pub async fn serve_http(config: McpServerConfig, host: &str, port: u16) -> FspResult<()> {
    let server = FspMcpServer::new(config);
    let addr = format!("{host}:{port}");
    let listener = TcpListener::bind(&addr)
        .await
        .map_err(|err| FspError::io(format!("failed to bind mcp http listener on {addr}"), err))?;

    info!(
        addr = %addr,
        tools = server.list_registered_tools().len(),
        "starting fsp-mcp over streamable http"
    );

    let router = build_http_router(&server);
    let shutdown_server = server;

    axum::serve(listener, router)
        .with_graceful_shutdown(async move {
            let _ = tokio::signal::ctrl_c().await;
            shutdown_server.shutdown();
        })
        .await
        .map_err(|err| FspError::io(format!("mcp http server error on {addr}"), err))?;

    Ok(())
}

/// Construct the `axum::Router` for Streamable HTTP + `/.well-known/mcp` discovery.
pub(crate) fn build_http_router(server: &FspMcpServer) -> Router {
    let tool_count = server.list_registered_tools().len();
    let cancel = server.state.cancel.clone();

    let http_config = StreamableHttpServerConfig::default()
        .with_legacy_session_mode(false)
        .with_cancellation_token(cancel)
        .with_allowed_hosts(["localhost", "127.0.0.1", "::1"])
        .with_allowed_origins([
            "http://localhost:*",
            "http://127.0.0.1:*",
            "http://[::1]:*",
            "https://localhost:*",
            "https://127.0.0.1:*",
            "https://[::1]:*",
        ]);

    let service_server = server.clone();
    let mcp_service = StreamableHttpService::new(
        move || Ok(service_server.clone()),
        Arc::new(NeverSessionManager::default()),
        http_config,
    );

    let mcp_router = Router::new()
        .nest_service("/mcp", mcp_service)
        .layer(middleware::from_fn(validate_localhost_headers));

    let discovery_router = Router::new().route(
        "/.well-known/mcp",
        get(move || std::future::ready(well_known_mcp(tool_count))),
    );

    discovery_router.merge(mcp_router)
}

fn well_known_mcp(tool_count: usize) -> Response {
    let payload = json!({
        "server_name": "fender-studio-pro-mcp",
        "version": env!("CARGO_PKG_VERSION"),
        "tool_count": tool_count,
        "protocol_versions": ["2026-07-28", "2025-11-25"],
        "endpoints": {
            "mcp": "/mcp"
        }
    });
    let body = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_owned());
    (StatusCode::OK, [(CONTENT_TYPE, "application/json")], body).into_response()
}

/// Reject DNS-rebinding or cross-origin browser requests to `/mcp` with `403 Forbidden`.
async fn validate_localhost_headers(req: Request<Body>, next: Next) -> Response {
    let headers = req.headers();
    if !is_allowed_host(headers) || !is_allowed_origin(headers) {
        return (
            StatusCode::FORBIDDEN,
            [(CONTENT_TYPE, "application/json")],
            r#"{"ok":false,"error":"forbidden: only localhost Host and Origin headers are permitted"}"#,
        )
            .into_response();
    }
    next.run(req).await
}

fn is_allowed_host(headers: &HeaderMap) -> bool {
    let Some(raw) = headers.get(HOST) else {
        return true;
    };
    let Ok(host_str) = raw.to_str() else {
        return false;
    };
    let hostname = strip_host_port(host_str.trim());
    is_localhost_name(hostname)
}

fn is_allowed_origin(headers: &HeaderMap) -> bool {
    let Some(raw) = headers.get(ORIGIN) else {
        return true;
    };
    let Ok(origin_str) = raw.to_str() else {
        return false;
    };
    let trimmed = origin_str.trim();
    let Some(rest) = trimmed
        .strip_prefix("http://")
        .or_else(|| trimmed.strip_prefix("https://"))
    else {
        return false;
    };
    // Reject origins containing path/query/userinfo tricks.
    if rest.contains('/') || rest.contains('@') || rest.contains('?') {
        return false;
    }
    let hostname = strip_host_port(rest);
    is_localhost_name(hostname)
}

fn strip_host_port(host_port: &str) -> &str {
    if let Some(after_bracket) = host_port.strip_prefix('[')
        && let Some(end) = after_bracket.find(']')
    {
        return &after_bracket[..end];
    }
    match host_port.split_once(':') {
        Some((h, _port)) => h,
        None => host_port,
    }
}

fn is_localhost_name(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1" || host == "::1"
}
