//! Detection and episode-lifecycle tests for the backend warning engine.
//!
//! Explicit imports (no `use super::*`) per the crate's test convention.

use std::net::{IpAddr, Ipv4Addr};

/// Moving the sample factory outside the throttle would restore ten builds per second.
#[test]
fn tick_due_agrees_with_tick_throttle() {
    let mut engine = CoreWarnEngine::default();
    for now_ms in [-1000, 0, 1000, 1100, 999, 2000, 1000, 2999, 3000] {
        let previous = engine.last_sec;
        let due = engine.tick_due(now_ms);
        engine.tick(&[], now_ms);
        assert_eq!(due, engine.last_sec != previous);
    }
    let mut engine = CoreWarnEngine::default();
    let mut builds = 0;
    for tick in 0..600 {
        engine.tick_with_samples(1000 + tick * 100, 1000 + tick * 100, || {
            builds += 1;
            vec![sample(1, [10, 0, 0, 1], None, None)]
        });
    }
    assert_eq!(builds, 60);
    assert_eq!(engine.last_sec, 60);
}

/// Measure the production sampling boundary over a synthetic 200-core, 10 Hz stream.
#[test]
#[ignore]
fn bench_warning_sampling_200_cores() {
    let iterations = 6000;
    let mut engine = CoreWarnEngine::default();
    let mut builds = 0;
    let start = std::time::Instant::now();
    for tick in 0..iterations {
        std::hint::black_box(engine.tick_with_samples(
            1000 + tick * 100,
            1000 + tick * 100,
            || {
                builds += 1;
                (1..=200)
                    .map(|id| sample(id, [10, 0, 0, 1], None, None))
                    .collect()
            },
        ));
    }
    assert_eq!(builds, 600);
    println!(
        "warning_sampling: {} ns/iter; {builds} sample builds",
        start.elapsed().as_nanos() / iterations as u128
    );
}

use moon_core::feed::ConnStatus;
use moon_core::session::{CoreId, CoreSysStatus};

use super::{
    API_EXPIRY_WARN_DAYS, CPU_SUSTAIN_SECS, CoreSample, CoreWarnEngine, LATENCY_SUSTAIN_SECS,
    LatencySeverity, RingSubject, WarnAxis, WarnEnabled, latency_severity,
};

/// Build one Ready core sample; `process` and `system` CPU are set equal, memory optional.
fn sample(id: CoreId, ip: [u8; 4], cpu: Option<u8>, used: Option<u16>) -> CoreSample {
    CoreSample {
        id,
        ip: Some(IpAddr::V4(Ipv4Addr::from(ip))),
        status: ConnStatus::Ready,
        link_lost: false,
        sys: CoreSysStatus {
            system_cpu_percent: cpu,
            process_cpu_percent: cpu,
            used_memory_mb: used,
            extreme_memory_mode: None,
            updated_ms: 1,
            ..CoreSysStatus::default()
        },
        api_days: None,
        api_quota: None,
    }
}

/// Build one Ready sample carrying a specific client↔core round-trip (ms); CPU/memory idle.
fn sample_rtt(id: CoreId, ip: [u8; 4], rtt: Option<u32>) -> CoreSample {
    CoreSample {
        id,
        ip: Some(IpAddr::V4(Ipv4Addr::from(ip))),
        status: ConnStatus::Ready,
        link_lost: false,
        sys: CoreSysStatus {
            round_trip_ms: rtt,
            extreme_memory_mode: None,
            updated_ms: 1,
            ..CoreSysStatus::default()
        },
        api_days: None,
        api_quota: None,
    }
}

/// Build one Ready sample carrying a specific core→exchange order latency (ms); CPU/memory idle.
fn sample_exch(id: CoreId, ip: [u8; 4], exch: Option<u16>) -> CoreSample {
    CoreSample {
        id,
        ip: Some(IpAddr::V4(Ipv4Addr::from(ip))),
        status: ConnStatus::Ready,
        link_lost: false,
        sys: CoreSysStatus {
            order_api_latency_ms: exch,
            extreme_memory_mode: None,
            updated_ms: 1,
            ..CoreSysStatus::default()
        },
        api_days: None,
        api_quota: None,
    }
}

/// Feed one core a `rtt` for enough seconds (starting at `from_sec`) to FILL its baseline window, so
/// a following spike does not immediately dominate a short mean. Returns the next free second.
fn seed_ping_baseline(engine: &mut CoreWarnEngine, from_sec: i64, id: CoreId, rtt: u32) -> i64 {
    let mut sec = from_sec;
    for _ in 0..62 {
        let tick = engine.tick(&[sample_rtt(id, IP, Some(rtt))], sec * 1000);
        assert!(tick.closed.is_empty());
        sec += 1;
    }
    sec
}

/// Build one core sample carrying a specific connection status (telemetry irrelevant).
fn sample_conn(id: CoreId, ip: [u8; 4], status: ConnStatus) -> CoreSample {
    CoreSample {
        id,
        ip: Some(IpAddr::V4(Ipv4Addr::from(ip))),
        status,
        link_lost: false,
        sys: CoreSysStatus {
            extreme_memory_mode: None,
            updated_ms: 1,
            ..CoreSysStatus::default()
        },
        api_days: None,
        api_quota: None,
    }
}

/// Feed one core's `(cpu, used)` reading at second `sec`.
fn tick_one(
    engine: &mut CoreWarnEngine,
    sec: i64,
    id: CoreId,
    ip: [u8; 4],
    cpu: Option<u8>,
    used: Option<u16>,
) -> super::TickResult {
    engine.tick(&[sample(id, ip, cpu, used)], sec * 1000)
}

