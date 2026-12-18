# Mappie VTT format (`.mvtt`), version 1

A `.mvtt` file holds one level of a battle map for a virtual tabletop that
**lights the map itself while it's played**.

The file holds what lighting needs: unlit art, what blocks light and sight,
doors and windows, lights, sun and sky, water, smoke and colour grading. It
holds no lighting that has already been worked out. So nothing in it goes out
of date when a door opens, a light is switched off or the sun moves.

- **One level per file.** A building with two floors is two files. `level`
  says which floor a file is.
- **Nothing about movement.** The file says what stops light and sight, not
  what stops tokens.
- **No art drawn above tokens** (treetops, bridges). Everything in the art is
  under the tokens.

For plain wall-and-door data without the lighting inputs, use Universal VTT
(`.uvtt`) instead.

## Conventions

| | |
|---|---|
| Positions, lengths | Grid cells, measured from the map's top-left corner. x goes right and y goes down. |
| Heights | Cells above this level's floor. |
| Angles | Degrees. Rotations are clockwise as the map is shown (y down). |
| Bearings | Compass degrees: 0 is towards the top of the map, 90 towards its right. |
| Colours | `"#rrggbbaa"` strings, sRGB, with straight (not premultiplied) alpha. |
| Ids | Unsigned 64-bit integers. They stay the same from one export of a map to the next, so an app can remember which doors a group left open. |
| Optional keys | Left out when they don't apply. For example, a map with no sun has no `sun` key. |
| Amounts marked 0–1 | 0 is none and 1 is full. |

## The zip

A `.mvtt` file is a zip archive. `map.json` describes the level, and the other
files in the zip ("parts") hold pictures and measurements:

```
my-map.mvtt
├── map.json            the description (required)
├── preview.webp        small picture of the level as it looks lit, for map lists
├── ground.webp         the art under the water, or all of it if there's no water
├── ground-glow.webp    what glows in ground.webp
├── over.webp           the art over the water (only when there's water)
├── over-glow.webp      what glows in over.webp
├── below.webp          the levels below, where they show through this one
├── blockers.bin        what blocks light, with every door and window open
├── overhead.bin        heights of roofs and floors above the level
├── shore.bin           distance to the shore
├── standing.bin        distance to objects standing in the water
├── smoke.bin           how much smoke is painted where
├── lut.bin             colour lookup table
├── doors/
│   ├── 12.webp         a door's or window's picture
│   └── 14.webp
├── shapes/
│   └── 12.bin          what a door blocks while it's closed
└── lights/
    └── 0.bin           a light's shape
```

- **Find parts by the names `map.json` gives**, not by the names above. The
  exact names aren't part of the format. Doors or lights that look the same
  may share one part. The one fixed name is `preview.webp` (longest side 512 px),
  which `map.json` doesn't mention. Readers can ignore it.
- **Pictures** (`.webp` or `.png`) are lossless, sRGB, with straight alpha.
  WebP is used unless the picture is wider or taller than 16,384 px, the most
  WebP allows; then it's PNG. Pictures are stored in the zip uncompressed,
  since they're compressed already.
- **`.bin` parts are raw texels**, row by row from the top-left, with no header.
  The JSON that refers to one gives its size. What each texel holds is fixed
  for each kind of part (below). Picture files aren't used for these because
  decoders may change pixel values (colour profiles, premultiplied alpha,
  8 bits at most), which would spoil measurements.

### `.bin` layouts

Floats are 32-bit IEEE 754, little-endian. Bytes stand for 0–1 as 0–255.

| Part | Bytes a texel | Each texel |
|---|---|---|
| `blockers` | 4 | four bytes: red, green, blue, alpha |
| `overhead` | 8 | two floats: underside, then top |
| `water.shore`, `water.standing`, `smoke.painted` | 4 | one float |
| An opening's `shape` | 1 | one byte |
| A light's `shape` | 1 | one byte |
| `look.lut` | 4 | four bytes: red, green, blue, alpha (unused) |

