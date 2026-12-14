@fragment
fn fs_main(v: MapVarying) -> MapOut {
    let g = v.world / globals.cell_size;
    // Distance to the nearest cell line, in screen pixels.
    let d = abs(fract(g - 0.5) - 0.5) / fwidth(g);
    let line = 1.0 - clamp(min(d.x, d.y) - 0.5, 0.0, 1.0);
    let c = globals.grid_color;
    // Lines are drawn over glows without hiding them.
    return MapOut(vec4(c.rgb * c.a, c.a) * line, vec4(0.0));
}
