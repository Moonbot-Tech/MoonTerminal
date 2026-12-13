use std::collections::HashMap;

use super::*;

/// An absent offset history uses identity conversion in the selected display zone.
#[test]
fn absent_history_is_a_valid_identity_axis() {
    let history = std::iter::empty::<Result<_, &'static str>>();
    let axis =
        ReportAxis::try_from_history(history, jiff::tz::TimeZone::get("Europe/Warsaw").unwrap())
            .unwrap();
    assert_eq!(
        *axis.zone(),
        jiff::tz::TimeZone::get("Europe/Warsaw").unwrap()
    );
    assert_eq!(axis.offset_secs(17, 100), None);
    assert_eq!(axis.to_utc(100, 17), 100);
}

/// Segment keys include the core UID, so different cores may adopt offsets at the same instant.
#[test]
fn valid_history_keeps_segments_for_each_core() {
    let history: [Result<_, ()>; 3] = [
        Ok((17, 100, -3_600)),
        Ok((18, 100, 7_200)),
        Ok((17, 200, 3_600)),
    ];
    let axis = ReportAxis::try_from_history(history, TimeZone::UTC).unwrap();
    assert_eq!(axis.offset_secs(17, 199), Some(-3_600));
    assert_eq!(axis.offset_secs(17, 200), Some(3_600));
    assert_eq!(axis.offset_secs(18, 200), Some(7_200));
}

/// A read error after a valid segment must not yield a partial or empty axis.
#[test]
fn unreadable_history_rejects_the_entire_axis() {
    let history = [Ok((17, 100, 3_600)), Err("failed to decode row")];
    assert_eq!(
        ReportAxis::try_from_history(history, TimeZone::UTC),
        Err(OffsetHistoryError::Unreadable("failed to decode row"))
    );
}

/// Duplicate and descending keys for one core must fail instead of being sorted or dropped.
#[test]
fn bad_history_rejects_non_ascending_segment_keys() {
    for bad_start in [100, 99] {
        let history: [Result<_, ()>; 3] = [
            Ok((17, 100, 3_600)),
            Ok((18, 100, 3_600)),
            Ok((17, bad_start, 3_600)),
        ];
        assert_eq!(
            ReportAxis::try_from_history(history, TimeZone::UTC),
            Err(OffsetHistoryError::InvalidSegment(
                OffsetSegmentError::NonAscendingSegment
            ))
        );
    }
}

/// A stored offset outside the model's representation or zone band fails the whole read.
#[test]
fn bad_history_rejects_invalid_offsets() {
    for (offset, error) in [
        (i64::MAX, OffsetSegmentError::OffsetDoesNotFit),
        (
            i64::from(MAX_OFFSET_SECS) + 1,
            OffsetSegmentError::OffsetOutsideZoneBand,
        ),
    ] {
        let history: [Result<_, ()>; 1] = [Ok((17, 100, offset))];
        assert_eq!(
            ReportAxis::try_from_history(history, TimeZone::UTC),
            Err(OffsetHistoryError::InvalidSegment(error))
        );
    }
}

/// `ReportAxis::identity_core_local` -- adding a default offset or display-zone conversion would
/// shift a replicated timestamp away from the wall clock MoonBot itself reports.
#[test]
fn identity_axis_keeps_core_local_seconds_and_uses_utc() {
    let axis = ReportAxis::identity_core_local();
    let stored = 1_700_000_123;

    assert_eq!(axis.to_utc(stored, 41), stored);
    assert_eq!(axis.from_utc(stored, 41), stored);
    assert_eq!(*axis.zone(), jiff::tz::TimeZone::UTC);
}

/// `ReportAxis::offset_secs` -- coalescing an unmeasured core with a measured UTC core would make
/// the diagnosis surface claim that an unknown server is known to run on UTC.
#[test]
fn offset_lookup_distinguishes_unmeasured_from_measured_utc() {
    let axis = ReportAxis::from_measured(
        HashMap::from([(
            7,
            vec![OffsetSegment {
                from_utc: 0,
                offset_secs: 0,
            }],
        )]),
        jiff::tz::TimeZone::UTC,
    );

    assert_eq!(axis.offset_secs(6, 10), None);
    assert_eq!(axis.offset_secs(7, 10), Some(0));
}

/// `ReportAxis::is_utc_identity` -- treating one retained non-zero segment as identity lets the
/// Summary stream sort that core on raw local time, while treating an empty, measured-zero, or
/// invalid-only axis as shifted pays for a scalar sort whose key is identical to `closedate`.
#[test]
fn utc_identity_requires_every_retained_segment_to_be_zero() {
    let empty = ReportAxis::identity_core_local();
    let measured_zero = ReportAxis::from_measured(
        HashMap::from([(
            1,
            vec![OffsetSegment {
                from_utc: 10,
                offset_secs: 0,
            }],
        )]),
        jiff::tz::TimeZone::get("Europe/Warsaw").unwrap(),
    );
    let historical_mixed = ReportAxis::from_measured(
        HashMap::from([(
            1,
            vec![
                OffsetSegment {
                    from_utc: 10,
                    offset_secs: 0,
                },
                OffsetSegment {
                    from_utc: 20,
                    offset_secs: 3_600,
                },
            ],
        )]),
        jiff::tz::TimeZone::UTC,
    );
    let invalid_only = ReportAxis::from_measured(
        HashMap::from([(
            3,
            vec![OffsetSegment {
                from_utc: 30,
                offset_secs: MAX_OFFSET_SECS + 1,
            }],
        )]),
        jiff::tz::TimeZone::UTC,
    );

    assert!(empty.is_utc_identity());
    assert!(measured_zero.is_utc_identity());
    assert!(!historical_mixed.is_utc_identity());
    assert!(invalid_only.is_utc_identity());
}