const IP: [u8; 4] = [10, 0, 0, 1];

/// Sustained high system CPU must open exactly one server episode only AFTER the sustain window, and
/// clearing the CPU must close it with a real start<end interval.
#[test]
fn sustained_cpu_opens_then_closes_one_episode() {
    let mut engine = CoreWarnEngine::default();
    let ip = IpAddr::V4(Ipv4Addr::from(IP));

    // One high second is not yet a warning.
    let mut closed = tick_one(&mut engine, 1, 1, IP, Some(85), Some(500)).closed;
    assert!(!engine.server_cpu_warn(ip), "one high second must not warn");

    // Stay high well past the sustain threshold.
    for sec in 2..=(CPU_SUSTAIN_SECS as i64 + 3) {
        closed.extend(tick_one(&mut engine, sec, 1, IP, Some(85), Some(500)).closed);
    }
    assert!(engine.server_cpu_warn(ip), "sustained high CPU must warn");
    assert_eq!(engine.open_episodes().len(), 1);
    assert!(closed.is_empty(), "nothing closed yet");

    // Drop CPU; the averaging window needs a few low seconds to fall under the threshold.
    let mut sec = CPU_SUSTAIN_SECS as i64 + 4;
    // `sec` is the simulated clock, stepped beside each tick. Folding it into the header hides that.
    #[allow(clippy::explicit_counter_loop)]
    for _ in 0..5 {
        closed.extend(tick_one(&mut engine, sec, 1, IP, Some(5), Some(500)).closed);
        sec += 1;
    }
    assert!(
        !engine.server_cpu_warn(ip),
        "CPU dropped, warning must clear"
    );
    assert_eq!(closed.len(), 1);
    assert_eq!(closed[0].axis, WarnAxis::SysCpu);
    assert_eq!(closed[0].server_ip, Some(ip));
    assert_eq!(closed[0].core_id, None);
    assert!(closed[0].end_ms.unwrap() > closed[0].start_ms);
    assert!(closed[0].peak >= 70);
}

/// A rising memory footprint must open a per-core memory episode, and returning to baseline must
/// close it.
#[test]
fn memory_growth_opens_then_closes_per_core_episode() {
    let mut engine = CoreWarnEngine::default();

    // Flat baseline, then a clear rise above the window minimum.
    let mut closed = Vec::new();
    let rise = [400u16, 400, 400, 400, 420, 460, 500];
    for (i, used) in rise.iter().enumerate() {
        closed.extend(tick_one(&mut engine, i as i64 + 1, 7, IP, Some(10), Some(*used)).closed);
    }
    assert!(engine.core_mem_warn(7), "sustained rise must warn");
    assert_eq!(engine.open_episodes().len(), 1);

    // Fall back to baseline: current returns to the window minimum, so growth is zero.
    let mut sec = rise.len() as i64 + 1;
    // `sec` is the simulated clock, stepped beside each tick. Folding it into the header hides that.
    #[allow(clippy::explicit_counter_loop)]
    for _ in 0..3 {
        closed.extend(tick_one(&mut engine, sec, 7, IP, Some(10), Some(400)).closed);
        sec += 1;
    }
    assert!(
        !engine.core_mem_warn(7),
        "footprint returned, warning must clear"
    );
    assert_eq!(closed.len(), 1);
    assert_eq!(closed[0].axis, WarnAxis::MemGrowth);
    assert_eq!(closed[0].core_id, Some(7));
    assert!(closed[0].end_ms.is_some());
}

/// The engine smooths CPU for the panel: `avg_cpu` reflects the recent buckets.
#[test]
fn avg_cpu_reports_the_smoothed_value() {
    let mut engine = CoreWarnEngine::default();
    tick_one(&mut engine, 1, 3, IP, Some(40), Some(500));
    tick_one(&mut engine, 2, 3, IP, Some(60), Some(500));
    // Average of 40 and 60 is 50.
    assert_eq!(engine.avg_cpu(3), (Some(50), Some(50)));
}

/// A second call within the same Unix second must be a no-op (1 Hz throttle), so a mid-second
/// reading does not double-count or replace the second's data.
#[test]
fn same_second_tick_is_ignored() {
    let mut engine = CoreWarnEngine::default();
    engine.tick(&[sample(3, IP, Some(40), Some(500))], 1000);
    engine.tick(&[sample(3, IP, Some(90), Some(500))], 1500); // same second — ignored
    assert_eq!(engine.avg_cpu(3), (Some(40), Some(40)));
}

/// An open episode must CLOSE when its subject vanishes from the live set (not leak as forever-open):
/// the trickiest branch of `reconcile_episodes`.
#[test]
fn open_episode_closes_when_its_core_vanishes() {
    let mut engine = CoreWarnEngine::default();
    let mut closed = Vec::new();
    let rise = [400u16, 400, 400, 400, 420, 460, 500];
    for (i, used) in rise.iter().enumerate() {
        closed.extend(tick_one(&mut engine, i as i64 + 1, 7, IP, Some(10), Some(*used)).closed);
    }
    assert_eq!(
        engine.open_episodes().len(),
        1,
        "memory warning must be open first"
    );

    // The core disappears from the live set while its warning is still active.
    closed.extend(engine.tick(&[], (rise.len() as i64 + 1) * 1000).closed);
    assert!(
        engine.open_episodes().is_empty(),
        "a vanished core must close its open episode, not leak it"
    );
    assert_eq!(closed.len(), 1);
    assert_eq!(closed[0].core_id, Some(7));
    assert!(closed[0].end_ms.is_some());
}

