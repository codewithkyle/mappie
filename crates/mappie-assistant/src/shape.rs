//! The boxes things take up, turned any way.

use glam::Vec2;

/// A box on the map, in world units.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Block {
    pub center: Vec2,
    /// Half its size along its own axes.
    pub half: Vec2,
    /// Clockwise, in radians.
    pub rotation: f32,
}

impl Block {
    /// `v`, a direction on the map, along the box's own axes.
    pub fn local(&self, v: Vec2) -> Vec2 {
        Vec2::from_angle(-self.rotation).rotate(v)
    }

    /// `v`, along the box's own axes, as a direction on the map.
    pub fn world(&self, v: Vec2) -> Vec2 {
        Vec2::from_angle(self.rotation).rotate(v)
    }

    pub fn area(&self) -> f32 {
        self.half.x * self.half.y
    }

    /// How far `p` is from it, negative inside.
    pub fn distance(&self, p: Vec2) -> f32 {
        let out = self.local(p - self.center).abs() - self.half;
        out.max(Vec2::ZERO).length() + out.max_element().min(0.0)
    }

    /// How far it reaches from its middle along `d`.
    pub fn reach(&self, d: Vec2) -> f32 {
        self.local(d).abs().dot(self.half)
    }

    /// Roughly the space between it and `other`.
    pub fn gap(&self, other: &Self) -> f32 {
        let towards = (self.center - other.center).normalize_or_zero();
        self.distance(other.center) - other.reach(towards)
    }

    /// Whether they overlap by more than `slack`.
    pub fn overlaps(&self, other: &Self, slack: f32) -> bool {
        let off = other.center - self.center;
        [self, other].into_iter().all(|b| {
            [Vec2::X, Vec2::Y].into_iter().all(|axis| {
                let axis = b.world(axis);
                self.reach(axis) + other.reach(axis) - off.dot(axis).abs() > slack
            })
        })
    }

    /// Points along its edge, no more than `step` apart, corners included.
    pub fn edge(&self, step: f32) -> impl Iterator<Item = Vec2> + '_ {
        let h = self.half;
        let corners = [
            Vec2::new(-h.x, -h.y),
            Vec2::new(h.x, -h.y),
            Vec2::new(h.x, h.y),
            Vec2::new(-h.x, h.y),
        ];
        (0..4).flat_map(move |i| {
            let (a, b) = (corners[i], corners[(i + 1) % 4]);
            let n = (a.distance(b) / step).ceil().max(1.0) as usize;
            (0..n).map(move |k| self.center + self.world(a.lerp(b, k as f32 / n as f32)))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::FRAC_PI_4;

    fn block(x: f32, y: f32, rotation: f32) -> Block {
        Block {
            center: Vec2::new(x, y),
            half: Vec2::new(2.0, 1.0),
            rotation,
        }
    }

    #[test]
    fn turned_boxes_overlap_only_where_they_meet() {
        let a = block(0.0, 0.0, 0.0);
        assert!(a.overlaps(&block(3.0, 0.0, 0.0), 0.1));
        assert!(!a.overlaps(&block(3.95, 0.0, 0.0), 0.1), "within the slack");
        assert!(!a.overlaps(&block(0.0, 2.1, 0.0), 0.0));
        // Its corner points away, though the boxes around both overlap.
        assert!(!a.overlaps(&block(3.4, 2.0, -FRAC_PI_4), 0.0));
        assert!(a.overlaps(&block(2.4, 1.0, -FRAC_PI_4), 0.0));
        assert!((a.distance(Vec2::new(5.0, 5.0)) - 5.0).abs() < 1e-5);
        assert!(a.edge(0.5).all(|p| a.distance(p).abs() < 1e-5));
    }
}
