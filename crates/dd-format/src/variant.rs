//! Godot 3 text-encoded values as they appear inside Dungeondraft's JSON.
//!
//! Dungeondraft stores engine types as strings, e.g. `"Vector2( 8064, 1152 )"`,
//! `"PoolVector2Array( 0, 0, -1664, 256 )"`, and colors as `"aarrggbb"` hex.
//! The `serde_*` modules plug these into `#[serde(with = "...")]`.

use serde::{Deserialize, Deserializer};

use crate::Error;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Vec2 {
    pub x: f32,
    pub y: f32,
}

impl Vec2 {
    pub const ONE: Vec2 = Vec2 { x: 1.0, y: 1.0 };

    pub fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
}

/// 8-bit straight-alpha RGBA.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const WHITE: Color = Color {
        r: 255,
        g: 255,
        b: 255,
        a: 255,
    };
}

impl Default for Color {
    fn default() -> Self {
        Self::WHITE
    }
}

/// Parses Godot's `Color.to_html()` form: `aarrggbb` (or `rrggbb`), optional `#`.
pub fn parse_color(s: &str) -> Result<Color, Error> {
    let hex = s.trim().trim_start_matches('#');
    let bad = || Error::Corrupt(format!("bad color {:?}", clip(s)));
    let byte = |i: usize| {
        hex.get(i..i + 2)
            .and_then(|h| u8::from_str_radix(h, 16).ok())
            .ok_or_else(bad)
    };
    match hex.len() {
        8 => Ok(Color {
            a: byte(0)?,
            r: byte(2)?,
            g: byte(4)?,
            b: byte(6)?,
        }),
        6 => Ok(Color {
            r: byte(0)?,
            g: byte(2)?,
            b: byte(4)?,
            a: 255,
        }),
        _ => Err(bad()),
    }
}

/// Splits `"Name( a, b, c )"` into its comma-separated arguments.
fn args<'a>(s: &'a str, name: &str) -> Result<impl Iterator<Item = &'a str>, Error> {
    let inner = s
        .trim()
        .strip_prefix(name)
        .and_then(|rest| rest.trim_start().strip_prefix('('))
        .and_then(|rest| rest.strip_suffix(')'))
        .ok_or_else(|| Error::Corrupt(format!("expected {name}(...), got {:?}", clip(s))))?;
    let empty = inner.trim().is_empty();
    Ok(inner.split(',').map(str::trim).filter(move |_| !empty))
}

/// The start of `s`, for error messages: arrays can run to megabytes.
fn clip(s: &str) -> String {
    s.chars().take(60).collect()
}

/// Numbers Rust would parse but no map means: "nan", "inf", "infinity".
/// A position or size that isn't finite poisons everything worked out
/// from it.
fn not_finite(a: &str) -> bool {
    let a = a.trim_start_matches(['+', '-']);
    ["nan", "inf", "infinity"]
        .iter()
        .any(|n| a.eq_ignore_ascii_case(n))
}

fn numbers<T: std::str::FromStr>(s: &str, name: &str) -> Result<Vec<T>, Error> {
    args(s, name)?
        .map(|a| {
            a.parse()
                .ok()
                .filter(|_| !not_finite(a))
                .ok_or_else(|| Error::Corrupt(format!("bad number {:?} in {name}", clip(a))))
        })
        .collect()
}

pub fn parse_vector2(s: &str) -> Result<Vec2, Error> {
    match numbers::<f32>(s, "Vector2")?[..] {
        [x, y] => Ok(Vec2 { x, y }),
        _ => Err(Error::Corrupt(format!(
            "Vector2 needs 2 components: {:?}",
            clip(s)
        ))),
    }
}

pub fn parse_vector2_array(s: &str) -> Result<Vec<Vec2>, Error> {
    let n = numbers::<f32>(s, "PoolVector2Array")?;
    if n.len() % 2 != 0 {
        return Err(Error::Corrupt(
            "PoolVector2Array has odd component count".into(),
        ));
    }
    Ok(n.chunks_exact(2)
        .map(|c| Vec2 { x: c[0], y: c[1] })
        .collect())
}