/// Two distinct servers warning at once must open two independent episodes keyed by their own IP,
/// with no cross-contamination or duplicate.
#[test]
fn distinct_servers_open_independent_cpu_episodes() {
    let mut engine = CoreWarnEngine::default();
    let ip_a = [10, 0, 0, 1];
    let ip_b = [10, 0, 0, 2];
    for sec in 1..=(CPU_SUSTAIN_SECS as i64 + 3) {
        engine.tick(
            &[
                sample(1, ip_a, Some(85), Some(500)),
                sample(2, ip_b, Some(85), Some(500)),
            ],
            sec * 1000,
        );
    }
    assert!(engine.server_cpu_warn(IpAddr::V4(Ipv4Addr::from(ip_a))));
    assert!(engine.server_cpu_warn(IpAddr::V4(Ipv4Addr::from(ip_b))));

    let open = engine.open_episodes();
    assert_eq!(
        open.len(),
        2,
        "two servers must open two independent episodes"
    );
    let mut ips: Vec<_> = open
        .iter()
        .filter_map(|episode| episode.server_ip)
        .collect();
    ips.sort();
    ips.dedup();
    assert_eq!(ips.len(), 2, "each episode must carry its own server IP");
}

/// `tick` must emit one server ring sample plus one per core, with the freshest system CPU, the
/// occupied-memory share, and each core's process-memory share of the reconstructed machine total.
#[test]
fn tick_emits_server_and_core_ring_samples() {
    let mut engine = CoreWarnEngine::default();
    let mk = |id: u64, proc_cpu: u8, used: u16, updated: i64| CoreSample {
        id,
        ip: Some(IpAddr::V4(Ipv4Addr::from(IP))),
        status: ConnStatus::Ready,
        link_lost: false,
        sys: CoreSysStatus {
            system_cpu_percent: Some(40),
            process_cpu_percent: Some(proc_cpu),
            used_memory_mb: Some(used),
            free_physical_memory_mb: Some(500),
            extreme_memory_mode: None,
            updated_ms: updated,
            ..CoreSysStatus::default()
        },
        api_days: None,
        api_quota: None,
    };
    // Two cores, 500 MB each → used_sum 1000, free 500, total 1500.
    let result = engine.tick(&[mk(1, 30, 500, 10), mk(2, 20, 500, 20)], 1_000);

    assert_eq!(result.rings.len(), 3, "one server + two cores");
    let server = result
        .rings
        .iter()
        .find(|r| matches!(r.subject, RingSubject::Server(_)))
        .expect("server sample");
    assert_eq!(server.cpu, 40, "freshest system CPU");
    assert_eq!(server.mem, 66, "occupied = 1000/1500");
    let core1 = result
        .rings
        .iter()
        .find(|r| matches!(r.subject, RingSubject::Core(1)))
        .expect("core 1 sample");
    assert_eq!(core1.cpu, 30, "process CPU");
    assert_eq!(core1.mem, 33, "share = 500/1500");
}

/// A core's ring sample carries its live pings only while the core is Ready, whether or not its
/// endpoint is known. A stale reading of a dropped core would otherwise be drawn into its graph.
#[test]
fn core_ring_samples_carry_pings_only_while_ready() {
    let mk = |id: u64, addressed: bool, status: ConnStatus, rtt, exch, cpu| CoreSample {
        id,
        ip: addressed.then_some(IpAddr::V4(Ipv4Addr::from(IP))),
        status,
        link_lost: false,
        sys: CoreSysStatus {
            process_cpu_percent: cpu,
            used_memory_mb: Some(500),
            free_physical_memory_mb: Some(500),
            round_trip_ms: rtt,
            order_api_latency_ms: exch,
            extreme_memory_mode: None,
            updated_ms: 1,
            ..CoreSysStatus::default()
        },
        api_days: None,
        api_quota: None,
    };
    let dropped = || ConnStatus::Disconnected;
    let samples = [
        mk(1, true, ConnStatus::Ready, Some(70_000), Some(95), Some(30)),
        mk(2, true, dropped(), Some(40), Some(95), Some(120)),
        mk(3, true, ConnStatus::Ready, None, None, None),
        mk(
            4,
            false,
            ConnStatus::Ready,
            Some(70_000),
            Some(95),
            Some(30),
        ),
        mk(5, false, dropped(), Some(40), Some(95), Some(120)),
        mk(6, false, ConnStatus::Ready, None, None, None),
    ];
    let result = CoreWarnEngine::default().tick(&samples, 1_000);

    let cores: Vec<_> = result
        .rings
        .iter()
        .filter_map(|r| match r.subject {
            RingSubject::Core(id) => Some((id, r.cpu, r.mem, r.ping, r.exch)),
            RingSubject::Server(_) => None,
        })
        .collect();
    // Three addressed cores of 500 MB plus 500 free make 2000, so each holds 25%; a core without
    // an endpoint has no machine total and reads 0. 70 000 ms does not fit the ring's 16 bits.
    assert_eq!(
        cores,
        [
            (1, 30, 25, u16::MAX, 95),
            (2, 100, 25, 0, 0),
            (3, 0, 25, 0, 0),
            (4, 30, 0, u16::MAX, 95),
            (5, 100, 0, 0, 0),
            (6, 0, 0, 0, 0),
        ]
    );
}

