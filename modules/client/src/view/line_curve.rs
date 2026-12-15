//! Visible shape of an overhead line.
//!
//! The world route is a polyline through anchor points. Rendering, picking,
//! outlines and labels use the same sampled catenary between each pair of
//! support points, so the line always droops below its supports and everything
//! that follows the line agrees on where it is. This geometry has no electrical
//! meaning: line length and impedance still come from the world model.

use ccineud_common::math::Vec3;
use ccineud_util::math::Vec2;

/// Sag at midspan as a fraction of the horizontal span.
const SAG_RATIO: f32 = 0.04;
/// Shortest sampled span, in parts.
const MIN_SPAN_PARTS: usize = 8;
/// Longest sampled span, in parts.
const MAX_SPAN_PARTS: usize = 64;
/// Horizontal span per extra sample part, in metres.
const METRES_PER_PART: f32 = 0.5;
/// Horizontal distances at or below this are treated as a vertical span.
const VERTICAL_EPSILON: f32 = 1e-5;

/// Samples the visible catenary through the given support points.
///
/// Each consecutive pair of supports forms one span. The supports themselves
/// are kept exactly, and a span with no horizontal run stays a straight
/// segment. An empty route yields an empty curve.
pub(crate) fn overhead_curve(route: &[Vec3<f32>]) -> Vec<Vec3<f32>> {
    let Some(first) = route.first() else {
        return Vec::new();
    };
    let mut curve = vec![*first];
    for pair in route.windows(2) {
        if (pair[1] - pair[0]).length() <= VERTICAL_EPSILON {
            continue;
        }
        curve.extend(span_curve(pair[0], pair[1]).into_iter().skip(1));
    }
    curve
}

/// Samples one span. The horizontal run preserves both support elevations and
/// the catenary drops by [`SAG_RATIO`] of that run below the chord at midspan.
fn span_curve(from: Vec3<f32>, to: Vec3<f32>) -> Vec<Vec3<f32>> {
    let dx = to.x - from.x;
    let dy = to.y - from.y;
    let run = (dx * dx + dy * dy).sqrt();
    if !run.is_finite() || run <= VERTICAL_EPSILON {
        return vec![from, to];
    }
    let axis = Vec2::new(dx / run, dy / run);
    let slope = (to.z - from.z) / run;
    let target = slope * 0.5 - SAG_RATIO;

    // The midpoint elevation of a catenary through the two supports depends
    // monotonically on its dimensionless curvature `k`. Start where the shape
    // can already exceed the requested sag and bisect to the shape that meets
    // it exactly.
    let mut low = 0.0;
    let mut high = 1.0;
    while catenary_midpoint(high, slope) > target && high < 64.0 {
        high *= 2.0;
    }
    for _ in 0..40 {
        let middle = (low + high) * 0.5;
        if catenary_midpoint(middle, slope) > target {
            low = middle;
        } else {
            high = middle;
        }
    }
    let curvature = (low + high) * 0.5;
    let tension_scale = run / curvature;
    let half = curvature * 0.5;
    let shape = (slope * curvature / (2.0 * half.sinh())).asinh();
    let offset = half - shape;
    let base = offset.cosh();

    let parts = ((run / METRES_PER_PART).ceil() as usize).clamp(MIN_SPAN_PARTS, MAX_SPAN_PARTS);
    let mut points = Vec::with_capacity(parts + 1);
    for index in 0..=parts {
        if index == 0 {
            points.push(from);
            continue;
        }
        if index == parts {
            points.push(to);
            continue;
        }
        let t = index as f32 / parts as f32;
        let z = from.z + tension_scale * ((t * curvature - offset).cosh() - base);
        points.push(Vec3::new(
            from.x + axis.x * run * t,
            from.y + axis.y * run * t,
            z,
        ));
    }
    points
}

/// Elevation at midspan relative to the first support, divided by the
/// horizontal run, for a catenary of dimensionless curvature `k` whose support
/// elevation difference divided by the run is `slope`.
fn catenary_midpoint(k: f32, slope: f32) -> f32 {
    if k <= VERTICAL_EPSILON {
        return slope * 0.5;
    }
    let half = k * 0.5;
    let shape = (slope * k / (2.0 * half.sinh())).asinh();
    (shape.cosh() - (half - shape).cosh()) / k
}

#[cfg(test)]
mod tests {
    use ccineud_common::math::Vec3;

    use super::overhead_curve;

    #[test]
    fn an_equal_height_span_droops_to_the_requested_sag() {
        let curve = overhead_curve(&[Vec3::new(0.0, 0.0, 5.0), Vec3::new(10.0, 0.0, 5.0)]);
        assert_eq!(curve.first(), Some(&Vec3::new(0.0, 0.0, 5.0)));
        assert_eq!(curve.last(), Some(&Vec3::new(10.0, 0.0, 5.0)));
        let middle = curve[curve.len() / 2];
        assert!((middle.x - 5.0).abs() < 1e-3);
        assert!(
            (middle.z - 4.6).abs() < 2e-3,
            "midspan {middle:?} does not droop by 4% of the span"
        );
        assert!(curve.iter().all(|point| point.z <= 5.0001));
    }

    #[test]
    fn unequal_supports_keep_their_heights_and_droop_below_the_chord() {
        let curve = overhead_curve(&[Vec3::new(0.0, 0.0, 10.0), Vec3::new(12.0, 0.0, 14.0)]);
        assert_eq!(curve.last(), Some(&Vec3::new(12.0, 0.0, 14.0)));
        let middle = curve[curve.len() / 2];
        let chord_mid = 12.0;
        assert!(
            (chord_mid - middle.z - 0.48).abs() < 2e-3,
            "midspan {middle:?} does not droop by 4% of the horizontal span"
        );
    }

    #[test]
    fn adjacent_spans_share_their_support() {
        let supports = [
            Vec3::new(0.0, 0.0, 5.0),
            Vec3::new(5.0, 0.0, 5.0),
            Vec3::new(10.0, 0.0, 5.0),
        ];
        let curve = overhead_curve(&supports);
        assert!(
            curve.iter().any(|point| (point.x - 5.0).abs() < 1e-4
                && (point.y).abs() < 1e-4
                && (point.z - 5.0).abs() < 1e-4),
            "the shared support is missing from the sampled curve"
        );
        assert!(curve
            .windows(2)
            .all(|pair| (pair[1] - pair[0]).length() > 1e-4));
    }

    #[test]
    fn vertical_and_coincident_spans_stay_finite() {
        let vertical = overhead_curve(&[Vec3::new(1.0, 2.0, 3.0), Vec3::new(1.0, 2.0, 8.0)]);
        assert_eq!(
            vertical,
            vec![Vec3::new(1.0, 2.0, 3.0), Vec3::new(1.0, 2.0, 8.0)]
        );
        let coincident = overhead_curve(&[Vec3::new(1.0, 2.0, 3.0), Vec3::new(1.0, 2.0, 3.0)]);
        assert_eq!(coincident, vec![Vec3::new(1.0, 2.0, 3.0)]);
        assert!(vertical
            .iter()
            .chain(coincident.iter())
            .all(|point| point.x.is_finite() && point.y.is_finite() && point.z.is_finite()));
    }
}