pub fn parse_int_array(s: &str) -> Result<Vec<i32>, Error> {
    numbers(s, "PoolIntArray")
}

pub fn parse_byte_array(s: &str) -> Result<Vec<u8>, Error> {
    numbers(s, "PoolByteArray")
}

/// Godot writes absent values as the string `"null"` in some places and as
/// JSON `null` in others; treat both as `None`.
fn opt_str<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(Option::<String>::deserialize(d)?.filter(|s| s != "null"))
}

macro_rules! serde_mod {
    ($name:ident, $ty:ty, $parse:path) => {
        pub mod $name {
            use super::*;
            pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<$ty, D::Error> {
                let s = String::deserialize(d)?;
                $parse(&s).map_err(serde::de::Error::custom)
            }
        }
    };
}

serde_mod!(serde_vector2, Vec2, parse_vector2);
serde_mod!(serde_vector2_array, Vec<Vec2>, parse_vector2_array);
serde_mod!(serde_int_array, Vec<i32>, parse_int_array);
serde_mod!(serde_byte_array, Vec<u8>, parse_byte_array);
serde_mod!(serde_color, Color, parse_color);

pub mod serde_color_list {
    use super::*;
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Color>, D::Error> {
        Vec::<String>::deserialize(d)?
            .iter()
            .map(|s| parse_color(s).map_err(serde::de::Error::custom))
            .collect()
    }
}

pub mod serde_vector2_array_list {
    use super::*;
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Vec<Vec2>>, D::Error> {
        Vec::<String>::deserialize(d)?
            .iter()
            .map(|s| parse_vector2_array(s).map_err(serde::de::Error::custom))
            .collect()
    }
}

pub mod serde_opt_str {
    use super::*;
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
        opt_str(d)
    }
}

pub mod serde_opt_color {
    use super::*;
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Color>, D::Error> {
        opt_str(d)?
            .map(|s| parse_color(&s).map_err(serde::de::Error::custom))
            .transpose()
    }
}

pub mod serde_opt_vector2 {
    use super::*;
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Vec2>, D::Error> {
        opt_str(d)?
            .map(|s| parse_vector2(&s).map_err(serde::de::Error::custom))
            .transpose()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors() {
        assert_eq!(
            parse_color("7f000000").unwrap(),
            Color {
                r: 0,
                g: 0,
                b: 0,
                a: 0x7f
            }
        );
        assert_eq!(
            parse_color("ffffad58").unwrap(),
            Color {
                r: 0xff,
                g: 0xad,
                b: 0x58,
                a: 0xff
            }
        );
        assert_eq!(
            parse_color("#102030").unwrap(),
            Color {
                r: 0x10,
                g: 0x20,
                b: 0x30,
                a: 255
            }
        );
        assert!(parse_color("fff").is_err());
        assert!(parse_color("zzzzzzzz").is_err());
    }

    #[test]
    fn vectors() {
        assert_eq!(
            parse_vector2("Vector2( 6138.67, -2302.44 )").unwrap(),
            Vec2::new(6138.67, -2302.44)
        );
        assert_eq!(
            parse_vector2_array("PoolVector2Array( 0, 0, -1664, 256 )").unwrap(),
            [Vec2::new(0.0, 0.0), Vec2::new(-1664.0, 256.0)]
        );
        assert_eq!(parse_vector2_array("PoolVector2Array(  )").unwrap(), []);
        assert!(parse_vector2("Vector2( 1 )").is_err());
        assert!(parse_vector2_array("PoolVector2Array( 1, 2, 3 )").is_err());
        assert!(parse_vector2("Vector3( 1, 2, 3 )").is_err());
    }

    #[test]
    fn pools() {
        assert_eq!(
            parse_int_array("PoolIntArray( -1, 92, 5 )").unwrap(),
            [-1, 92, 5]
        );
        assert_eq!(
            parse_byte_array("PoolByteArray( 135, 0, 255 )").unwrap(),
            [135, 0, 255]
        );
        assert!(parse_byte_array("PoolByteArray( 256 )").is_err());
    }
}