/// A core that had come up and then dropped opens a connectivity episode; recovery closes it.
#[test]
fn dropped_core_opens_then_recovery_closes_connectivity_episode() {
    let mut engine = CoreWarnEngine::default();
    let ip = IpAddr::V4(Ipv4Addr::from(IP));

    // Both cores come up first, so a later drop reads as a real disconnect (not never-connected).
    let up = engine.tick(
        &[
            sample_conn(1, IP, ConnStatus::Ready),
            sample_conn(2, IP, ConnStatus::Ready),
        ],
        1_000,
    );
    assert!(!engine.server_conn_warn(ip), "both up must not warn");

    // core 2 drops.
    let dropped = engine.tick(
        &[
            sample_conn(1, IP, ConnStatus::Ready),
            CoreSample {
                link_lost: true,
                ..sample_conn(2, IP, ConnStatus::Disconnected)
            },
        ],
        2_000,
    );
    assert!(
        engine.server_conn_warn(ip),
        "a core that was up and dropped must warn"
    );
    let open_conn = engine
        .open_episodes()
        .into_iter()
        .filter(|e| e.axis == WarnAxis::Unreachable)
        .count();
    assert_eq!(open_conn, 1);

    // The dropped core recovers.
    let recovered = engine.tick(
        &[
            sample_conn(1, IP, ConnStatus::Ready),
            sample_conn(2, IP, ConnStatus::Ready),
        ],
        3_000,
    );
    assert!(
        !engine.server_conn_warn(ip),
        "recovery must clear the warning"
    );
    let closed: Vec<_> = [up, dropped, recovered]
        .into_iter()
        .flat_map(|tick| tick.closed)
        .filter(|e| e.axis == WarnAxis::Unreachable)
        .collect();
    assert_eq!(closed.len(), 1);
    assert_eq!(closed[0].server_ip, Some(ip));
    assert!(closed[0].end_ms.is_some());
}

/// A SINGLE-core server whose only core drops (was Ready, now down) must warn — the full-outage case
/// the old "needs a surviving ready core" rule missed.
#[test]
fn solo_core_drop_warns_connectivity() {
    let mut engine = CoreWarnEngine::default();
    let ip = IpAddr::V4(Ipv4Addr::from(IP));

    engine.tick(&[sample_conn(1, IP, ConnStatus::Ready)], 1_000);
    assert!(
        !engine.server_conn_warn(ip),
        "a lone ready core must not warn"
    );

    engine.tick(
        &[CoreSample {
            link_lost: true,
            ..sample_conn(1, IP, ConnStatus::Failed("lost".into()))
        }],
        2_000,
    );
    assert!(
        engine.server_conn_warn(ip),
        "the server's only core dropping must warn"
    );
}

/// Connectivity must NOT warn for a NEVER-connected core (Disconnected but never Ready, e.g. at
/// startup or intentionally off) or a core that is merely connecting.
#[test]
fn never_connected_or_connecting_does_not_warn_connectivity() {
    let mut engine = CoreWarnEngine::default();
    let ip = IpAddr::V4(Ipv4Addr::from(IP));

    engine.tick(
        &[
            sample_conn(1, IP, ConnStatus::Disconnected),
            sample_conn(2, IP, ConnStatus::Failed("down".into())),
        ],
        1_000,
    );
    assert!(
        !engine.server_conn_warn(ip),
        "a core that was never Ready is not a drop"
    );

    engine.tick(
        &[
            sample_conn(1, IP, ConnStatus::Ready),
            sample_conn(2, IP, ConnStatus::Connecting),
        ],
        2_000,
    );
    assert!(!engine.server_conn_warn(ip), "connecting is not a drop");
}

/// `latency_severity` is PURELY relative (a multiple of the baseline): no/zero baseline is `Normal`;
/// below the yellow multiple is `Normal`; at/above yellow is `Warning`; at/above red is `Critical` —
/// the multiple is the only test, so it fires the same on small and large pings.
#[test]
fn latency_severity_is_purely_relative() {
    // Default multipliers: yellow ×2 (num 200), red ×10 (num 1000).
    let sev = |v, b| latency_severity(v, b, 200, 1000);
    assert_eq!(sev(5000, None), LatencySeverity::Normal);
    assert_eq!(sev(5000, Some(0)), LatencySeverity::Normal);
    // 100 → 150 is ×1.5: below the yellow ×2.
    assert_eq!(sev(150, Some(100)), LatencySeverity::Normal);
    // 100 → 220 is ×2.2: yellow, under the ×10 critical.
    assert_eq!(sev(220, Some(100)), LatencySeverity::Warning);
    // 100 → 1000 is ×10: critical.
    assert_eq!(sev(1000, Some(100)), LatencySeverity::Critical);
    // A small ping obeys the same multiple: 20 → 50 (×2.5) is yellow.
    assert_eq!(sev(50, Some(20)), LatencySeverity::Warning);
    assert_eq!(sev(200, Some(20)), LatencySeverity::Critical);
}

