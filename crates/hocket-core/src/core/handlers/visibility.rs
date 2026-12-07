//! What the core does differently while none of the platform's screens is
//! visible (`SetVisibility`): work whose only reader is a screen waits.
//!
//! Job progress is the steady stream of that kind: a library sync or a
//! large download moves its counts many times a second, and every
//! `JobsChanged` costs the platform a decode on its event thread (and the
//! desktop an IPC hop to a hidden renderer). While hidden, progress alone
//! goes out at most every [`HIDDEN_JOB_PROGRESS_MS`]; a job starting,
//! finishing, failing or starting to wait still goes out at once (the
//! Android service decides its idle stop from job states), and whatever was
//! held goes out the moment a screen is visible again.

use crate::api::{Event, Job};
use crate::core::actor::Actor;

/// How often job progress alone reaches the platform while nothing is visible.
pub(crate) const HIDDEN_JOB_PROGRESS_MS: f64 = 10_000.0;

/// The same jobs in the same states, differing only in their counts.
fn progress_only(before: &[Job], after: &[Job]) -> bool {
    before.len() == after.len()
        && before.iter().zip(after).all(|(a, b)| {
            a.id == b.id
                && a.state == b.state
                && a.waiting == b.waiting
                && a.label == b.label
                && a.cancellable == b.cancellable
        })
}

impl Actor {
    pub(crate) fn set_visibility(&mut self, visible: bool, focused: bool) {
        self.visible = visible;
        self.focused = focused;
        if matches!(self.cfg.platform, crate::api::Platform::Android) {
            self.engine_input(crate::connect::engine::Input::SetBackground(!visible));
            if !visible {
                self.flush_persistence(true);
            }
        }
        if visible {
            self.flush_held_jobs(true);
        }
    }

    /// `JobsChanged` for the platform, held back while nothing is visible
    /// and only the counts moved.
    pub(crate) fn emit_jobs_changed(&mut self, jobs: Vec<Job>) {
        if !self.visible && progress_only(&self.shown_jobs, &jobs) {
            let since = self
                .held_jobs
                .as_ref()
                .map_or_else(|| self.now(), |(at, _)| *at);
            self.held_jobs = Some((since, jobs));
            self.flush_held_jobs(false);
            return;
        }
        self.held_jobs = None;
        self.shown_jobs = jobs.clone();
        self.emit(Event::JobsChanged { jobs });
    }

    /// Sends held job progress once it has waited [`HIDDEN_JOB_PROGRESS_MS`]
    /// (or at once with `now`). Runs on every tick.
    pub(crate) fn flush_held_jobs(&mut self, now: bool) {
        let due = self
            .held_jobs
            .as_ref()
            .is_some_and(|(at, _)| now || self.now() - at >= HIDDEN_JOB_PROGRESS_MS);
        if !due {
            return;
        }
        if let Some((_, jobs)) = self.held_jobs.take() {
            self.shown_jobs = jobs.clone();
            self.emit(Event::JobsChanged { jobs });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::progress_only;
    use crate::api::{Job, JobKind, JobState, JobWait};

    fn job(id: &str, state: JobState, done: u32) -> Job {
        Job {
            id: id.into(),
            kind: JobKind::Download,
            label: "Album".into(),
            state,
            done,
            total: Some(10),
            failed: 0,
            created_at: 0.0,
            updated_at: done as f64,
            cancellable: true,
            waiting: None,
        }
    }

    #[test]
    fn only_counts_moving_is_progress() {
        let before = vec![job("a", JobState::Running, 1)];
        assert!(progress_only(&before, &[job("a", JobState::Running, 2)]));
        assert!(!progress_only(&before, &[job("a", JobState::Done, 10)]));
        assert!(!progress_only(&before, &[]));
        assert!(!progress_only(
            &before,
            &[
                job("a", JobState::Running, 1),
                job("b", JobState::Queued, 0)
            ]
        ));
        let mut waiting = job("a", JobState::Running, 1);
        waiting.waiting = Some(JobWait::Metered);
        assert!(!progress_only(&before, &[waiting]));
    }
}