## Example `map.json`

This example uses every key. A real file leaves out the optional ones that
don't apply.

```json
{
  "format": "mvtt",
  "version": 1,
  "made_with": "Mappie 0.7.1",
  "level": { "id": 2, "name": "Upper floor", "elevation": 3.0 },
  "size": [26, 20],
  "pixels_per_cell": 140,
  "background": "#1d1d1fff",
  "grid": { "color": "#0000007f" },

  "art": {
    "ground": {
      "picture": "ground.webp",
      "glow": { "picture": "ground-glow.webp", "scale": 5.0 }
    },
    "over": {
      "picture": "over.webp",
      "glow": { "picture": "over-glow.webp", "scale": 5.0 }
    },
    "below": "below.webp"
  },

  "lighting": {
    "enabled": true,
    "light_size": 0.125,
    "wall_height": 2.5,
    "bounce": 2.0,
    "bounce_reach": 1.5
  },
  "ambient": "#101014ff",
  "sun": {
    "direction": 315.0,
    "angle": 45.0,
    "intensity": 1.0,
    "color": "#fff4e0ff",
    "softness": 1.5,
    "clouds": { "cover": 0.3, "size": 12.0, "seed": 7, "offset": [0.0, 0.0], "gaps": 0.2, "wind": 90.0, "drift": 0.0 }
  },
  "sky": { "intensity": 0.4, "color": "#aac8ffff" },

  "blockers": {
    "data": "blockers.bin",
    "size": [832, 640],
    "texels_per_cell": 32.0,
    "heights": [0.8125, 1.5]
  },
  "overhead": {
    "data": "overhead.bin",
    "size": [832, 640],
    "texels_per_cell": 32.0
  },

  "lines": [
    {
      "id": 1, "kind": "wall", "blocks": "light_and_sight", "side": "both", "height": 2.5,
      "points": [[12.0, 8.5], [12.0, 11.0], [7.0, 11.0], [7.0, 5.0], [12.0, 5.0], [12.0, 7.5]]
    },
    {
      "id": 9, "kind": "cave", "blocks": "light_and_sight", "side": "right", "height": 2.5,
      "points": [[18.0, 2.0], [24.0, 2.0], [24.0, 9.0]]
    },
    {
      "id": 31, "kind": "path", "blocks": "sight", "side": "both", "height": 1.0,
      "points": [[2.0, 14.0], [6.0, 14.0]]
    },
    {
      "kind": "object", "blocks": "light_and_sight", "side": "both", "height": 1.5,
      "points": [[20.0, 14.0], [21.0, 14.0], [21.0, 15.0], [20.0, 15.0], [20.0, 14.0]]
    }
  ],

  "openings": [
    {
      "id": 12, "kind": "door", "closed": true, "secret": false,
      "blocks": "light_and_sight", "side": "both",
      "ends": [[15.0, 11.0], [14.0, 11.0]],
      "shape": { "data": "shapes/12.bin", "at": [448, 348], "size": [32, 8] },
      "art": { "picture": "doors/12.webp", "at": [14.0, 10.875], "size": [1.0, 0.25] }
    },
    {
      "id": 14, "kind": "window", "closed": false, "secret": false,
      "blocks": "light_and_sight", "side": "both",
      "ends": [[17.0, 7.5], [17.0, 8.5]],
      "art": { "picture": "doors/14.webp", "at": [16.875, 7.5], "size": [0.25, 1.0] }
    },
    {
      "id": 15, "kind": "door", "closed": true, "secret": true,
      "blocks": "light_and_sight", "side": "right",
      "ends": [[24.0, 5.0], [24.0, 6.0]]
    }
  ],

  "lights": [
    {
      "id": 200, "position": [9.0, 8.0], "height": 1.5, "range": 6.0, "intensity": 1.2,
      "color": "#ffb060ff", "shadows": true, "rotation": 0.0, "shape": "lights/0.bin"
    }
  ],

  "water": {
    "deep_color": "#2b6f87ff",
    "shallow_color": "#6fc0b8ff",
    "depth": 1.5,
    "wet_edge": { "color": "#00000060", "width": 0.4 },
    "foam": { "color": "#ffffffc0", "width": 0.25 },
    "ripples": 0.6,
    "shine": 0.6,
    "refraction": 0.5,
    "caustics": 0.5,
    "caustic_size": 1.0,
    "glints": 0.5,
    "shore": { "data": "shore.bin", "size": [208, 160], "texels_per_cell": 8.0 },
    "standing": { "data": "standing.bin", "size": [832, 640], "texels_per_cell": 32.0 }
  },

  "smoke": {
    "color": "#b0b0c0ff",
    "thickness": 0.8,
    "everywhere": 0.2,
    "patchiness": 0.7,
    "size": 3.5,
    "streaks": 0.4,
    "wind": 90.0,
    "drift": 0.3,
    "seed": 0,
    "offset": [0.0, 0.0],
    "painted": { "data": "smoke.bin", "size": [208, 160], "texels_per_cell": 8.0 }
  },

  "look": {
    "exposure": 0.2,
    "contrast": 1.15,
    "saturation": 1.0,
    "warmth": 0.1,
    "shadow_tint": "#e0e8ffff",
    "light_tint": "#fff0e0ff",
    "bloom": 0.6,
    "bloom_size": 1.5,
    "bloom_threshold": 0.9,
    "lut": { "data": "lut.bin", "side": 17, "strength": 0.8 }
  }
}
```