/// A ping that spikes ABOVE the core's established baseline must open exactly one per-core ping
/// episode after the sustain window, and a return to baseline must close it with its peak retained.
#[test]
fn ping_spike_above_baseline_opens_then_closes_per_core_episode() {
    let mut engine = CoreWarnEngine::default();

    // Establish a low, stable baseline (~40 ms).
    let mut sec = seed_ping_baseline(&mut engine, 1, 4, 40);

    // One high sample is not yet a warning (needs the sustain window). 500 ms is well past ×10 of 40.
    let mut closed = engine
        .tick(&[sample_rtt(4, IP, Some(2000))], sec * 1000)
        .closed;
    sec += 1;
    assert!(!engine.core_ping_warn(4), "one spike second must not warn");

    // Stay high past the sustain threshold.
    for _ in 0..(LATENCY_SUSTAIN_SECS as i64 + 1) {
        closed.extend(
            engine
                .tick(&[sample_rtt(4, IP, Some(2000))], sec * 1000)
                .closed,
        );
        sec += 1;
    }
    assert!(engine.core_ping_warn(4), "sustained spike must warn");
    let open = engine.open_episodes();
    let ping_open: Vec<_> = open.iter().filter(|e| e.axis == WarnAxis::Ping).collect();
    assert_eq!(ping_open.len(), 1, "one ping episode open");
    assert_eq!(ping_open[0].core_id, Some(4), "keyed by its core");

    // Ping returns to its baseline.
    for _ in 0..3 {
        closed.extend(
            engine
                .tick(&[sample_rtt(4, IP, Some(40))], sec * 1000)
                .closed,
        );
        sec += 1;
    }
    assert!(
        !engine.core_ping_warn(4),
        "ping back at baseline must clear the warning"
    );
    let closed: Vec<_> = closed
        .into_iter()
        .filter(|e| e.axis == WarnAxis::Ping)
        .collect();
    assert_eq!(closed.len(), 1);
    assert!(closed[0].end_ms.unwrap() > closed[0].start_ms);
    assert!(closed[0].peak >= 300, "peak retains the spike RTT in ms");
}

/// A core whose ping is ALWAYS high (its baseline IS high) must never warn — the 20/60/200 ms case:
/// a stably-slow link is its own normal, not a spike.
#[test]
fn stable_high_ping_never_warns() {
    let mut engine = CoreWarnEngine::default();
    for sec in 1..=(LATENCY_SUSTAIN_SECS as i64 + 20) {
        engine.tick(&[sample_rtt(4, IP, Some(200))], sec * 1000);
    }
    assert!(
        !engine.core_ping_warn(4),
        "a constantly-high ping is the baseline, not a spike"
    );
    assert!(
        engine.open_episodes().is_empty(),
        "no ping episode opens for a stable baseline"
    );
}

/// A core→exchange latency spike above the core's baseline must open exactly one per-core exch-ping
/// episode after the sustain window.
#[test]
fn exch_spike_above_baseline_opens_episode() {
    let mut engine = CoreWarnEngine::default();

    // Fill the baseline window with a stable exchange latency (~120 ms).
    let mut sec = 1;
    for _ in 0..62 {
        engine.tick(&[sample_exch(4, IP, Some(120))], sec * 1000);
        sec += 1;
    }
    assert!(!engine.core_exch_warn(4), "at baseline must not warn");

    // Spike well past ×10 of 120 (and staying there as it enters the baseline), sustained.
    for _ in 0..(LATENCY_SUSTAIN_SECS as i64 + 1) {
        engine.tick(&[sample_exch(4, IP, Some(4000))], sec * 1000);
        sec += 1;
    }
    assert!(engine.core_exch_warn(4), "sustained exch spike must warn");
    let open = engine.open_episodes();
    let exch_open: Vec<_> = open
        .iter()
        .filter(|e| e.axis == WarnAxis::ExchPing)
        .collect();
    assert_eq!(exch_open.len(), 1, "one exch-ping episode open");
    assert_eq!(exch_open[0].core_id, Some(4), "keyed by its core");
    assert!(exch_open[0].peak >= 500, "peak retains the spike latency");
}

/// A core that drops offline but keeps its last (stale) high RTT reading must NOT keep raising a
/// ping warning — the detector only counts a Ready core's live round-trip.
#[test]
fn offline_core_does_not_ping_warn_on_stale_rtt() {
    let mut engine = CoreWarnEngine::default();

    // Establish a low baseline, then spike sustained while Ready → warns.
    let mut sec = seed_ping_baseline(&mut engine, 1, 4, 40);
    for _ in 0..(LATENCY_SUSTAIN_SECS as i64 + 1) {
        engine.tick(&[sample_rtt(4, IP, Some(2000))], sec * 1000);
        sec += 1;
    }
    assert!(
        engine.core_ping_warn(4),
        "sustained spike while Ready must warn first"
    );

    // The core disconnects but its last sample still carries the high RTT.
    let mut stale = sample_rtt(4, IP, Some(2000));
    stale.status = ConnStatus::Disconnected;
    engine.tick(&[stale], sec * 1000);
    assert!(
        !engine.core_ping_warn(4),
        "an offline core must not ping-warn on a stale round-trip"
    );
}

/// A disabled axis must record no episode and light no warning state, even under a sustained signal
/// that would otherwise fire — "off" means the engine ignores it entirely.
#[test]
fn disabled_axis_records_no_episode() {
    let mut engine = CoreWarnEngine::default();
    engine.set_enabled(WarnEnabled {
        cpu: false,
        mem: true,
        conn: true,
        ping: true,
        exch: true,
        api: true,
        api_quota: true,
    });
    let ip = IpAddr::V4(Ipv4Addr::from(IP));
    for sec in 1..=(CPU_SUSTAIN_SECS as i64 + 4) {
        tick_one(&mut engine, sec, 1, IP, Some(95), Some(500));
    }
    assert!(!engine.server_cpu_warn(ip), "a disabled axis must not warn");
    assert!(
        engine.open_episodes().is_empty(),
        "a disabled axis must open no episode"
    );
}

/// A core absent from a later tick is evicted from the rolling history (no stale accumulation).
#[test]
fn absent_core_is_evicted() {
    let mut engine = CoreWarnEngine::default();
    tick_one(&mut engine, 1, 9, IP, Some(40), Some(500));
    assert_eq!(engine.avg_cpu(9), (Some(40), Some(40)));
    // Next second the core is gone from the sample set.
    engine.tick(&[], 2000);
    assert_eq!(engine.avg_cpu(9), (None, None));
}

