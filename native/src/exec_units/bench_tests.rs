//! Scale: the whole hour (picture -> world -> front -> operations -> allocation -> control) on
//! synthetic pictures of 50, 150, 300, 600 and 1,200 divisions, printed as microseconds per game
//! hour (`[units-bench]` lines). The assertion guards the curve's shape (no blow-up), not a
//! number: 1,200 divisions (24 times the divisions, 25 times the segments) may cost at most 80 times 50 divisions; a quadratic step would cost about 600 times.

use serde_json::json;

use super::lane::UnitsLane;
use super::synth;

fn per_hour(divisions: usize, hours: i64) -> (f64, f64) {
    let pairs = (divisions / 12).clamp(4, 120) as u32;
    let mut pic = synth::line_picture(pairs, divisions, 3.0);
    let mut lane = UnitsLane::default();
    // the first hour builds everything (allocation, map facts); then steady hours
    // thread CPU time: the lane's own cost, not the wait for a core in a full parallel test run
    let cpu = crate::phase::thread_cpu_us;
    let t = cpu();
    let first = lane.decide(&pic, &json!({}), &[]);
    let first_us = cpu().saturating_sub(t) as f64;
    let mut orders = first.orders.len();
    let t = cpu();
    for _ in 0..hours {
        pic.hour += 1;
        let r = lane.decide(&pic, &json!({}), &[]);
        orders += r.orders.len();
    }
    let steady = cpu().saturating_sub(t) as f64 / hours as f64;
    eprintln!(
        "[units-bench] divisions {divisions:5} segments-pairs {pairs:4} first hour {first_us:10.0} us, steady {steady:10.0} us per hour, orders {orders}"
    );
    (first_us, steady)
}

#[test]
fn scale_bench_prints_microseconds_per_hour() {
    let mut rows = Vec::new();
    for n in [50usize, 150, 300, 600, 1200] {
        rows.push((n, per_hour(n, 12)));
    }
    let (small, large) = (rows[0].1 .1.max(1.0), rows[4].1 .1);
    assert!(
        large / small < 80.0,
        "steady hour grows faster than the work: {rows:?}"
    );
}
