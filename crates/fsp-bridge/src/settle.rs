//! Settle-delay guards and async polling helpers for Studio Pro 8 asynchronous UI mutations.

use std::time::Duration;

use fsp_core::error::Result;
use tokio::time::{Instant, sleep};

/// Default settle time (ms) after instantiating a plug-in or virtual instrument.
///
/// Prevents a subsequent undo or parameter write from colliding with plug-in initialization.
pub const PLUGIN_SETTLE_MS: u64 = 1500;

/// Default settle time (ms) after an `undo` or `redo` operation.
pub const UNDO_SETTLE_MS: u64 = 500;

/// Returns the recommended post-operation settle duration for a bridge operation name.
pub fn settle_for_op(op: &str) -> Duration {
    match op {
        "addInstrumentTrack" | "addPlugin" | "addInsert" | "addFxSend" | "addNoteFx"
        | "loadPreset" | "loadSounds" => Duration::from_millis(PLUGIN_SETTLE_MS),
        "undo" | "redo" => Duration::from_millis(UNDO_SETTLE_MS),
        _ => Duration::ZERO,
    }
}

/// Poll `read` at `interval` until `done(&value)` returns `true` or `timeout` elapses.
///
/// Always performs at least one read and returns the last value read (or the first error
/// returned by `read`).
pub async fn until<T, F, Fut, P>(
    mut read: F,
    mut done: P,
    timeout: Duration,
    interval: Duration,
) -> Result<T>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T>>,
    P: FnMut(&T) -> bool,
{
    let deadline = Instant::now() + timeout;
    loop {
        let value = read().await?;
        if done(&value) || Instant::now() >= deadline {
            return Ok(value);
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        sleep(interval.min(remaining)).await;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    #[test]
    fn settle_for_op_maps_known_operations() {
        assert_eq!(
            settle_for_op("addPlugin"),
            Duration::from_millis(PLUGIN_SETTLE_MS)
        );
        assert_eq!(
            settle_for_op("addInstrumentTrack"),
            Duration::from_millis(PLUGIN_SETTLE_MS)
        );
        assert_eq!(settle_for_op("undo"), Duration::from_millis(UNDO_SETTLE_MS));
        assert_eq!(settle_for_op("redo"), Duration::from_millis(UNDO_SETTLE_MS));
        assert_eq!(settle_for_op("ping"), Duration::ZERO);
    }

    #[tokio::test]
    async fn until_stops_when_predicate_matches() {
        let counter = Arc::new(AtomicUsize::new(0));
        let c = Arc::clone(&counter);
        let result = until(
            move || {
                let c = Arc::clone(&c);
                async move { Ok(c.fetch_add(1, Ordering::SeqCst) + 1) }
            },
            |v| *v >= 3,
            Duration::from_millis(500),
            Duration::from_millis(5),
        )
        .await
        .unwrap();

        assert_eq!(result, 3);
        assert_eq!(counter.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn until_returns_last_value_on_timeout() {
        let result = until(
            || async { Ok(42_u32) },
            |v| *v == 99,
            Duration::from_millis(30),
            Duration::from_millis(10),
        )
        .await
        .unwrap();

        assert_eq!(result, 42);
    }
}
