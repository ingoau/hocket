//! Network answers to queries (artist and album notes, top songs, a live
//! catalogue page, an exported file), shared and remembered:
//!
//! - askers of the same thing while it is being fetched wait for that one
//!   fetch. Each holds a share of it; once every asker has left (its reply
//!   closed), the fetch is dropped and stops;
//! - a fetch that failed is remembered for [`FAILURE_MEMORY_MS`]: asks
//!   meanwhile answer at once with what is cached (or nothing) instead of
//!   waiting out the same failure again.

use std::collections::HashMap;
use std::sync::Arc;

use futures::future::{BoxFuture, FutureExt, Shared, WeakShared};

use crate::api::QueryResult;
use crate::util::Clock;

/// How long a failed fetch is not tried again.
pub const FAILURE_MEMORY_MS: f64 = 30_000.0;

/// A fetch's answer: `None` when it failed (nothing to cache or show).
pub(crate) type Fetched = Option<QueryResult>;

type Fetch = Shared<BoxFuture<'static, Fetched>>;

#[derive(Default)]
struct State {
    running: HashMap<String, WeakShared<BoxFuture<'static, Fetched>>>,
    failed: HashMap<String, f64>,
}

pub(crate) struct NetFetches {
    clock: Arc<dyn Clock>,
    state: parking_lot::Mutex<State>,
}

impl NetFetches {
    pub(crate) fn new(clock: Arc<dyn Clock>) -> Arc<NetFetches> {
        Arc::new(NetFetches {
            clock,
            state: parking_lot::Mutex::new(State::default()),
        })
    }

    /// Whether the fetch for `key` failed within [`FAILURE_MEMORY_MS`].
    pub(crate) fn failed_recently(&self, key: &str) -> bool {
        let now = self.clock.now_ms();
        let mut s = self.state.lock();
        s.failed.retain(|_, at| now - *at < FAILURE_MEMORY_MS);
        s.failed.contains_key(key)
    }

    /// Forget every failure: the network changed, a server is reachable
    /// again, or the user asked to try again.
    pub(crate) fn clear_failures(&self) {
        self.state.lock().failed.clear();
    }

    /// Whether a fetch for `key` is running (someone still waits for it).
    #[cfg(test)]
    pub(crate) fn running(&self, key: &str) -> bool {
        self.state
            .lock()
            .running
            .get(key)
            .is_some_and(|w| w.upgrade().is_some())
    }

    /// A share of the fetch for `key`: the one running, or `start()`'s.
    /// Its end (`None`: failed) is noted for [`failed_recently`](Self::failed_recently).
    pub(crate) fn join(
        self: &Arc<Self>,
        key: &str,
        start: impl FnOnce() -> BoxFuture<'static, Fetched>,
    ) -> Fetch {
        let mut s = self.state.lock();
        if let Some(f) = s.running.get(key).and_then(|w| w.upgrade()) {
            return f;
        }
        // Fetches whose askers all left are dead weight.
        s.running.retain(|_, w| w.upgrade().is_some());
        let me = self.clone();
        let k = key.to_string();
        let work = start();
        let f = async move {
            let out = work.await;
            let mut s = me.state.lock();
            s.running.remove(&k);
            if out.is_none() {
                s.failed.insert(k, me.clock.now_ms());
            } else {
                s.failed.remove(&k);
            }
            out
        }
        .boxed()
        .shared();
        if let Some(w) = f.downgrade() {
            s.running.insert(key.to_string(), w);
        }
        f
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct TestClock(parking_lot::Mutex<f64>);
    impl Clock for TestClock {
        fn now_ms(&self) -> f64 {
            *self.0.lock()
        }
    }

    #[tokio::test]
    async fn askers_share_one_fetch_and_a_failure_is_remembered_briefly() {
        let clock = Arc::new(TestClock(parking_lot::Mutex::new(0.0)));
        let fetches = NetFetches::new(clock.clone());
        let started = Arc::new(AtomicUsize::new(0));
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let rx = rx.shared();
        let start = |ok: bool| {
            let started = started.clone();
            let rx = rx.clone();
            move || {
                async move {
                    started.fetch_add(1, Ordering::SeqCst);
                    let _ = rx.await;
                    ok.then_some(QueryResult::ExternalInfo(None))
                }
                .boxed()
            }
        };
        let a = fetches.join("k", start(false));
        let b = fetches.join("k", start(false));
        assert!(fetches.running("k"));
        tx.send(()).unwrap();
        let (a, b) = tokio::join!(a, b);
        assert_eq!((a, b), (None, None));
        assert_eq!(started.load(Ordering::SeqCst), 1, "one fetch for both");
        assert!(!fetches.running("k"));
        assert!(fetches.failed_recently("k"));
        *clock.0.lock() = FAILURE_MEMORY_MS;
        assert!(!fetches.failed_recently("k"), "tried again after a while");
        // A failure is forgotten at once when asked to (a retry, a new
        // network, the server back).
        fetches.join("k", || async { None }.boxed()).await;
        assert!(fetches.failed_recently("k"));
        fetches.clear_failures();
        assert!(!fetches.failed_recently("k"));
    }

    #[tokio::test]
    async fn a_fetch_everyone_left_stops_and_a_new_ask_starts_again() {
        let clock = Arc::new(TestClock(parking_lot::Mutex::new(0.0)));
        let fetches = NetFetches::new(clock);
        let dropped = Arc::new(AtomicUsize::new(0));
        struct Guard(Arc<AtomicUsize>);
        impl Drop for Guard {
            fn drop(&mut self) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }
        let d = dropped.clone();
        let f = fetches.join("k", move || {
            async move {
                let _g = Guard(d);
                std::future::pending::<()>().await;
                None
            }
            .boxed()
        });
        // Polled once, then abandoned.
        assert!(futures::poll!(f.clone()).is_pending());
        drop(f);
        assert_eq!(dropped.load(Ordering::SeqCst), 1, "the work stopped");
        assert!(!fetches.running("k"));
        assert!(!fetches.failed_recently("k"), "left, not failed");
        let again = fetches.join("k", || {
            async { Some(QueryResult::ExternalInfo(None)) }.boxed()
        });
        assert_eq!(again.await, Some(QueryResult::ExternalInfo(None)));
    }
}
