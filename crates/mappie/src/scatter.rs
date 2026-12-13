//! Making placed objects differ from each other, and spacing them along a
//! drag.

use glam::Vec2;

/// How an object can be turned at random.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Turn {
    Off,
    /// Quarter turns, for things that line up with the grid.
    Steps,
    Any,
}

/// How much objects differ from the settings they're placed with.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Variation {
    pub turn: Turn,
    /// How far size can stray either way, in percent.
    pub size: f32,
    pub flip: bool,
}

impl Default for Variation {
    fn default() -> Self {
        Self {
            turn: Turn::Off,
            size: 0.0,
            flip: false,
        }
    }
}

/// The dice for one object, rolled ahead so its preview is what lands.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Roll {
    /// 0..1.
    pub turn: f32,
    /// -1..1.
    pub size: f32,
    pub flip: bool,
}

impl Roll {
    pub fn new() -> Self {
        Self {
            turn: fastrand::f32(),
            size: fastrand::f32() * 2.0 - 1.0,
            flip: fastrand::bool(),
        }
    }
}

/// How an object is turned, sized and mirrored.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    /// Radians, clockwise.
    pub rotation: f32,
    pub scale: f32,
    pub mirror: bool,
}

impl Variation {
    /// Whether nothing is left to chance.
    pub fn is_off(&self) -> bool {
        self.turn == Turn::Off && self.size == 0.0 && !self.flip
    }

    /// `base` as changed by `roll`.
    pub fn apply(&self, base: Look, roll: Roll) -> Look {
        use std::f32::consts::{FRAC_PI_2, TAU};
        let turn = match self.turn {
            Turn::Off => 0.0,
            Turn::Steps => (roll.turn * 4.0).floor().min(3.0) * FRAC_PI_2,
            Turn::Any => roll.turn * TAU,
        };
        Look {
            rotation: (base.rotation + turn).rem_euclid(TAU),
            scale: base.scale * (1.0 + roll.size * self.size * 0.01),
            mirror: base.mirror != (self.flip && roll.flip),
        }
    }
}

/// A random offset up to `radius` from the center, even across the circle.
pub fn offset_within(radius: f32) -> Vec2 {
    Vec2::from_angle(fastrand::f32() * std::f32::consts::TAU) * radius * fastrand::f32().sqrt()
}

/// Marks off even steps along a path as it's drawn, starting at its start.
#[derive(Debug, Clone, Copy)]
pub struct Trail {
    spacing: f32,
    last: Vec2,
    /// How far past `last` the next step is.
    next: f32,
}

impl Trail {
    pub fn new(start: Vec2, spacing: f32) -> Self {
        Self {
            spacing,
            last: start,
            next: 0.0,
        }
    }

    /// Extends the path to `to`, returning the steps it passed.
    pub fn walk(&mut self, to: Vec2) -> Vec<Vec2> {
        let length = self.last.distance(to);
        let direction = (to - self.last).normalize_or_zero();
        let mut steps = Vec::new();
        while self.next <= length {
            steps.push(self.last + direction * self.next);
            self.next += self.spacing;
        }
        self.next -= length;
        self.last = to;
        steps
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::{FRAC_PI_2, PI};

    const BASE: Look = Look {
        rotation: FRAC_PI_2,
        scale: 2.0,
        mirror: false,
    };

    fn roll(turn: f32, size: f32, flip: bool) -> Roll {
        Roll { turn, size, flip }
    }

    #[test]
    fn no_variation_leaves_objects_as_set() {
        let look = Variation::default().apply(BASE, roll(0.7, 1.0, true));
        assert_eq!(look, BASE);
    }

    #[test]
    fn variation_is_off_only_when_nothing_is_set() {
        assert!(Variation::default().is_off());
        for v in [
            Variation {
                turn: Turn::Steps,
                ..Variation::default()
            },
            Variation {
                size: 5.0,
                ..Variation::default()
            },
            Variation {
                flip: true,
                ..Variation::default()
            },
        ] {
            assert!(!v.is_off(), "{v:?}");
        }
    }

    #[test]
    fn turns_add_to_the_rotation_set() {
        let steps = Variation {
            turn: Turn::Steps,
            ..Default::default()
        };
        assert_eq!(steps.apply(BASE, roll(0.3, 0.0, false)).rotation, PI);
        // Never a fifth step, even at the very top of the dice's range.
        let top = steps.apply(BASE, roll(1.0, 0.0, false)).rotation;
        assert!(top.abs() < 1e-5, "{top}");
        let any = Variation {
            turn: Turn::Any,
            ..Default::default()
        };
        assert_eq!(any.apply(BASE, roll(0.25, 0.0, false)).rotation, PI);
    }

    #[test]
    fn size_strays_either_way() {
        let v = Variation {
            size: 25.0,
            ..Default::default()
        };
        assert_eq!(v.apply(BASE, roll(0.0, 1.0, false)).scale, 2.5);
        assert_eq!(v.apply(BASE, roll(0.0, -1.0, false)).scale, 1.5);
    }

    #[test]
    fn flipping_turns_over_what_was_set() {
        let v = Variation {
            flip: true,
            ..Default::default()
        };
        assert!(v.apply(BASE, roll(0.0, 0.0, true)).mirror);
        assert!(!v.apply(BASE, roll(0.0, 0.0, false)).mirror);
        let mirrored = Look {
            mirror: true,
            ..BASE
        };
        assert!(!v.apply(mirrored, roll(0.0, 0.0, true)).mirror);
    }

    #[test]
    fn offsets_stay_in_the_circle() {
        assert!((0..500).all(|_| offset_within(10.0).length() <= 10.001));
        assert_eq!(offset_within(0.0), Vec2::ZERO);
    }

    #[test]
    fn steps_are_even_however_the_path_arrives() {
        let mut trail = Trail::new(Vec2::ZERO, 10.0);
        assert_eq!(trail.walk(Vec2::ZERO), [Vec2::ZERO]);
        let mut steps = Vec::new();
        for x in [3.0, 4.0, 18.0, 25.0, 25.0] {
            steps.extend(trail.walk(Vec2::new(x, 0.0)));
        }
        let xs: Vec<f32> = steps.iter().map(|p| p.x).collect();
        assert_eq!(xs, [10.0, 20.0]);
    }

    #[test]
    fn steps_follow_corners() {
        let mut trail = Trail::new(Vec2::ZERO, 10.0);
        trail.walk(Vec2::ZERO);
        trail.walk(Vec2::new(6.0, 0.0));
        let steps = trail.walk(Vec2::new(6.0, 14.0));
        assert_eq!(steps, [Vec2::new(6.0, 4.0), Vec2::new(6.0, 14.0)]);
    }
}
