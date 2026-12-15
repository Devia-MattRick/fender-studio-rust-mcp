//! Dedicated localhost-only (`127.0.0.1`) telemetry server for the Phase 4 VST3 probe.

use std::net::SocketAddr;
use std::sync::Arc;

use fsp_core::error::{FspError, Result};
use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;
use tracing::debug;

use crate::processor::SharedProbeState;

/// Default localhost port for `fsp-probe-vst3` telemetry.
pub const DEFAULT_PROBE_PORT: u16 = 47_819;

/// Localhost TCP server emitting JSON [`crate::processor::ProbeTelemetrySnapshot`] frames.
#[derive(Debug)]
pub struct ProbeTelemetryServer {
    listener: TcpListener,
    shared: Arc<SharedProbeState>,
}

impl ProbeTelemetryServer {
    /// Bind exclusively to `127.0.0.1:<port>` (`port = 0` lets the OS pick an ephemeral port).
    pub async fn bind(port: u16, shared: Arc<SharedProbeState>) -> Result<Self> {
        let addr = SocketAddr::from(([127, 0, 0, 1], port));
        let listener = TcpListener::bind(addr)
            .await
            .map_err(|err| FspError::io(format!("failed to bind probe server on {addr}"), err))?;
        Ok(Self { listener, shared })
    }

    /// Returns the actual bound localhost socket address.
    pub fn local_addr(&self) -> Result<SocketAddr> {
        self.listener
            .local_addr()
            .map_err(|err| FspError::io("failed to query probe server local_addr", err))
    }

    /// Serve JSON snapshots until `cancel` is triggered.
    pub async fn run(self, cancel: CancellationToken) {
        loop {
            tokio::select! {
                biased;
                () = cancel.cancelled() => {
                    debug!("fsp-probe-vst3 telemetry server shutting down");
                    break;
                }
                accepted = self.listener.accept() => {
                    if let Ok((mut stream, _peer)) = accepted {
                        let snap = self.shared.snapshot();
                        if let Ok(body) = serde_json::to_string(&snap) {
                            let response = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                body.len(),
                                body
                            );
                            let _ = stream.write_all(response.as_bytes()).await;
                            let _ = stream.shutdown().await;
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use tokio::io::AsyncReadExt;
    use tokio::net::TcpStream;

    use super::*;
    use crate::processor::ProbeTelemetrySnapshot;

    #[tokio::test]
    async fn serves_lock_free_telemetry_over_localhost() {
        let shared = Arc::new(SharedProbeState::default());
        let server = ProbeTelemetryServer::bind(0, Arc::clone(&shared))
            .await
            .unwrap();
        let addr = server.local_addr().unwrap();
        let cancel = CancellationToken::new();
        let server_cancel = cancel.clone();

        let join = tokio::spawn(async move {
            server.run(server_cancel).await;
        });

        let mut stream = TcpStream::connect(addr).await.unwrap();
        let mut raw = String::new();
        stream.read_to_string(&mut raw).await.unwrap();
        cancel.cancel();
        let _ = join.await;

        let (_, json_body) = raw.split_once("\r\n\r\n").unwrap();
        let snap: ProbeTelemetrySnapshot = serde_json::from_str(json_body).unwrap();
        assert_eq!(snap.blocks_processed, 0);
        assert!((snap.sample_rate - 48_000.0).abs() < 1e-6);
    }
}