/// Build one Ready sample carrying a specific API-key day count (`None` = no key answer to judge).
fn sample_api(id: CoreId, ip: [u8; 4], api_days: Option<i32>) -> CoreSample {
    CoreSample {
        api_days,
        ..sample(id, ip, None, None)
    }
}

/// The API-key axis is a THRESHOLD, not a sustained measurement: it must fire on the very first
/// sample inside the horizon. Requiring a hold window here — the shape every other axis has — would
/// delay a warning whose input only moves once a day.
#[test]
fn an_expiring_key_warns_on_the_first_sample() {
    let mut engine = CoreWarnEngine::default();

    engine.tick(&[sample_api(1, IP, Some(3))], 1_000);

    assert!(
        engine.core_api_warn(1),
        "3 days is inside the 7-day default"
    );
    assert_eq!(engine.open_episodes().len(), 1);
}

/// A key with plenty of time left, and a key with NO expiration at all, must both stay silent. The
/// second is the dangerous one: moonproto reports it as zero days beside `is_known() == false`, so
/// a caller that reads the number alone would warn on every perpetual key forever.
#[test]
fn a_distant_or_perpetual_key_never_warns() {
    let mut engine = CoreWarnEngine::default();

    engine.tick(
        &[sample_api(1, IP, Some(60)), sample_api(2, IP, None)],
        1_000,
    );

    assert!(!engine.core_api_warn(1), "60 days is outside the horizon");
    assert!(!engine.core_api_warn(2), "no expiry is not an expiry today");
    assert!(engine.open_episodes().is_empty());
}

/// The worst moment of an expiring-key episode is its FEWEST days, so `peak` must fall, not climb.
/// Reusing the `max` rule every other axis has would record the day count the episode STARTED at
/// and permanently understate how close the key got.
#[test]
fn the_key_episode_records_its_lowest_day_count() {
    let mut engine = CoreWarnEngine::default();

    engine.tick(&[sample_api(1, IP, Some(5))], 1_000);
    engine.tick(&[sample_api(1, IP, Some(2))], 2_000);
    engine.tick(&[sample_api(1, IP, Some(4))], 3_000);

    let open = engine.open_episodes();
    assert_eq!(open.len(), 1, "one episode spanning all three ticks");
    assert_eq!(open[0].peak, 2, "the closest the key came to expiring");
    assert_eq!(open[0].axis, WarnAxis::ApiExpiry);
    assert_eq!(open[0].core_id, Some(1), "the key belongs to the core");
}

/// The column and this engine both read `days_left_at` of one stored expiry. A mirrored answer
/// is stored as the receipt plus N days, so a count above the horizon opens nothing, a count
/// inside the horizon warns with that count (not a clamped 0), and a genuinely past count still
/// warns with the unsigned peak at 0.
#[test]
fn a_forwarded_count_warns_only_inside_the_horizon() {
    let checked_ms = 1_700_000_000_000;
    let expiry_at = |days: i32| moon_core::session::ApiKeyExpiry {
        unlimited: false,
        known: true,
        days_left: Some(days),
        at_unix: Some(checked_ms / 1_000 + i64::from(days) * 86_400),
        checked_ms,
    };
    let above = expiry_at(API_EXPIRY_WARN_DAYS + 1)
        .days_left_at(checked_ms)
        .expect("a forwarded count");
    let inside = expiry_at(3).days_left_at(checked_ms).expect("three days");
    let past = expiry_at(-10)
        .days_left_at(checked_ms)
        .expect("already past");

    assert!(above > API_EXPIRY_WARN_DAYS);
    assert_eq!(inside, 3);
    assert_eq!(past, -10);

    let mut engine = CoreWarnEngine::default();
    engine.tick(&[sample_api(1, IP, Some(above))], checked_ms);
    assert!(
        !engine.core_api_warn(1),
        "above the horizon is not a warning"
    );
    assert!(engine.open_episodes().is_empty());

    engine.tick(&[sample_api(1, IP, Some(inside))], checked_ms + 1_000);
    assert!(engine.core_api_warn(1));
    assert_eq!(
        engine.open_episodes()[0].peak,
        3,
        "the remaining days, not 0"
    );

    engine.tick(&[sample_api(1, IP, Some(past))], checked_ms + 2_000);
    assert!(engine.core_api_warn(1));
    assert_eq!(
        engine.open_episodes()[0].peak,
        0,
        "a real negative count still clamps"
    );
}

/// An expired key reports a NEGATIVE day count; `peak` is unsigned, so it has to clamp rather than
/// wrap — a wrapped value would read as 65 000 days left on the row that matters most.
#[test]
fn an_expired_key_clamps_its_day_count() {
    let mut engine = CoreWarnEngine::default();

    engine.tick(&[sample_api(1, IP, Some(-12))], 1_000);

    let open = engine.open_episodes();
    assert!(engine.core_api_warn(1), "an expired key is still a warning");
    assert_eq!(open[0].peak, 0, "clamped, not wrapped");
}

/// Replacing the key clears the warning and closes the episode — the "stays on until replaced"
/// contract, seen from its end.
#[test]
fn replacing_the_key_closes_the_episode() {
    let mut engine = CoreWarnEngine::default();
    engine.tick(&[sample_api(1, IP, Some(2))], 1_000);
    assert!(engine.core_api_warn(1));

    let result = engine.tick(&[sample_api(1, IP, Some(365))], 2_000);

    assert!(!engine.core_api_warn(1));
    assert_eq!(result.closed.len(), 1, "the episode closed");
    assert_eq!(result.closed[0].axis, WarnAxis::ApiExpiry);
}

