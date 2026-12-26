use super::*;
use crate::fetch::bulk::tests::tick;

type Parts = Vec<(Vec<Row>, i64)>;

/// Put trades through a buffer of `window` and return the parts; the price tells them apart. They
/// have no numbers: the order within a millisecond is the file's own.
fn parts(times: &[i64], window: usize, end: i64) -> Result<Parts, Halt> {
    let temp = tempfile::tempdir().unwrap();
    let mut order = Order::new(temp.path(), window);
    let mut parts = Vec::new();
    let mut out = |rows: &[Row], through: i64| {
        parts.push((rows.to_vec(), through));
        Ok(())
    };
    for (at, &ms) in times.iter().enumerate() {
        let price = at as f32;
        let tick = Tick { price, ..tick(ms) };
        order.push(Row { id: None, tick }, &mut out)?;
    }
    order.finish(end, &mut out)?;
    Ok(parts)
}

/// Check what every order owes, and return the trades one after another as (time, place in the file).
fn whole(parts: &Parts, end: i64) -> Vec<(i64, usize)> {
    let mut before = i64::MIN;
    for (rows, through) in parts {
        let fits = |row: &Row| ms(row) > before && ms(row) <= *through;
        assert!(rows.iter().all(fits));
        before = *through;
    }
    assert_eq!(before, end);
    let rows = parts.iter().flat_map(|part| &part.0);
    rows.map(|row| (ms(row), row.tick.price as usize)).collect()
}

/// A file in order passes in parts, none of them the whole of it and none cutting a millisecond.
#[test]
fn a_file_in_order_passes_through() {
    let times: Vec<i64> = (0..100).map(|n| n / 3).collect();
    let parts = parts(&times, 8, 50).unwrap();
    assert!(parts.len() > 5 && parts.iter().all(|part| part.0.len() <= 24));
    let want: Vec<_> = times.iter().copied().zip(0..).collect();
    assert_eq!(whole(&parts, 50), want);
}

/// A backwards file comes out forwards, trades of one millisecond turned around with it, whether
/// it fits the buffer or not.
#[test]
fn a_backwards_file_is_turned_around() {
    for count in [1, 4, 15, 16, 17, 100, 1_000, 20_000] {
        let times: Vec<i64> = (0..count).rev().map(|n| n / 3).collect();
        let parts = parts(&times, 8 + count as usize / 100, 9_000).unwrap();
        let want: Vec<_> = (0..count)
            .map(|n| (n / 3, (count - 1 - n) as usize))
            .collect();
        assert!(whole(&parts, 9_000) == want, "{count}");
    }
}

/// A step back within the reach of the buffer is mended; one beyond it is not passed over.
#[test]
fn a_step_back_is_mended_or_told() {
    let step = |back: i64| (0..60).chain(60 - back..120).collect::<Vec<i64>>();
    let times = step(6);
    let mut want: Vec<_> = times.iter().copied().zip(0..).collect();
    want.sort();
    assert_eq!(whole(&parts(&times, 8, 200).unwrap(), 200), want);
    assert!(matches!(parts(&step(40), 8, 200), Err(Halt::Damaged(_))));
    // Of a backwards file nothing is let out before all of it is known.
    let backwards: Vec<i64> = step(40).into_iter().rev().collect();
    let got = whole(&parts(&backwards, 8, 200).unwrap(), 200);
    assert!(got.len() == backwards.len() && got.is_sorted_by_key(|of| of.0));
}

/// A millisecond of more trades than the buffer holds is still one.
#[test]
fn a_crowded_millisecond_stays_whole() {
    for back in [false, true] {
        let mut times = [vec![1, 2, 3], vec![4; 50], vec![5; 9], vec![6, 7]].concat();
        if back {
            times.reverse();
        }
        let parts = parts(&times, 8, 9).unwrap();
        assert_eq!(whole(&parts, 9).len(), times.len());
    }
}

/// The exchange's numbers put a millisecond in order, whichever way the file runs, and come back
/// from the temporary file as they went.
#[test]
fn numbers_order_a_millisecond() {
    let temp = tempfile::tempdir().unwrap();
    for ids in [(1..200).rev().collect::<Vec<u64>>(), (1..200).collect()] {
        let mut order = Order::new(temp.path(), 8);
        let mut got = Vec::new();
        let mut out = |rows: &[Row], _: i64| {
            got.extend(rows.iter().map(|row| row.id.unwrap()));
            Ok(())
        };
        // Neighbours have changed places.
        for &id in ids.chunks(2).flat_map(|pair| pair.iter().rev()) {
            let tick = tick(id as i64 / 5);
            order.push(Row { id: Some(id), tick }, &mut out).unwrap();
        }
        order.finish(100, &mut out).unwrap();
        assert_eq!(got, (1..200).collect::<Vec<_>>());
    }
}

/// Nothing is left where the temporary file was, not even while it is in use.
#[test]
fn the_temporary_file_leaves_no_trace() {
    let temp = tempfile::tempdir().unwrap();
    let place = temp.path().join("made for it");
    let mut order = Order::new(&place, 8);
    for ms in (0..100).rev() {
        let tick = tick(ms);
        order
            .push(Row { id: None, tick }, &mut |_, _| Ok(()))
            .unwrap();
    }
    assert!(order.spill.is_some());
    drop(order);
    assert_eq!(std::fs::read_dir(&place).unwrap().count(), 0);
}
