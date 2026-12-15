//! Plane geometry the whole editor shares: the document, the renderer and
//! the tools all ask the same few questions of points, lines and outlines.

use glam::Vec2;

/// How far `p` is from the segment `a`–`b`.
pub fn distance_to_segment(p: Vec2, a: Vec2, b: Vec2) -> f32 {
    let ab = b - a;
    let t = (p - a).dot(ab) / ab.length_squared().max(1e-12);
    p.distance(a + ab * t.clamp(0.0, 1.0))
}

/// The area `ring` encloses: positive when its points go clockwise as the
/// map is shown (y down), negative the other way round.
pub fn signed_area(ring: &[Vec2]) -> f32 {
    let n = ring.len();
    (0..n)
        .map(|i| ring[i].perp_dot(ring[(i + 1) % n]))
        .sum::<f32>()
        / 2.0
}

/// Whether `p` is inside the closed outline `ring`.
pub fn in_ring(ring: &[Vec2], p: Vec2) -> bool {
    in_rings(&[ring], p)
}

/// Whether `p` is inside `rings`, counting crossings, so a ring inside
/// another is a hole in it.
pub fn in_rings<R: AsRef<[Vec2]>>(rings: &[R], p: Vec2) -> bool {
    let mut inside = false;
    for ring in rings {
        let ring = ring.as_ref();
        for i in 0..ring.len() {
            let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
            if (a.y > p.y) != (b.y > p.y) && p.x < a.x + (p.y - a.y) / (b.y - a.y) * (b.x - a.x) {
                inside = !inside;
            }
        }
    }
    inside
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(min: f32, max: f32) -> Vec<Vec2> {
        vec![
            Vec2::splat(min),
            Vec2::new(max, min),
            Vec2::splat(max),
            Vec2::new(min, max),
        ]
    }

    #[test]
    fn distance_is_to_the_nearest_part_of_the_segment() {
        let (a, b) = (Vec2::ZERO, Vec2::new(10.0, 0.0));
        assert_eq!(distance_to_segment(Vec2::new(5.0, 3.0), a, b), 3.0);
        assert_eq!(distance_to_segment(Vec2::new(-4.0, 3.0), a, b), 5.0);
        assert_eq!(distance_to_segment(Vec2::new(13.0, 4.0), a, b), 5.0);
        // A segment with no length is a point.
        assert_eq!(distance_to_segment(Vec2::new(3.0, 4.0), a, a), 5.0);
        // A very short one still measures along itself.
        let short = Vec2::new(1e-4, 0.0);
        assert!(distance_to_segment(short, a, short) < 1e-6);
    }

    #[test]
    fn area_is_signed_by_which_way_round() {
        let ring = square(0.0, 4.0);
        assert_eq!(signed_area(&ring), 16.0);
        let back: Vec<Vec2> = ring.into_iter().rev().collect();
        assert_eq!(signed_area(&back), -16.0);
        assert_eq!(signed_area(&[]), 0.0);
    }

    #[test]
    fn a_ring_inside_another_is_a_hole() {
        let (outer, hole) = (square(0.0, 10.0), square(4.0, 6.0));
        assert!(in_ring(&outer, Vec2::splat(5.0)));
        assert!(!in_ring(&outer, Vec2::splat(11.0)));
        assert!(!in_rings(&[outer.clone(), hole], Vec2::splat(5.0)));
        assert!(in_rings(&[outer], Vec2::splat(2.0)));
        assert!(!in_rings::<Vec<Vec2>>(&[], Vec2::ZERO));
    }
}