/// Build one Ready sample carrying a specific remaining API request quota (`None` = the core
/// publishes no quota, which every exchange but HyperLiquid does).
fn sample_quota(id: CoreId, ip: [u8; 4], api_quota: Option<u64>) -> CoreSample {
    CoreSample {
        api_quota,
        ..sample(id, ip, None, None)
    }
}

/// The quota axis is a threshold like the key above, so it fires on the first sample at or below
/// the floor. The boundary itself counts: a core sitting exactly ON the configured floor has
/// reached it, and an exclusive comparison would leave that core silent forever at 5000.
#[test]
fn an_exhausted_quota_warns_on_the_first_sample() {
    let mut engine = CoreWarnEngine::default();

    engine.tick(
        &[
            sample_quota(1, IP, Some(4_000)),
            sample_quota(2, IP, Some(5_000)),
        ],
        1_000,
    );

    assert!(
        engine.core_api_quota_warn(1),
        "4000 is under the 5000 floor"
    );
    assert!(engine.core_api_quota_warn(2), "exactly at the floor counts");
    assert_eq!(engine.open_episodes().len(), 2);
}

/// A healthy quota and a core that reports none must both stay silent. The second is the one that
/// matters: every non-HyperLiquid core reports `None`, so a warning derived from the absence would
/// light the whole fleet.
#[test]
fn a_healthy_or_absent_quota_never_warns() {
    let mut engine = CoreWarnEngine::default();

    engine.tick(
        &[
            sample_quota(1, IP, Some(1_065_447)),
            sample_quota(2, IP, None),
        ],
        1_000,
    );

    assert!(
        !engine.core_api_quota_warn(1),
        "a full quota is not a warning"
    );
    assert!(
        !engine.core_api_quota_warn(2),
        "no quota published is not an exhausted quota"
    );
    assert!(engine.open_episodes().is_empty());
}

/// Unlike an expiring key, a quota RECOVERS: a HyperLiquid address earns requests back with volume.
/// The warning must therefore clear on its own once the count climbs back over the floor, and the
/// episode must close — a rule copied from the key axis would leave it warning until a restart.
#[test]
fn a_recovering_quota_closes_its_episode() {
    let mut engine = CoreWarnEngine::default();
    engine.tick(&[sample_quota(1, IP, Some(900))], 1_000);
    assert!(engine.core_api_quota_warn(1));

    let result = engine.tick(&[sample_quota(1, IP, Some(20_000))], 2_000);

    assert!(!engine.core_api_quota_warn(1));
    assert_eq!(result.closed.len(), 1, "the episode closed");
    assert_eq!(result.closed[0].axis, WarnAxis::ApiQuota);
}

/// The worst moment of a quota episode is its SMALLEST count, so `peak` must fall like the key
/// axis and not climb like every measured one.
#[test]
fn the_quota_episode_records_its_lowest_count() {
    let mut engine = CoreWarnEngine::default();

    engine.tick(&[sample_quota(1, IP, Some(4_800))], 1_000);
    engine.tick(&[sample_quota(1, IP, Some(1_200))], 2_000);
    engine.tick(&[sample_quota(1, IP, Some(3_000))], 3_000);

    assert_eq!(engine.open_episodes()[0].peak, 1_200);
}

#[test]
fn sustained_reconnecting_opens_one_server_episode() {
    let mut engine = CoreWarnEngine::default();
    let ip = IpAddr::from(IP);
    engine.tick(&[sample_conn(1, IP, ConnStatus::Ready)], 1000);
    let mut down = sample_conn(1, IP, ConnStatus::Stage("reconnecting…".into()));
    down.link_lost = true;
    let first = engine.tick(std::slice::from_ref(&down), 6000);
    assert_eq!(first.opened, [WarnAxis::Unreachable]);
    assert!(engine.server_conn_warn(ip));
    down.status = ConnStatus::Stage("connecting…".into());
    down.ip = None;
    down.sys = Default::default();
    let retry = engine.tick(std::slice::from_ref(&down), 7000);
    assert!(retry.closed.is_empty());
    down.ip = Some(ip);
    let again = engine.tick(&[down], 14000);
    assert!(again.opened.is_empty());
    let up = engine.tick(&[sample_conn(1, IP, ConnStatus::Ready)], 15000);
    assert_eq!(up.closed.len(), 1);
}

#[test]
fn missing_health_immediately_releases_old_cpu_and_memory() {
    let mut engine = CoreWarnEngine::default();
    for tick in 1..=12 {
        engine.tick(
            &[
                sample(1, IP, Some(95), Some(100 * tick)),
                sample(2, IP, Some(20), Some(100)),
            ],
            i64::from(tick) * 1000,
        );
    }
    assert!(engine.server_cpu_warn(IP.into()));
    let mut down = sample_conn(1, IP, ConnStatus::Stage("reconnecting…".into()));
    down.sys = CoreSysStatus::default();
    let result = engine.tick(&[down, sample(2, IP, Some(20), Some(100))], 13000);
    assert!(!engine.server_cpu_warn(IP.into()));
    assert_eq!(engine.avg_cpu(1), (None, None));
    assert!(!engine.core_mem_warn(1));
    assert_eq!(
        result
            .rings
            .iter()
            .find(|r| matches!(r.subject, RingSubject::Server(_)))
            .unwrap()
            .cpu,
        20
    );
}