## Keys

### Top level

| Key | Type | Meaning |
|---|---|---|
| `format` | string | Always `"mvtt"`. |
| `version` | integer | The format version. It goes up only for changes that older readers can't safely ignore. |
| `made_with` | string | The program that wrote the file. For information only. |
| `level` | object | Which level of the map this is (below). |
| `size` | [int, int] | The map's size in cells, across and down. |
| `pixels_per_cell` | integer | Pixels per cell in the `art` pictures. |
| `background` | colour | Shown where no picture covers anything. |
| `grid.color` | colour | The colour to draw the grid in. The grid isn't in the art. |
| `art` | object | The pictures. |
| `lighting` | object | Settings for the whole level's lighting. |
| `ambient` | colour | Light that reaches everywhere, with no direction. |
| `sun` | object, optional | Sunlight. Left out when there's no sun. |
| `sky` | object, optional | Light from the open sky. Left out when there's none. |
| `blockers` | texels | What blocks light. |
| `overhead` | texels, optional | Roofs and floors above the level. |
| `lines` | array | What stops sight, and light that's stopped from one side only. |
| `openings` | array | Doors and windows. |
| `lights` | array | Light sources. |
| `water` | object, optional | Water and where it is. |
| `smoke` | object, optional | Smoke or fog and where it is. |
| `look` | object | Colour grading, done after lighting. |

### `level`

| Key | Meaning |
|---|---|
| `id` | The level's id within its map. Files of the same map with different ids are different floors. |
| `name` | The level's name. |
| `elevation` | How high its floor is above the ground, in cells. |

### `art`

The level as drawn, **unlit**. The pictures leave out the grid, smoke, colour
grading, and every door and window. They cover the whole map, at
`size × pixels_per_cell` pixels, and are transparent wherever the level has
nothing. Drop shadows are part of the art.

Draw them from the bottom up:

1. `background`.
2. `below`, if it's there, **as it is**. It's the levels underneath, already
   lit, so they show through gaps in this level. It can be any size, stretched
   over the whole map.
3. `ground`, lit.
4. Water, if there's any.
5. `over`, lit. It only exists when there's water: it's what's drawn above the
   water, such as bridges or rocks.
6. Each opening's `art`, lit.
7. Smoke.

Pictures are blended over each other with ordinary alpha blending on the sRGB
values, not on linear light.

