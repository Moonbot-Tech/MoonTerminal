use super::{Phase, PhaseStats, Sample, check_storm_input};
use crate::diag::DiagRate;

#[test]
fn storm_limits_distinguish_missing_active_and_idle_counters() {
    let sample = |notify: Option<f64>| {
        let mut rates = vec![
            DiagRate {
                label: "firetest_mouse_sent",
                hz: 1200.0,
            },
            DiagRate {
                label: "chart_mouse_move",
                hz: 120.0,
            },
            DiagRate {
                label: "chart_mouse_move_fast",
                hz: 120.0,
            },
            DiagRate {
                label: "chart_mouse_move_entity",
                hz: 0.0,
            },
        ];
        if let Some(hz) = notify {
            rates.push(DiagRate {
                label: "chart_input_notify",
                hz,
            });
        }
        Sample {
            phase: Phase::Storm,
            rates,
            metrics: Default::default(),
            gpu_frame_ms: 0.0,
        }
    };
    for (value, valid) in [(Some(0.0), true), (Some(10.0), false), (None, false)] {
        let samples = [sample(Some(0.0)), sample(value)];
        let mut failures = Vec::new();
        check_storm_input(
            &mut failures,
            "storm_",
            &PhaseStats::of(&samples, Phase::Storm),
        );
        assert_eq!(failures.is_empty(), valid, "{value:?}: {failures:?}");
        if !valid {
            assert!(
                failures
                    .iter()
                    .any(|line| line.contains("storm_chart_input_notify"))
            );
        }
    }
}

#[test]
fn gpu_deltas_require_a_measured_baseline() {
    assert_eq!(super::gpu_pct(None), "n/a");
    assert_eq!(super::gpu_pct(Some(0.0)), "0.0%");
    for (idle, busy, expected) in [
        (None, Some(30.0), None),
        (Some(0.0), Some(30.0), Some("gpu_process_delta")),
        (Some(10.0), None, None),
        (None, Some(40.0), Some("gpu_process_avg")),
    ] {
        let sample = |phase, gpu_process| Sample {
            phase,
            rates: Vec::new(),
            metrics: moon_core::metrics::MetricsSnapshot {
                gpu_process,
                ..Default::default()
            },
            gpu_frame_ms: 0.0,
        };
        let samples = [sample(Phase::Baseline, idle), sample(Phase::Storm, busy)];
        let mut failures = Vec::new();
        super::check_storm_load(
            &mut failures,
            "",
            &PhaseStats::of(&samples, Phase::Storm),
            &PhaseStats::of(&samples, Phase::Baseline),
        );
        assert_eq!(
            failures
                .first()
                .and_then(|line| line.split_whitespace().next()),
            expected,
            "{failures:?}"
        );
    }
}
