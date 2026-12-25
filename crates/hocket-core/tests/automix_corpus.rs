//! Snapshot test of the AutoMix planner over the committed corpus pairs
//! (`src/automix/corpus/`): analysis records of real tracks (made by
//! `hocket-mixlab batch --reference`) re-planned and compared with the
//! reference plans, so any planner change shows up here.
//!
//! After an intended planner change, re-bless the plans (no audio needed):
//! `HOCKET_BLESS=1 cargo test -p hocket-core --test automix_corpus`.

use std::{collections::BTreeMap, path::PathBuf};

use hocket_core::api::{AnalysisRecord, MixStyle};
use hocket_core::automix::record::{compact, ANALYSIS_VERSION};
use hocket_core::automix::{
    plan_transition, PlanInput, PlanTrack, TransitionMode, TransitionPlan, TransitionSettings,
};

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/automix/corpus")
}

fn pairs() -> Vec<(String, String, String)> {
    let text = std::fs::read_to_string(dir().join("pairs.txt")).unwrap();
    text.lines()
        .filter_map(|line| {
            let line = line.split('#').next().unwrap_or("").trim();
            let mut it = line.split_whitespace();
            let (a, b) = (it.next()?, it.next()?);
            Some((a.into(), b.into(), it.collect::<Vec<_>>().join(" ")))
        })
        .collect()
}

fn record(id: &str) -> AnalysisRecord {
    let path = dir().join("records").join(format!("{id}.json"));
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path:?}: {e}"));
    serde_json::from_str(&text).unwrap()
}

#[test]
fn records_are_compact() {
    for (a, b, _) in pairs() {
        for id in [a, b] {
            let r = record(&id);
            assert_eq!(r.version, ANALYSIS_VERSION, "re-analyse record {id}");
            for bands in [&r.head_bands, &r.tail_bands] {
                assert!(!bands.mid.is_empty(), "missing band analysis in {id}");
                assert_eq!(bands.bass.len(), bands.mid.len());
                assert_eq!(bands.air.len(), bands.mid.len());
                assert_eq!(bands.width.len(), bands.mid.len());
            }
            assert_eq!(compact(r.clone()), r, "record {id} is not compacted");
        }
    }
}

#[test]
fn corpus_plans_match_the_reference() {
    let bless = std::env::var_os("HOCKET_BLESS").is_some();
    let mut failures = Vec::new();
    let pairs = pairs();
    assert!(pairs.len() >= 10, "pair list too short");
    for (a, b, label) in pairs {
        let (ra, rb) = (record(&a), record(&b));
        let mut plans = BTreeMap::new();
        for style in MixStyle::ALL {
            let settings = TransitionSettings {
                mode: TransitionMode::AutoMix,
                style,
                ..Default::default()
            };
            let input = PlanInput {
                settings: &settings,
                a: PlanTrack {
                    duration_ms: ra.duration_ms,
                    record: Some(&ra),
                },
                b: PlanTrack {
                    duration_ms: rb.duration_ms,
                    record: Some(&rb),
                },
                fixed_tail_start_ms: None,
            };
            let plan = plan_transition(&input).unwrap();
            // Playback commits only the start when preloading, then plans
            // again with that constraint before rendering the transition.
            let playback = plan_transition(&PlanInput {
                fixed_tail_start_ms: Some(plan.tail_start_ms),
                ..input
            })
            .unwrap();
            assert_eq!(
                playback, plan,
                "preload changed {a} -> {b} ({label}, {style:?})"
            );
            plans.insert(style, plan);
        }
        let path = dir().join("plans").join(format!("{a}_{b}.json"));
        if bless {
            std::fs::write(&path, serde_json::to_string_pretty(&plans).unwrap() + "\n").unwrap();
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path:?}: {e}"));
        let reference: BTreeMap<MixStyle, TransitionPlan> = serde_json::from_str(&text).unwrap();
        assert_eq!(reference.len(), plans.len(), "missing style in {path:?}");
        for (style, plan) in plans {
            let reference = &reference[&style];
            if plan != *reference {
                failures.push(format!(
                    "{a} -> {b} ({label}, {style:?}):\n  reference {}\n  now       {}",
                    serde_json::to_string(reference).unwrap(),
                    serde_json::to_string(&plan).unwrap()
                ));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "plans changed (HOCKET_BLESS=1 to accept):\n{}",
        failures.join("\n")
    );
}
