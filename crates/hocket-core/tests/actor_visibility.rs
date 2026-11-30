//! While none of the app's screens is visible (`SetVisibility`), job
//! progress alone reaches the platform at most every ten seconds; state
//! changes go out at once and held progress goes out when a screen shows.

#![cfg(feature = "sim")]

use hocket_core::api::*;
use hocket_core::core::test_support::{seeded_server, TestCore};
use hocket_core::core::Internal;
use hocket_core::jobs::QueueEvent;

fn job(state: JobState, done: u32) -> Job {
    Job {
        id: "d1".into(),
        kind: JobKind::Download,
        label: "Download".into(),
        state,
        done,
        total: Some(100),
        failed: 0,
        created_at: 0.0,
        updated_at: done as f64,
        cancellable: true,
        waiting: None,
    }
}

/// The `done` counts of the `d1` job in the `JobsChanged` events since the last clear.
fn shown(t: &TestCore) -> Vec<u32> {
    t.events
        .all()
        .into_iter()
        .filter_map(|e| match e {
            Event::JobsChanged { jobs } => jobs.iter().find(|j| j.id == "d1").map(|j| j.done),
            _ => None,
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hidden_job_progress_is_held_and_state_changes_are_not() {
    let t = TestCore::start("visibility", seeded_server(2, 180.0)).await;
    // The first sync and whatever follows it are done: no real job changes from here.
    t.wait_until(30_000.0, |t| {
        t.events
            .all()
            .iter()
            .any(|e| matches!(e, Event::SyncProgress { progress } if progress.finished))
    })
    .await;
    t.run_for(5_000.0).await;
    let post = |jobs: Vec<Job>| {
        t.core
            .post_internal(Internal::Jobs(QueueEvent::JobsChanged(jobs)))
            .unwrap();
    };
    post(vec![job(JobState::Running, 0)]);
    t.core.settle().await;
    t.run(Command::SetVisibility {
        visible: false,
        focused: false,
    })
    .await;
    t.events.clear();

    // Progress alone: held.
    for done in 1..=5 {
        post(vec![job(JobState::Running, done)]);
    }
    t.core.settle().await;
    assert_eq!(shown(&t), Vec::<u32>::new(), "progress while hidden waits");
    // Ten seconds on, the latest goes out once.
    t.run_for(10_500.0).await;
    assert_eq!(shown(&t), vec![5]);

    // A state change goes out at once, hidden or not.
    t.events.clear();
    post(vec![job(JobState::Running, 6)]);
    post(vec![job(JobState::Done, 100)]);
    t.core.settle().await;
    assert_eq!(shown(&t), vec![100]);

    // Held progress goes out the moment a screen is visible again, and
    // progress flows freely after.
    post(vec![job(JobState::Running, 0)]);
    t.core.settle().await;
    t.events.clear();
    post(vec![job(JobState::Running, 7)]);
    t.core.settle().await;
    assert!(shown(&t).is_empty());
    t.run(Command::SetVisibility {
        visible: true,
        focused: true,
    })
    .await;
    assert_eq!(shown(&t), vec![7]);
    post(vec![job(JobState::Running, 8)]);
    post(vec![job(JobState::Running, 9)]);
    t.core.settle().await;
    assert_eq!(shown(&t), vec![7, 8, 9]);
}
