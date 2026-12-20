//! Slow file and database chores, done on a worker thread of their own so
//! neither the actor loop nor a stream read waits for them:
//!
//! - removing downloaded files no pin needs any more (unpin, a pinned
//!   playlist or album losing songs, a pinned track gone from the server,
//!   a download replaced by a refetch), after their rows are gone;
//! - bringing the stream cache under its budget. Cache writes only compare
//!   a running byte total with the budget ([`Downloads::cache_bytes`]) and
//!   ask for an eviction; requests that arrive while one is waiting are
//!   folded into it, so a stream writing chunk after chunk costs one pass.
//!
//! What a chore changed reaches the actor through the notifier
//! ([`Downloads::set_change_notify`]), as the stream reader's changes do.
//! [`Downloads::housework_pending`] lets the actor's test barrier wait for
//! the queue to drain.

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{mpsc, Arc};
use std::time::Duration;

use rusqlite::{params, OptionalExtension};

use super::{remove_if_exists, Downloads, TrackKey};

/// How long an eviction request waits for more cache writes to land first.
pub(super) const EVICT_DEBOUNCE: Duration = Duration::from_millis(200);

/// Told which tracks' offline state may have changed.
pub type ChangeNotify = Arc<dyn Fn(Vec<TrackKey>) + Send + Sync>;

pub(super) enum Chore {
    /// Delete these `(track_id, path)` files of `server_id`, unless a pin
    /// holds the file (or is downloading the track) by the time it runs.
    RemoveFiles {
        server_id: String,
        files: Vec<(String, PathBuf)>,
    },
    /// Evict until the cache is under budget.
    Evict,
}

/// The queue's state, shared by the senders and the worker.
pub(super) struct Housework {
    tx: mpsc::Sender<Chore>,
    /// Chores sent and not finished.
    pending: parking_lot::Mutex<usize>,
    idle: parking_lot::Condvar,
    /// An eviction is queued and has not started.
    evict_queued: std::sync::atomic::AtomicBool,
    notify: parking_lot::RwLock<Option<ChangeNotify>>,
}

impl Housework {
    pub(super) fn new() -> (Housework, mpsc::Receiver<Chore>) {
        let (tx, rx) = mpsc::channel();
        (
            Housework {
                tx,
                pending: parking_lot::Mutex::new(0),
                idle: parking_lot::Condvar::new(),
                evict_queued: std::sync::atomic::AtomicBool::new(false),
                notify: parking_lot::RwLock::new(None),
            },
            rx,
        )
    }

    fn send(&self, chore: Chore) -> bool {
        *self.pending.lock() += 1;
        if self.tx.send(chore).is_err() {
            self.done();
            return false;
        }
        true
    }

    fn done(&self) {
        let mut n = self.pending.lock();
        *n = n.saturating_sub(1);
        if *n == 0 {
            self.idle.notify_all();
        }
    }
}

impl Downloads {
    /// The chore worker. Exits when the `Downloads` is gone.
    pub(super) fn spawn_housework(self, rx: mpsc::Receiver<Chore>) -> Self {
        let weak = Arc::downgrade(&self.inner);
        if let Err(e) = std::thread::Builder::new()
            .name("hocket-housework".into())
            .spawn(move || {
                while let Ok(chore) = rx.recv() {
                    if matches!(chore, Chore::Evict) {
                        std::thread::sleep(EVICT_DEBOUNCE);
                    }
                    let Some(inner) = weak.upgrade() else {
                        break;
                    };
                    let dl = Downloads::from_inner(inner);
                    dl.run_chore(chore);
                    dl.inner.housework.done();
                }
            })
        {
            tracing::warn!(error = %e, "spawning the housework thread");
        }
        self
    }

    fn run_chore(&self, chore: Chore) {
        match chore {
            Chore::RemoveFiles { server_id, files } => self.remove_files_now(&server_id, files),
            Chore::Evict => {
                self.inner
                    .housework
                    .evict_queued
                    .store(false, Ordering::SeqCst);
                match self.evict_over_budget() {
                    Ok(changed) if !changed.is_empty() => self.notify_changed(changed),
                    Ok(_) => {}
                    Err(e) => tracing::warn!(error = %e, "stream cache eviction"),
                }
            }
        }
    }

