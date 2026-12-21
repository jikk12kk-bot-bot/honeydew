//! Audio warping (0.0.38): warp markers pin points of a sample to new places in its stretched length, and the
//! load-time stretch ([`crate::drums::Stretching::warped`]) plays each stretch of audio between two markers faster or
//! slower so that it fits.
//!
//! A marker is (source, output): a point of the sample, as a fraction of its length, and where it plays, as a fraction
//! of the stretched length. The sample's start and end stay pinned at (0, 0) and (1, 1); between markers the time map
//! is a straight line. Markers are kept strictly in order on both sides, and no stretch between two of them plays
//! more than [`MOST`] times faster or slower than the sample's own stretch.

/// How much faster or slower a stretch between two markers may play than the whole sample's own stretch.
pub const MOST: f64 = 4.0;
/// The least room between two markers (and between a marker and an end), as a fraction of the length.
pub const GAP: f64 = 0.002;
/// The most markers a sample keeps.
pub const MARKERS: usize = 256;

/// `markers` with the pinned ends, as (source, output) knots in order: the ones out of order, too close or too steep
/// are left out, so that the time map always runs forward.
pub fn knots(markers: &[(f32, f32)]) -> Vec<(f64, f64)> {
    let fits = |(ls, lo): (f64, f64), (s, o): (f64, f64)| {
        let (ds, d_o) = (s - ls, o - lo);
        ds >= GAP && d_o >= GAP && d_o <= MOST * ds && ds <= MOST * d_o
    };
    let mut knots = vec![(0.0, 0.0)];
    for &(s, o) in markers.iter().take(MARKERS) {
        let (s, o) = (f64::from(s), f64::from(o));
        let last = *knots.last().unwrap_or(&(0.0, 0.0));
        if s.is_finite() && o.is_finite() && fits(last, (s, o)) {
            knots.push((s, o));
        }
    }
    // The last one must reach the end as well.
    while knots.len() > 1 && !fits(*knots.last().unwrap_or(&(0.0, 0.0)), (1.0, 1.0)) {
        knots.pop();
    }
    knots.push((1.0, 1.0));
    knots
}

/// Whether `markers` warp anything: some marker away from where the plain stretch has it.
pub fn warps(markers: &[(f32, f32)]) -> bool {
    knots(markers).iter().any(|&(s, o)| (s - o).abs() > 1e-6)
}

/// The source point (a fraction of the sample) that plays at `output` (a fraction of the stretched length), along
/// `knots` ([`knots`]); past either end the end segment's line goes on.
pub fn source_at(knots: &[(f64, f64)], output: f64) -> f64 {
    map(knots, output, |k| (k.1, k.0))
}

/// Where the source point `source` plays, the inverse of [`source_at`].
pub fn output_at(knots: &[(f64, f64)], source: f64) -> f64 {
    map(knots, source, |k| (k.0, k.1))
}

/// The piecewise-linear map through `knots` read as (from, to) by `pick`, at `x`.
fn map(knots: &[(f64, f64)], x: f64, pick: impl Fn((f64, f64)) -> (f64, f64)) -> f64 {
    if knots.len() < 2 {
        return x;
    }
    let at = |i: usize| pick(knots[i]);
    // The segment holding x, or the end one past either end.
    let i = (1..knots.len() - 1)
        .find(|&i| x < at(i).0)
        .unwrap_or(knots.len() - 1);
    let ((x0, y0), (x1, y1)) = (at(i - 1), at(i));
    if x1 - x0 <= 0.0 {
        return y0;
    }
    y0 + (x - x0) * (y1 - y0) / (x1 - x0)
}

/// Where marker `index` of `markers` may play: between its neighbours (or the ends), as far as [`knots`] lets it,
/// with its source point where it is. `None` for no such marker.
pub fn room(markers: &[(f32, f32)], index: usize) -> Option<(f64, f64)> {
    let &(s, _) = markers.get(index)?;
    let s = f64::from(s);
    let (ls, lo) = match index {
        0 => (0.0, 0.0),
        i => (f64::from(markers[i - 1].0), f64::from(markers[i - 1].1)),
    };
    let (rs, ro) =
        (markers.get(index + 1)).map_or((1.0, 1.0), |&(s, o)| (f64::from(s), f64::from(o)));
    let low = (lo + GAP)
        .max(lo + (s - ls) / MOST)
        .max(ro - MOST * (rs - s));
    let high = (ro - GAP)
        .min(lo + MOST * (s - ls))
        .min(ro - (rs - s) / MOST);
    (low <= high).then_some((low, high))
}

/// `markers` with a new one at `output` (a fraction of the stretched length), pinning the source point that plays
/// there now; in order. `None` where it does not fit ([`knots`]): too close to another marker or an end.
pub fn add(markers: &[(f32, f32)], output: f64) -> Option<Vec<(f32, f32)>> {
    let knots = knots(markers);
    if markers.len() >= MARKERS || !(GAP..=1.0 - GAP).contains(&output) {
        return None;
    }
    if (knots.iter()).any(|&(_, o)| (o - output).abs() < GAP) {
        return None;
    }
    let source = source_at(&knots, output);
    let mut out: Vec<(f32, f32)> = knots[1..knots.len() - 1]
        .iter()
        .map(|&(s, o)| (s as f32, o as f32))
        .collect();
    let at = out.partition_point(|&(_, o)| f64::from(o) < output);
    out.insert(at, (source as f32, output as f32));
    (knots_of(&out) == out.len()).then_some(out)
}

/// How many of `markers` [`knots`] keeps.
fn knots_of(markers: &[(f32, f32)]) -> usize {
    knots(markers).len() - 2
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_markers_map_straight_through() {
        let k = knots(&[]);
        assert_eq!(k, [(0.0, 0.0), (1.0, 1.0)]);
        assert_eq!(source_at(&k, 0.3), 0.3);
        assert!(!warps(&[]));
    }

    #[test]
    fn a_marker_bends_the_map_both_ways() {
        // The middle of the sample plays at a quarter of the length.
        let k = knots(&[(0.5, 0.25)]);
        assert!((source_at(&k, 0.25) - 0.5).abs() < 1e-9);
        assert!((source_at(&k, 0.125) - 0.25).abs() < 1e-9);
        assert!((output_at(&k, 0.75) - 0.625).abs() < 1e-9);
        assert!(warps(&[(0.5, 0.25)]));
        // Past the end the last line goes on.
        assert!((source_at(&k, 1.5) - 1.333_333_333).abs() < 1e-6);
    }

    #[test]
    fn markers_out_of_order_or_too_steep_are_left_out() {
        assert_eq!(knots(&[(0.5, 0.5), (0.4, 0.6)]).len(), 3);
        assert_eq!(knots(&[(0.5, 0.05)]).len(), 2, "ten times faster");
        assert_eq!(knots(&[(f32::NAN, 0.5)]).len(), 2);
    }

    #[test]
    fn a_new_marker_pins_what_plays_there_and_room_keeps_the_map_forward() {
        let markers = add(&[(0.5, 0.25)], 0.5).unwrap();
        assert_eq!(markers.len(), 2);
        assert_eq!(markers[1].1, 0.5);
        assert!((f64::from(markers[1].0) - 2.0 / 3.0).abs() < 1e-6);
        assert!(add(&markers, 0.5005).is_none(), "on top of one");
        let (low, high) = room(&markers, 0).unwrap();
        assert!(low > 0.0 && high < 0.5 && low <= 0.25 && 0.25 <= high);
        let moved = [(markers[0].0, (high - 1e-4) as f32), markers[1]];
        assert_eq!(knots(&moved).len(), 4);
    }
}
