//! The line a path follows: through its points, bent smoothly if it's
//! curved. It's where paths are drawn, what blocks light and sight, and
//! what closes rooms off.

use glam::Vec2;

use crate::PathElement;

/// Samples per segment when smoothing paths.
pub const PATH_SUBDIVISIONS: usize = 8;

/// A path's centerline in world space, smoothed if it's curved.
pub fn path_centerline(p: &PathElement) -> Vec<Vec2> {
    let world = p.transform.apply_all(&p.points);
    if p.smoothness > 0.0 {
        smooth_curve(&world, p.closed, p.smoothness)
    } else {
        world
    }
}

/// A smooth curve through every point: cubic Béziers whose handles follow
/// the line between each point's neighbors, with each handle's length a share
/// of its own segment's length. A short segment between long ones (e.g. a
/// building outline's chamfered corner) gets short handles, so the corner
/// rounds off inside the turn instead of overshooting into a loop, as in DD.
/// `smoothness` (0..1) scales the handles; 0 is the bare polyline.
pub fn smooth_curve(points: &[Vec2], closed: bool, smoothness: f32) -> Vec<Vec2> {
    let mut points = points.to_vec();
    points.dedup_by(|a, b| a.distance_squared(*b) < 1e-6);
    let n = points.len();
    if n < 3 {
        return points;
    }
    let at = |i: isize| -> Vec2 {
        if closed {
            points[i.rem_euclid(n as isize) as usize]
        } else {
            points[i.clamp(0, n as isize - 1) as usize]
        }
    };
    // Matches uniform Catmull-Rom when points are evenly spaced.
    let k = smoothness.clamp(0.0, 1.0) / 3.0;
    let tangent = |i: isize| (at(i + 1) - at(i - 1)).normalize_or_zero();
    let segments = if closed { n } else { n - 1 };
    let mut out = Vec::with_capacity(segments * PATH_SUBDIVISIONS + 1);
    for s in 0..segments as isize {
        let (p1, p2) = (at(s), at(s + 1));
        let handle = p1.distance(p2) * k;
        let c1 = p1 + tangent(s) * handle;
        let c2 = p2 - tangent(s + 1) * handle;
        for j in 0..PATH_SUBDIVISIONS {
            let t = j as f32 / PATH_SUBDIVISIONS as f32;
            let mt = 1.0 - t;
            out.push(
                p1 * (mt * mt * mt)
                    + c1 * (3.0 * mt * mt * t)
                    + c2 * (3.0 * mt * t * t)
                    + p2 * (t * t * t),
            );
        }
    }
    out.push(if closed { points[0] } else { points[n - 1] });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smooth_curve_passes_through_points() {
        let pts = [Vec2::ZERO, Vec2::new(100.0, 0.0), Vec2::new(100.0, 100.0)];
        let out = smooth_curve(&pts, false, 1.0);
        assert_eq!(out.len(), 2 * PATH_SUBDIVISIONS + 1);
        assert_eq!(out[0], pts[0]);
        assert!(out[PATH_SUBDIVISIONS].distance(pts[1]) < 1e-4);
        assert_eq!(*out.last().unwrap(), pts[2]);
    }

    /// A rectangle with small chamfered corners, like a building outline:
    /// the curve must stay inside its bounding box instead of looping out.
    #[test]
    fn smooth_curve_does_not_loop_at_chamfers() {
        let pts = [
            Vec2::new(0.0, 50.0),
            Vec2::new(50.0, 0.0),
            Vec2::new(1000.0, 0.0),
            Vec2::new(1050.0, 50.0),
            Vec2::new(1050.0, 1000.0),
            Vec2::new(1000.0, 1050.0),
            Vec2::new(50.0, 1050.0),
            Vec2::new(0.0, 1000.0),
        ];
        for p in smooth_curve(&pts, true, 1.0) {
            assert!(
                (-15.0..=1065.0).contains(&p.x) && (-15.0..=1065.0).contains(&p.y),
                "{p}"
            );
        }
    }
}