    /// Who hears of tracks whose offline state a chore changed.
    pub fn set_change_notify(&self, notify: ChangeNotify) {
        *self.inner.housework.notify.write() = Some(notify);
    }

    fn notify_changed(&self, changed: Vec<TrackKey>) {
        let notify = self.inner.housework.notify.read().clone();
        if let Some(n) = notify {
            n(changed);
        }
    }

    /// Whether chores are queued or running.
    pub fn housework_pending(&self) -> bool {
        *self.inner.housework.pending.lock() > 0
    }

    /// Wait (at most `timeout`) until no chore is queued or running. Tests.
    pub fn wait_for_housework(&self, timeout: Duration) -> bool {
        let deadline = std::time::Instant::now() + timeout;
        let mut n = self.inner.housework.pending.lock();
        while *n > 0 {
            if self
                .inner
                .housework
                .idle
                .wait_until(&mut n, deadline)
                .timed_out()
            {
                return false;
            }
        }
        true
    }

    /// Queue an eviction pass, unless one is queued already. Without the
    /// worker (it failed to start), evict here.
    pub fn schedule_eviction(&self) {
        let hw = &self.inner.housework;
        if hw.evict_queued.swap(true, Ordering::SeqCst) {
            return;
        }
        if !hw.send(Chore::Evict) {
            hw.evict_queued.store(false, Ordering::SeqCst);
            if let Ok(changed) = self.evict_over_budget() {
                if !changed.is_empty() {
                    self.notify_changed(changed);
                }
            }
        }
    }

    /// [`schedule_eviction`](Self::schedule_eviction) when the running
    /// total says the cache is over budget.
    pub(super) fn evict_if_over_budget(&self) {
        match self.cache_bytes() {
            Ok(total) if total > self.cache_budget() => self.schedule_eviction(),
            Ok(_) => {}
            Err(e) => tracing::warn!(error = %e, "stream cache size"),
        }
    }

    /// Remove downloaded files whose rows are gone, on the worker. Returns
    /// how many were handed over.
    pub(super) fn remove_files_later(
        &self,
        server_id: &str,
        files: Vec<(String, PathBuf)>,
    ) -> usize {
        if files.is_empty() {
            return 0;
        }
        let n = files.len();
        let chore = Chore::RemoveFiles {
            server_id: server_id.to_string(),
            files,
        };
        if !self.inner.housework.send(chore) {
            // No worker: there is nowhere else to do it.
            tracing::warn!("housework thread gone; files of an unpin are left behind");
        }
        n
    }

    pub(super) fn remove_files_now(&self, server_id: &str, files: Vec<(String, PathBuf)>) {
        let mut errors = 0;
        for (track_id, path) in files {
            // Pinned again since, and the file is that pin's (any row at
            // this path, `wanted` ones included: a row the file went
            // missing under keeps it), or a download of the track is
            // running and may be writing it: leave it. A finished row with
            // another path (a download replaced by one in another format)
            // does not hold this file. Checked and removed under the
            // writer, so no pin takes the file in between.
            let path_str = path.to_string_lossy();
            let removed = self.db.with_conn(|c| {
                let held = c
                    .query_row(
                        "SELECT 1 FROM pin_tracks WHERE server_id = ?1 AND track_id = ?2 AND (state = 'downloading' OR refresh >= 2 OR path = ?3) LIMIT 1",
                        params![server_id, track_id, path_str.as_ref()],
                        |_| Ok(()),
                    )
                    .optional()?
                    .is_some();
                Ok((!held).then(|| remove_if_exists(&path_str)))
            });
            match removed {
                Ok(Some(Err(e))) => {
                    errors += 1;
                    tracing::warn!(error = %e, path = %path.display(), "removing an unpinned file");
                }
                Ok(_) => {}
                Err(e) => tracing::warn!(error = %e, "checking an unpinned file"),
            }
        }
        if errors > 0 {
            tracing::warn!(errors, "unpinning left files behind");
        }
    }
}