/// `ReportAxis::offset_secs` -- letting a pre-observation timestamp fall through instead of using
/// the earliest segment loses the correction for older rows and shifts their report times.
#[test]
fn segment_selection_uses_earliest_exact_boundary_and_latest_segments() {
    let axis = ReportAxis::from_measured(
        HashMap::from([(
            9,
            vec![
                OffsetSegment {
                    from_utc: 100,
                    offset_secs: 3_600,
                },
                OffsetSegment {
                    from_utc: 200,
                    offset_secs: 7_200,
                },
            ],
        )]),
        jiff::tz::TimeZone::UTC,
    );

    assert_eq!(axis.offset_secs(9, 99), Some(3_600));
    assert_eq!(axis.offset_secs(9, 100), Some(3_600));
    assert_eq!(axis.offset_secs(9, 200), Some(7_200));
    assert_eq!(axis.offset_secs(9, 201), Some(7_200));
}

/// `ReportAxis::from_measured` -- retaining an impossible clock offset lets a broken measurement
/// move report history by more than any real time zone instead of safely ignoring it.
#[test]
fn measured_segments_are_sorted_and_invalid_offsets_are_dropped() {
    let axis = ReportAxis::from_measured(
        HashMap::from([(
            3,
            vec![
                OffsetSegment {
                    from_utc: 300,
                    offset_secs: 3_600,
                },
                OffsetSegment {
                    from_utc: 400,
                    offset_secs: MAX_OFFSET_SECS + 1,
                },
                OffsetSegment {
                    from_utc: 100,
                    offset_secs: -3_600,
                },
            ],
        )]),
        jiff::tz::TimeZone::UTC,
    );

    assert_eq!(axis.offset_secs(3, 50), Some(-3_600));
    assert_eq!(axis.offset_secs(3, 300), Some(3_600));
    assert_eq!(axis.offset_secs(3, 400), Some(3_600));
}

/// `ReportAxis::to_utc` and `ReportAxis::from_utc` -- using opposite signs in either conversion
/// makes date windows miss the report rows that belong to the selected core-local period.
#[test]
fn measured_offset_conversions_round_trip() {
    let axis = ReportAxis::from_measured(
        HashMap::from([(
            12,
            vec![OffsetSegment {
                from_utc: 0,
                offset_secs: 19_800,
            }],
        )]),
        jiff::tz::TimeZone::UTC,
    );
    let true_utc = 1_700_010_000;

    let core_local = axis.from_utc(true_utc, 12);
    assert_eq!(core_local, true_utc + 19_800);
    assert_eq!(axis.to_utc(core_local, 12), true_utc);
}

/// `ReportAxis::groups` -- grouping by input position or treating unknown offsets as a separate
/// state makes per-core window predicates diverge and can exclude rows from a shared report.
#[test]
fn groups_share_offsets_use_zero_for_unknown_and_preserve_input_order() {
    let axis = ReportAxis::from_measured(
        HashMap::from([
            (
                1,
                vec![OffsetSegment {
                    from_utc: 0,
                    offset_secs: 3_600,
                }],
            ),
            (
                2,
                vec![OffsetSegment {
                    from_utc: 0,
                    offset_secs: 3_600,
                }],
            ),
            (
                3,
                vec![OffsetSegment {
                    from_utc: 0,
                    offset_secs: -18_000,
                }],
            ),
        ]),
        jiff::tz::TimeZone::UTC,
    );

    assert_eq!(
        axis.groups(&[3, 1, 4, 2], 1_700_000_000),
        vec![(-18_000, vec![3]), (3_600, vec![1, 2]), (0, vec![4])]
    );
}

/// `ReportAxis::measured_groups` -- returning groups in the `HashMap`'s own iteration order
/// instead of sorted by offset makes the SQL an unbounded read builds reshuffle branch order
/// between two runs holding the exact same measurements, which is indistinguishable from a real
/// data change to anything diffing that SQL, and unsorted per-group core lists would do the same
/// to each branch's own `core_uid IN (...)` list.
#[test]
fn measured_groups_orders_by_offset_then_by_core_within_each_group() {
    let axis = ReportAxis::from_measured(
        HashMap::from([
            (
                30,
                vec![OffsetSegment {
                    from_utc: 0,
                    offset_secs: -18_000,
                }],
            ),
            (
                10,
                vec![OffsetSegment {
                    from_utc: 0,
                    offset_secs: 3_600,
                }],
            ),
            (
                20,
                vec![OffsetSegment {
                    from_utc: 0,
                    offset_secs: 3_600,
                }],
            ),
        ]),
        jiff::tz::TimeZone::UTC,
    );

    assert_eq!(
        axis.measured_groups(1_700_000_000),
        vec![(-18_000, vec![30]), (3_600, vec![10, 20])],
        "groups must be ordered by offset ascending, and each group's cores ascending by uid, \
         regardless of the HashMap's own iteration order"
    );
}

