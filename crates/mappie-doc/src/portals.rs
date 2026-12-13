//! Finding where doors and windows can sit in walls.

use glam::Vec2;

use crate::points::{angle, segment};
use crate::{ElementId, Level, Portal, PortalKind, WallAttachment};

/// A place on a wall for an opening.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spot {
    pub wall: ElementId,
    pub segment: u32,
    /// 0..1 along the segment.
    pub t: f32,
    pub position: Vec2,
    /// Unit vector along the segment.
    pub along: Vec2,
    /// The opening fits: the segment is long enough and nothing's there.
    pub fits: bool,
}

/// What [`find_spot`] looks for.
#[derive(Debug, Clone, Copy)]
pub struct Search {
    /// How far from a wall `p` can be.
    pub reach: f32,
    /// Half the opening's width.
    pub radius: f32,
    /// Snap to multiples of this, along the axis the wall mostly runs on.
    pub snap: Option<f32>,
    /// A portal to not count as being in the way (the one being moved).
    pub ignore: Option<ElementId>,
}

/// The spot on the wall nearest `p`, keeping the opening on one segment so
/// it never wraps a corner.
pub fn find_spot(level: &Level, p: Vec2, search: Search) -> Option<Spot> {
    let (wall, index, a, b) = level
        .walls
        .iter()
        .flat_map(|w| (0..w.points.len()).filter_map(move |i| Some((w, i, segment(w, i)?))))
        .filter(|(_, _, (a, b))| a.distance_squared(*b) > 1e-6)
        .map(|(w, i, (a, b))| {
            let ab = b - a;
            let t = ((p - a).dot(ab) / ab.length_squared()).clamp(0.0, 1.0);
            (w, i, a, b, p.distance(a + ab * t))
        })
        .filter(|&(.., dist)| dist <= search.reach)
        .min_by(|x, y| x.4.total_cmp(&y.4))
        .map(|(w, i, a, b, _)| (w, i, a, b))?;

    let length = a.distance(b);
    let along = (b - a) / length;
    let mut distance = (p - a).dot(along);
    if let Some(step) = search.snap {
        let axis = usize::from(along.y.abs() > along.x.abs());
        let on_wall = a + along * distance;
        distance = ((on_wall[axis] / step).round() * step - a[axis]) / along[axis];
    }
    let long_enough = length >= search.radius * 2.0;
    let distance = if long_enough {
        let inset = search.radius + CORNER_GAP.min(length * 0.5 - search.radius);
        distance.clamp(inset, length - inset)
    } else {
        length * 0.5
    };
    // Openings may touch, so allow for rounding.
    let in_the_way = level.portals.iter().any(|q| {
        q.wall
            .filter(|at| at.wall == wall.id && at.segment as usize == index)
            .filter(|_| Some(q.id) != search.ignore)
            .is_some_and(|at| {
                (at.t * length - distance).abs() < search.radius + q.radius - TOUCHING
            })
    });
    Some(Spot {
        wall: wall.id,
        segment: index as u32,
        t: distance / length,
        position: a + along * distance,
        along,
        fits: long_enough && !in_the_way,
    })
}

/// How far openings stay back from a segment's ends, where the wall turns,
/// if the segment has room.
const CORNER_GAP: f32 = 32.0;
/// How much openings can overlap and still count as side by side.
const TOUCHING: f32 = 0.5;

impl Spot {
    /// Sets `p` in the wall here, facing along it, or the other way if
    /// `flipped`.
    pub fn seat(&self, p: &mut Portal, flipped: bool) {
        let direction = if flipped { -self.along } else { self.along };
        p.wall = Some(WallAttachment {
            wall: self.wall,
            segment: self.segment,
            t: self.t,
        });
        p.transform.position = self.position;
        p.transform.rotation = angle(direction);
        p.direction = Some(direction);
    }
}

/// Whether `p` faces against the way its wall segment runs.
pub fn is_flipped(level: &Level, p: &Portal) -> bool {
    let Some(at) = p.wall else { return false };
    let Some((a, b)) = level
        .walls
        .iter()
        .find(|w| w.id == at.wall)
        .and_then(|w| segment(w, at.segment as usize))
    else {
        return false;
    };
    let facing = p
        .direction
        .unwrap_or_else(|| Vec2::from_angle(p.transform.rotation));
    facing.dot(b - a) < 0.0
}

impl Portal {
    /// What it is: as set, or guessed from its picture.
    pub fn kind(&self) -> PortalKind {
        self.kind
            .unwrap_or_else(|| PortalKind::guess(&self.texture))
    }

    /// Turns it to face the other way, where it is.
    pub fn turn_around(&mut self) {
        self.transform.rotation += std::f32::consts::PI;
        if let Some(d) = &mut self.direction {
            *d = -*d;
        }
    }

    /// Half the width of the opening a texture `width` wide cuts, at this
    /// portal's scale: what Dungeondraft saves for every door in the samples.
    pub fn radius_for(width: f32, scale: f32) -> f32 {
        width * scale * 0.5
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Blocks, Color, Transform, Wall};

