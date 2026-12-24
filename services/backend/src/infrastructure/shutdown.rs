//! Stopping cleanly. A stop signal ends the endless game streams first, so the HTTP server
//! can finish, then lets each background worker finish the item it is on. Clients resume a
//! stream from the last version they saw, so ending one loses nothing.

use axum::{
    body::Body,
    extract::{Request, State},
    middleware::Next,
    response::Response,
};
use futures::StreamExt;
use std::future::Future;
use std::time::Duration;
use tokio_util::{sync::CancellationToken, task::TaskTracker};

/// Tells streams and workers to stop, and knows when the workers have.
#[derive(Clone, Default)]
pub struct Shutdown {
    token: CancellationToken,
    workers: TaskTracker,
}

impl Shutdown {
    pub fn begin(&self) {
        self.token.cancel();
        self.workers.close();
    }

    /// Workers check this between items, never halfway through one.
    pub fn requested(&self) -> bool {
        self.token.is_cancelled()
    }

    pub async fn wait_for_request(&self) {
        self.token.cancelled().await;
    }

    /// Runs a worker that [`Self::finish`] waits for.
    pub fn spawn(&self, worker: impl Future<Output = ()> + Send + 'static) {
        self.workers.spawn(worker);
    }

    /// Waits for the next tick. `false`: stop instead.
    pub async fn tick(&self, ticker: &mut tokio::time::Interval) -> bool {
        tokio::select! {
            biased;
            () = self.token.cancelled() => false,
            _ = ticker.tick() => true,
        }
    }

    /// Sleeps. `false`: stop instead.
    pub async fn sleep(&self, duration: Duration) -> bool {
        tokio::select! {
            biased;
            () = self.token.cancelled() => false,
            () = tokio::time::sleep(duration) => true,
        }
    }

    /// Waits for the workers, at most `limit`. `false`: some were still busy.
    pub async fn finish(&self, limit: Duration) -> bool {
        self.workers.close();
        tokio::time::timeout(limit, self.workers.wait())
            .await
            .is_ok()
    }
}

/// Every endless stream answers 209, so this one layer ends them all.
pub async fn end_streams(
    State(shutdown): State<Shutdown>,
    request: Request,
    next: Next,
) -> Response {
    let response = next.run(request).await;
    if response.status().as_u16() != 209 {
        return response;
    }
    let (parts, body) = response.into_parts();
    let body = body
        .into_data_stream()
        .take_until(shutdown.token.cancelled_owned());
    Response::from_parts(parts, Body::from_stream(body))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::Arc;

    #[tokio::test]
    async fn a_worker_finishes_its_item_and_takes_no_other() {
        let shutdown = Shutdown::default();
        let (started, done) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicU32::new(0)));
        let (worker, s, d) = (shutdown.clone(), started.clone(), done.clone());
        shutdown.spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_millis(1));
            while worker.tick(&mut ticker).await {
                s.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(100)).await;
                d.fetch_add(1, Ordering::SeqCst);
            }
        });
        while started.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
        shutdown.begin();
        assert!(shutdown.finish(Duration::from_secs(5)).await);
        assert_eq!(started.load(Ordering::SeqCst), 1);
        assert_eq!(done.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_stuck_worker_does_not_hold_the_exit() {
        let shutdown = Shutdown::default();
        shutdown.spawn(std::future::pending());
        shutdown.begin();
        assert!(!shutdown.finish(Duration::from_millis(50)).await);
    }
}