/// `ReportAxis::measured_cores` -- an unbounded read's catch-all branch excludes exactly this
/// list, so an unsorted or incomplete result either lets a measured core fall through to the
/// identity catch-all (silently un-correcting its rows) or excludes a core that was never
/// measured at all.
#[test]
fn measured_cores_lists_every_measured_core_uid_ascending() {
    let axis = ReportAxis::from_measured(
        HashMap::from([
            (
                40,
                vec![OffsetSegment {
                    from_utc: 0,
                    offset_secs: 3_600,
                }],
            ),
            (
                5,
                vec![OffsetSegment {
                    from_utc: 0,
                    offset_secs: -3_600,
                }],
            ),
        ]),
        jiff::tz::TimeZone::UTC,
    );

    assert_eq!(axis.measured_cores(), vec![5, 40]);
}

/// `ReportAxis::shift_bound` -- adding the offset in the wrong direction (subtracting instead of
/// adding) makes a WINDOW BOUND move opposite to how a core's own local clock reads relative to
/// UTC, so a period boundary is compared against the wrong core-local instant: an ahead-of-UTC
/// core's rows near the edge would be wrongly excluded, and a behind-of-UTC core's wrongly
/// included, or vice versa depending on the boundary side.
///
/// Independent oracle: the expected core-local value is the plain arithmetic sum, spelled out
/// with a literal rather than by calling `shift_bound` a second time.
#[test]
fn shift_bound_adds_the_offset_to_move_a_true_utc_bound_into_core_local_terms() {
    let true_utc = 1_700_010_000i64;

    assert_eq!(ReportAxis::shift_bound(true_utc, 3_600), 1_700_013_600);
    assert_eq!(ReportAxis::shift_bound(true_utc, -3_600), 1_700_006_400);
}

/// `report_axis.rs:ReportAxis::to_utc_ms` -- replacing Euclidean splitting with `/` and `%`,
/// or dropping the millisecond scale after offset conversion, puts pre-epoch or skewed-core chart
/// marks on a different instant from the one the core reported.
#[test]
fn millisecond_stamps_correct_the_seconds_axis_once_and_preserve_the_remainder() {
    let axis = ReportAxis::from_measured(
        HashMap::from([
            (
                7,
                vec![OffsetSegment {
                    from_utc: 0,
                    offset_secs: 10_800,
                }],
            ),
            (
                9,
                vec![
                    OffsetSegment {
                        from_utc: -1,
                        offset_secs: 10_800,
                    },
                    OffsetSegment {
                        from_utc: 0,
                        offset_secs: 0,
                    },
                ],
            ),
        ]),
        jiff::tz::TimeZone::UTC,
    );

    assert_eq!(axis.to_utc_ms(1_700_000_000_766, 7), 1_699_989_200_766);
    assert_eq!(
        axis.stamp_to_utc_ms(ReportStamp::Seconds(1_700_000_000), 7),
        1_699_989_200_000
    );
    assert_eq!(
        axis.stamp_to_utc_ms(ReportStamp::Millis(1_700_000_000_766), 7),
        1_699_989_200_766
    );
    assert_eq!(axis.to_utc_ms(-1, 9), -10_800_001);
    assert_eq!(axis.to_utc_ms(1_700_000_000_766, 8), 1_700_000_000_766);
}

/// `report_axis.rs:ReportStamp::resolve` -- accepting `CloseDateMs = 0` as milliseconds
/// would draw an open trade's exit at 1970, while rejecting a positive millisecond loses the
/// exact chart timestamp the core supplied.
#[test]
fn report_stamp_prefers_only_positive_millisecond_values() {
    assert_eq!(
        ReportStamp::resolve(100, Some(100_766)),
        ReportStamp::Millis(100_766)
    );
    assert_eq!(ReportStamp::resolve(100, None), ReportStamp::Seconds(100));
    assert_eq!(
        ReportStamp::resolve(100, Some(0)),
        ReportStamp::Seconds(100)
    );
    assert_eq!(
        ReportStamp::resolve(100, Some(-5)),
        ReportStamp::Seconds(100)
    );
}

/// A new live measurement must leave the historical file's earlier rows on their original clock.
#[test]
fn live_observation_keeps_historical_offsets() {
    let mut axis = ReportAxis::identity_core_local();
    axis.observe(
        7,
        OffsetSegment {
            from_utc: 10,
            offset_secs: 7200,
        },
    );
    axis.observe(
        7,
        OffsetSegment {
            from_utc: 1_000_000,
            offset_secs: 10_800,
        },
    );
    assert_eq!(axis.to_utc(500_000, 7), 492_800);
    assert_eq!(axis.from_utc(1_200_000, 7), 1_210_800);
}