fn both_latencies(ms: u16) -> [CoreSample; 2] {
    [
        sample_rtt(1, IP, Some(u32::from(ms))),
        sample_exch(2, IP, Some(ms)),
    ]
}

#[test]
fn sustained_link_and_exchange_latency_keep_their_reference_for_an_hour() {
    let mut engine = CoreWarnEngine::default();
    for second in 1..=62 {
        engine.tick(&both_latencies(50), second * 1000);
    }
    for second in 63..=3662 {
        engine.tick(&both_latencies(500), second * 1000);
        assert_eq!(
            engine.core_ping_level(1),
            LatencySeverity::Critical,
            "second {second}"
        );
        assert_eq!(
            engine.core_exch_level(2),
            LatencySeverity::Critical,
            "second {second}"
        );
    }
    engine.tick(&both_latencies(500), 3663000);
    assert_eq!(engine.core_ping_level(1), LatencySeverity::Normal);
    assert_eq!(engine.core_exch_level(2), LatencySeverity::Normal);
}

#[test]
fn staggered_server_failures_are_one_sound_but_distinct_episodes() {
    let mut engine = CoreWarnEngine::default();
    let dropped = |id, ip| CoreSample {
        link_lost: true,
        ..sample_conn(id, ip, ConnStatus::Stage("reconnecting…".into()))
    };
    let first = engine.tick(&[dropped(1, IP)], 6000);
    assert!(engine.admit_sound(first.opened[0]));
    let next = engine.tick(&[dropped(1, IP), dropped(2, [10, 0, 0, 2])], 8000);
    assert!(!engine.admit_sound(next.opened[0]));
    assert_eq!(engine.open_episodes().len(), 2);
    assert!(engine.admit_sound(WarnAxis::Ping));
    engine.tick(&[], 9000);
    let later = engine.tick(&[dropped(1, IP)], 11000);
    assert!(engine.admit_sound(later.opened[0]));
}

#[test]
fn wall_clock_steps_do_not_stop_warnings_or_reverse_episode_time() {
    let mut engine = CoreWarnEngine::default();
    let dropped = || {
        vec![CoreSample {
            link_lost: true,
            ..sample_conn(1, IP, ConnStatus::Stage("reconnecting…".into()))
        }]
    };
    let first = engine.tick_with_samples(900000, 1000, dropped);
    assert_eq!(first.opened, [WarnAxis::Unreachable]);
    let second = engine.tick_with_samples(300000, 2000, dropped);
    assert!(!second.rings.is_empty());
    let finished =
        engine.tick_with_samples(301000, 3000, || vec![sample_conn(1, IP, ConnStatus::Ready)]);
    assert_eq!(finished.closed[0].start_ms, 900000);
    assert_eq!(finished.closed[0].end_ms, Some(902000));
}

#[test]
fn elevated_latency_survives_a_short_reconnect_and_clears_on_recovery() {
    for (ms, expected) in [
        (400, LatencySeverity::Warning),
        (500, LatencySeverity::Critical),
    ] {
        let mut engine = CoreWarnEngine::default();
        for sec in 1..=62 {
            engine.tick(&both_latencies(50), sec * 1000);
        }
        engine.set_enabled(WarnEnabled {
            ping: false,
            exch: false,
            ..Default::default()
        });
        for sec in 63..134 {
            engine.tick(&both_latencies(ms), sec * 1000);
        }
        assert!(!engine.core_ping_warn(1) && !engine.core_exch_warn(2));
        engine.set_enabled(WarnEnabled::default());
        engine.tick(&both_latencies(ms), 134000);
        assert_eq!(
            engine.core_ping_warn(1),
            expected == LatencySeverity::Critical
        );
        assert_eq!(
            engine.core_exch_warn(2),
            expected == LatencySeverity::Critical
        );
        assert_eq!(engine.core_ping_level(1), expected);
        assert_eq!(engine.core_exch_level(2), expected);
        engine.tick(
            &[
                sample_conn(1, IP, ConnStatus::Connecting),
                sample_conn(2, IP, ConnStatus::Connecting),
            ],
            135000,
        );
        assert!(!engine.core_ping_warn(1));
        assert!(!engine.core_exch_warn(2));
        engine.tick(&both_latencies(ms), 136000);
        assert_eq!(engine.core_ping_level(1), expected);
        assert_eq!(engine.core_exch_level(2), expected);
        engine.tick(&both_latencies(50), 137000);
        assert_eq!(engine.core_ping_level(1), LatencySeverity::Normal);
        assert_eq!(engine.core_exch_level(2), LatencySeverity::Normal);
    }
}

#[test]
fn latency_history_belongs_to_the_last_known_server() {
    for (ip, expected) in [
        (IP, LatencySeverity::Critical),
        ([10, 0, 0, 2], LatencySeverity::Normal),
    ] {
        let mut engine = CoreWarnEngine::default();
        let sample = |ip, ms| {
            let mut point = sample_rtt(5, ip, Some(ms));
            point.sys.order_api_latency_ms = Some(ms as u16);
            point
        };
        for sec in 1..=62 {
            engine.tick(&[sample(IP, 50)], sec * 1000);
        }
        engine.tick(&[sample(IP, 500)], 63000);
        let mut unknown = sample_conn(5, IP, ConnStatus::Connecting);
        unknown.ip = None;
        unknown.sys = Default::default();
        engine.tick(&[unknown], 64000);
        engine.tick(&[sample(ip, 500)], 65000);
        assert_eq!(engine.core_ping_level(5), expected);
        assert_eq!(engine.core_exch_level(5), expected);
    }
}