    fn level() -> Level {
        let mut level = Level::default();
        level.walls.push(Wall {
            id: 1,
            points: vec![Vec2::ZERO, Vec2::new(1024.0, 0.0), Vec2::new(1024.0, 300.0)],
            closed: false,
            texture: "wall".into(),
            color: Color::WHITE,
            kind: 0,
            joint: 0,
            normalize_uv: false,
            shadow: false,
            blocks: Blocks::LightAndVision,
            blocked_side: Default::default(),
        });
        level
    }

    fn search(radius: f32, snap: Option<f32>) -> Search {
        Search {
            reach: 256.0,
            radius,
            snap,
            ignore: None,
        }
    }

    fn door(id: ElementId, spot: &Spot, radius: f32) -> Portal {
        let mut p = Portal {
            id,
            transform: Transform::default(),
            direction: None,
            texture: "door".into(),
            radius,
            closed: true,
            kind: None,
            wall: None,
        };
        spot.seat(&mut p, false);
        p
    }

    #[test]
    fn kinds_are_guessed_from_the_picture_unless_set() {
        let guess =
            |f: &str| PortalKind::guess(&format!("res://packs/FA35OB01/textures/portals/{f}.webp"));
        assert_eq!(guess("Doors/Door_Wood_Dark_K1_1x1"), PortalKind::Door);
        assert_eq!(
            guess("Doors/Large_Doors/Portcullis_Metal_Rusty_A_2x1"),
            PortalKind::Door
        );
        assert_eq!(
            guess("Doors/Door_Frames/Door_Frame_Stone_Volcanic_B_2x1"),
            PortalKind::Archway
        );
        assert_eq!(
            guess("Windows/Window_Sills/Window_Frames/Window_Frame_Stone_Sandstone_A_1x1"),
            PortalKind::Window
        );
        assert_eq!(
            guess("Windows/Arrowslit_Stone_Sandstone_A1_Light_1x1"),
            PortalKind::Window
        );
        assert_eq!(guess("Arches/Stone_Arch_A"), PortalKind::Archway);
        assert_eq!(
            PortalKind::guess("res://textures/portals/door_00.png"),
            PortalKind::Door
        );
        // Only the part after "portals" counts: this pack's name says nothing.
        assert_eq!(
            PortalKind::guess("res://packs/Archive/textures/portals/gate.png"),
            PortalKind::Door
        );

        let mut p = door(
            1,
            &find_spot(&level(), Vec2::new(400.0, 40.0), search(64.0, None)).unwrap(),
            64.0,
        );
        p.texture = "res://textures/portals/window_01.png".into();
        assert_eq!(p.kind(), PortalKind::Window);
        p.kind = Some(PortalKind::Archway);
        assert_eq!(p.kind(), PortalKind::Archway);
    }

    #[test]
    fn finds_the_nearest_wall_and_snaps_along_it() {
        let spot = find_spot(&level(), Vec2::new(400.0, 40.0), search(128.0, Some(128.0)));
        let spot = spot.unwrap();
        assert_eq!((spot.wall, spot.segment), (1, 0));
        assert_eq!(spot.position, Vec2::new(384.0, 0.0));
        assert_eq!(spot.along, Vec2::X);
        assert!(spot.fits);
        assert!(find_spot(&level(), Vec2::new(400.0, 300.0), search(128.0, None)).is_none());
    }

    #[test]
    fn stays_on_its_segment_and_needs_room() {
        let spot = find_spot(&level(), Vec2::new(1000.0, 10.0), search(128.0, None)).unwrap();
        assert_eq!(spot.position, Vec2::new(864.0, 0.0));
        // A door as wide as its segment still fits, with no gap to spare.
        let wide = find_spot(&level(), Vec2::new(1030.0, 100.0), search(150.0, None)).unwrap();
        assert_eq!(wide.position, Vec2::new(1024.0, 150.0));
        assert!(wide.fits);
        // The second segment is too short for a door this wide.
        let spot = find_spot(&level(), Vec2::new(1030.0, 100.0), search(200.0, None)).unwrap();
        assert_eq!(spot.segment, 1);
        assert!(!spot.fits);
    }

    #[test]
    fn openings_cant_overlap_but_can_touch() {
        let mut level = level();
        let first = find_spot(&level, Vec2::new(300.0, 0.0), search(128.0, None)).unwrap();
        level.portals.push(door(9, &first, 128.0));
        let at = |x: f32, ignore| {
            let s = Search {
                ignore,
                ..search(128.0, None)
            };
            find_spot(&level, Vec2::new(x, 0.0), s).unwrap().fits
        };
        assert!(!at(400.0, None));
        assert!(at(556.0, None));
        // A door doesn't get in its own way.
        assert!(at(400.0, Some(9)));
    }

    #[test]
    fn facing_survives_a_turn_around() {
        let mut level = level();
        let spot = find_spot(&level, Vec2::new(300.0, 0.0), search(128.0, None)).unwrap();
        let mut p = door(9, &spot, 128.0);
        level.portals.push(p.clone());
        assert!(!is_flipped(&level, &p));
        p.turn_around();
        assert!(is_flipped(&level, &p));
        assert_eq!(p.direction, Some(Vec2::NEG_X));
    }

    #[test]
    fn openings_are_as_wide_as_their_texture() {
        assert_eq!(Portal::radius_for(369.0, 1.0), 184.5);
    }
}