| Key | Meaning |
|---|---|
| `ground.picture`, `over.picture` | The picture's part name. |
| `*.glow` | Optional. What glows in that picture: lava, crystals, runes. Glow shows however dark the spot is, and it lights what's near it. |
| `glow.picture` | A picture the same size, black where nothing glows. |
| `glow.scale` | What a pixel gives off: its colour, converted to linear light, × `scale`. |
| `below` | Part name of the lower levels' picture. |

When shrinking a glow picture, average it in linear light. Otherwise thin
glowing lines come out too dim.

### `lighting`

| Key | Meaning |
|---|---|
| `enabled` | If false, the level is shown as drawn, with no lighting at all. |
| `light_size` | The radius of every light's bright core, in cells. Bigger cores cast softer shadows. |
| `wall_height` | How tall walls are, in cells. Only the sun, and lights hung higher than this, see over them. |
| `bounce` | How much light lit surfaces reflect onto what's around them. 0 means no bounced light. |
| `bounce_reach` | How far reflected light carries, in cells. |

### `ambient`, `sun`, `sky`

For `sun`, `sky` and lights, an `intensity` of 1 adds the full colour.

| Key | Meaning |
|---|---|
| `sun.direction` | The bearing the sun is in. |
| `sun.angle` | How high the sun is, in degrees above the horizon, up to 90. |
| `sun.intensity`, `sun.color` | How strong the sun is, and its colour. |
| `sun.softness` | How soft shadow edges are: the sun's radius across the sky, in degrees. The real sun's is about 0.25. |
| `sun.clouds` | Optional. Cloud shadows moving over the map. |
| `clouds.cover` | How much of the map is in cloud shadow, 0–1 (clear to overcast). |
| `clouds.size` | How big clouds are, in cells. |
| `clouds.seed` | Which cloud pattern to use. Each number gives a different one. |
| `clouds.offset` | How far the pattern is moved right and down, in cells. |
| `clouds.gaps` | How many clouds are left out, 0–1. The rest keep their size and place. |
| `clouds.wind` | Optional. The bearing the wind blows the clouds towards. |
| `clouds.drift` | Optional. How fast the clouds drift with the wind, in cells per second. 0 or missing holds them still. |
| `sky.intensity`, `sky.color` | Light from the open sky. At `intensity` 1 it adds its full colour where the sky is wide open. |

The sun and sky shine down only where `blockers` say the sky isn't covered. The
cloud pattern is up to the app; the seed and offset only need to give the same
clouds every time.

### Texels

`blockers`, `overhead`, `water.shore`, `water.standing` and `smoke.painted`
are all texel grids laid over the map, with texel (0, 0) at its top-left:

| Key | Meaning |
|---|---|
| `data` | The `.bin` part's name. |
| `size` | Texels across and down. The part is `size[0] × size[1] × bytes a texel` long, as the layouts above give. |
| `texels_per_cell` | Texels per cell. It needn't be a whole number, and each grid has its own. |

### `blockers`

What blocks light, with **every opening open**. It's the drawn shape of walls
and objects, so it's more exact than `lines`. Four bytes a texel.

| Channel | Meaning |
|---|---|
| red | 255 where something stands as tall as the walls, or something taller that counts as a wall. |
| green | 255 where the sky is covered: rooms, caves, roofs. |
| blue | The height of anything else that blocks light, in sixteenths of a cell (13 means 0.8125 cells). 0 where there's nothing. |
| alpha | Unused. |

`heights` lists, in cells, every height that appears in blue. An app can keep
a separate shadow map for each one.

### `overhead`

This key is only there when something other than a room's own roof is over
the level, such as a floor above or a roof drawn separately. Two floats a texel,
the same size as `blockers`.

| Channel | Meaning |
|---|---|
| red | How high its underside is, in cells above this floor. |
| green | How high its top is. |

Both are 0 where nothing is overhead. Without `overhead`, anything covered in
`blockers` green is roofed at `wall_height`.

### `lines`

What stops sight. Light is stopped by `blockers` instead, except for one-way
lines (below).

| Key | Meaning |
|---|---|
| `id` | Optional. The id of the wall, path or object the line comes from. A wall split by doorways gives several lines with the same id. |
| `kind` | `wall`, `cave`, `path` (a drawn line such as a fence or hedge) or `object` (an object's outline). |
| `blocks` | `light_and_sight`, or `sight` for things such as curtains and hedges that stop only sight. |
| `side` | `both`, or `right` for a one-way line, such as a cliff edge. |
| `height` | How tall it is, in cells. |
| `points` | Two or more points. A closed line, such as an object's outline, ends on its first point. |

**`side: "right"`.** Picture walking along the line from its first point to
its last, as the map is shown (y down). Viewers and lights on your right can't
see or shine across it. From the left, sight and light cross freely.
**One-way lines aren't in `blockers`.** An app has to read them from here to
block light from their stopping side.

Walls have gaps where their openings are. Loose ends that stop just short of
another line are moved onto it, so sight can't slip through cracks.

### `openings`

Doors and windows. **A closed opening blocks what `blocks` says. An open one
blocks nothing.** Open or closed, they're never part of `art`, `blockers` or
`lines`.

| Key | Meaning |
|---|---|
| `id` | The opening's id. Use it to remember whether the opening is open. |
| `kind` | `door`, `window` or `archway`. An archway is listed only while it's closed. An open one is part of the art. |
| `closed` | Whether it's closed when the map is loaded. |
| `secret` | Optional, false if left out. When true, players mustn't learn of the opening until the GM reveals it. |
| `blocks` | What it stops while closed: `light_and_sight`, `sight` or `nothing`. |
| `side` | `both`, or `right` when it's in a one-way wall. Same meaning as in `lines`. |
| `ends` | Its two ends. |
| `shape` | Optional. What closing it adds to `blockers`. |
| `art` | Optional. Its picture. |

**Closing an opening:**

- Add a line between `ends` that stops what `blocks` says, one way if `side`
  is `right`.
- If it has a `shape`, set `blockers` red to 255 wherever the shape's byte is
  over 127.

**`shape`** is a patch of `blockers`, one byte a texel:

| Key | Meaning |
|---|---|
| `data` | The part's name. It's `size[0] × size[1]` bytes long. |
| `at` | Its first texel's position in `blockers`. |
| `size` | Texels across and down. |

There's no shape when closing the opening adds nothing to `blockers`. That's
the case for one-way walls, for openings that block only sight, and where
something else blocks that spot already.

**`art`** is the opening's picture as drawn when closed. It goes over all the
other art. Anything drawn on top of the door is already in the picture. How an
open door looks (hidden, swung open, slid aside) is up to the app.

| Key | Meaning |
|---|---|
| `picture` | The part's name. |
| `at` | Its top-left corner, in cells. |
| `size` | Its width and height, in cells. It's always an upright rectangle, even for a door at an angle. |

**Secret openings:**

- Until it's revealed, treat a secret opening as closed and show it only to
  the GM.
- Keep it out of anything sent to players, not just off their screens.
  Closing it into the `blockers` and `lines` sent to them means the gap in the
  wall doesn't give it away.

### `lights`

| Key | Meaning |
|---|---|
| `id` | The light's id. |
| `position` | Its centre, in cells. |
| `height` | How high it hangs, in cells. Lights hung above `wall_height` shine over walls. Lower shadow casters (blue in `blockers`) throw shorter shadows from higher lights. |
| `range` | How far it reaches, in cells. Nothing past this distance is lit. |
| `intensity`, `color` | How strong the light is, and its colour. |
| `shadows` | Whether what blocks light casts shadows from this light. |
| `rotation` | How far its `shape` is turned, clockwise. |
| `shape` | The part holding how bright it is across its area. |

`shape` is 256 × 256 bytes. It's a square centred on the light,
reaching `range` to each side, turned by `rotation`. Each byte is the light's
brightness there, from 0 to 1. Lights with the same shape share a part.

### `water`

| Key | Meaning |
|---|---|
| `deep_color`, `shallow_color` | The water's colour far from the shore, and at it. |
| `depth` | How far from the shore the water reaches its deep colour, in cells. |
| `wet_edge` | Optional. Darkens the ground just outside the water, as if wet. Has a `color` and a `width` in cells. |
| `foam` | Optional. A line of foam along the shore. Has a `color` and a `width` in cells. |
| `ripples` | 0–1. How strong the ripples on the surface are. The effects below scale with it. |
| `shine` | 0–1. How much light the water throws back onto what's around it. |
| `refraction` | 0–1. How much ripples bend what's seen through the water. |
| `caustics` | 0–1. How strongly ripples gather light into bright lines on the bottom. |
| `caustic_size` | How wide the mesh of those lines is, in cells. |
| `glints` | 0–1. How brightly ripples glint where they reflect a light. |
| `shore` | Texels. Distance to the shore in cells: positive in the water, negative outside it. It's only exact within 16 cells of the shore. |
| `standing` | Optional texels. Distance to the nearest object standing in the water, in cells, negative inside one. 100 means nothing is near. Used for ripples and foam around objects. |

### `smoke`

| Key | Meaning |
|---|---|
| `color` | Its colour in full light. Alpha is unused. |
| `thickness` | 0–1. How much of what's beneath it is hidden where the smoke is thickest. |
| `everywhere` | 0–1. How much smoke lies over the whole map, painted or not. |
| `patchiness` | From 0, an even haze, to 1, separate billows and wisps. |
| `size` | How big billows are, in cells. |
| `streaks` | From 0, round billows, to 1, long streaks drawn out by the wind. |
| `wind` | The bearing the wind blows towards. |
| `drift` | How fast the smoke drifts with the wind, in cells per second. |
| `seed`, `offset` | Which billow pattern to use, and how far it's moved right and down in cells. |
| `painted` | Texels. How much smoke is painted where, 0–1. Its edges are already faded. |

As with clouds, the billow pattern is up to the app.

### `look`

Colour grading, done to the lit picture:

| Key | Meaning |
|---|---|
| `exposure` | Brightness in stops: +1 doubles it, −1 halves it. |
| `contrast` | 1 leaves it as lit. More deepens shadows and brightens lit parts. |
| `saturation` | 1 leaves it as lit. 0 is grey and 2 is twice as vivid. |
| `warmth` | From −1 (cool, blue) to 1 (warm, orange). 0 leaves it as lit. |
| `shadow_tint`, `light_tint` | Colours that the darker and the brighter parts take on. White for none. |
| `bloom` | 0–1. How much light brighter than `bloom_threshold` spills around it. |
| `bloom_size` | How far it spills, in cells. |
| `bloom_threshold` | How bright something has to be to bloom. 1 is as bright as the art in full light. |
| `lut` | Optional. A colour lookup table, applied last of all. |

`lut.data` is a cube of `side × side × side` texels, four bytes each. Red changes
fastest, then green, then blue: the texel for steps (r, g, b) is number
`r + g·side + b·side²`. Each colour, in sRGB and clamped to 0–1, maps to the
cube's colour at that point, read between texels. 0 and 1 fall on the centres
of the outer texels. `lut.strength` (0–1) is how much of that change shows,
mixed in sRGB.

## Reading a file

- Check `format` is `"mvtt"`. Refuse any `version` higher than you know, and
  say so.
- Ignore keys you don't know. New optional keys can be added without
  changing `version`.
- Treat every optional key that's missing as absent, and `secret` as false.
- Don't trust sizes. Check every `.bin` part is exactly as long as its size
  and layout say, and that every shape patch fits inside `blockers`.
- Cap how much you unpack. A broken or hostile zip can claim any size. No
  real map unpacks to more than 1 GiB.
