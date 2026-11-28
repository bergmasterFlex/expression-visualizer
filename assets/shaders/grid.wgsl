#import bevy_pbr::forward_io::VertexOutput

#ifdef OIT_ENABLED
#import bevy_core_pipeline::oit::oit_draw
#endif

// Must match `MAX_FOOTPRINTS` in `src/grid.rs`.
const MAX_FOOTPRINTS: u32 = 16u;

struct GridParams {
    plane_color: vec4<f32>,
    line_color: vec4<f32>,
    spacing: f32,
    fade_start: f32,
    fade_end: f32,
    line_thickness: f32,
    // Plane coordinates of the surface's own outline. An empty rect (min not
    // below max on both axes) draws none.
    border_min: vec2<f32>,
    border_max: vec2<f32>,
    // The outline's colour while `border_active` is on; off, it is drawn in
    // `line_color`.
    border_color: vec4<f32>,
    border_active: f32,
    border_thickness: f32,
    footprint_count: u32,
    // 1.0 = draw the interior grid lines, 0.0 = the bare plane.
    lines_active: f32,
    // World axes the plane's 2D grid coordinates are read along.
    axis_u: vec4<f32>,
    axis_v: vec4<f32>,
    // The point the fade below is measured from: the centre of the cell the
    // caret stands on. World space, in all three axes — unlike everything
    // above, which is in the plane's own two. `w` is unused padding.
    fog_origin: vec4<f32>,
    // World-space footprints of multi-cell nodes: `xy = min.xz`,
    // `zw = max.xz`. Interior grid lines are suppressed inside these.
    footprints: array<vec4<f32>, 16>,
}

@group(#{MATERIAL_BIND_GROUP}) @binding(0) var<uniform> params: GridParams;

// Returns 1.0 iff both `a` and `b` lie inside the same footprint (world
// XZ coords). Used to suppress the grid line that separates them.
fn line_between_inside_same_footprint(a: vec2<f32>, b: vec2<f32>) -> f32 {
    for (var i: u32 = 0u; i < params.footprint_count; i = i + 1u) {
        let fp = params.footprints[i];
        let a_in = all(a >= fp.xy) && all(a <= fp.zw);
        let b_in = all(b >= fp.xy) && all(b <= fp.zw);
        if a_in && b_in {
            return 1.0;
        }
    }
    return 0.0;
}

@fragment
fn fragment(in: VertexOutput) -> @location(0) vec4<f32> {
    // The plane picks the two world axes its grid runs along, so the same
    // material works on the horizontal Y planes and the vertical Z faces.
    let world_pos = vec2<f32>(
        dot(in.world_position.xyz, params.axis_u.xyz),
        dot(in.world_position.xyz, params.axis_v.xyz),
    );

    let coord = world_pos / params.spacing;
    // Cells are corner-anchored: cell N covers [N, N+1), so the lines are the
    // integer coords themselves and a cell centre sits at half-integer.
    let grid = abs(fract(coord + 0.5) - 0.5);
    let line_width = fwidth(coord);

    var line_x = 1.0 - saturate(grid.x / (line_width.x * params.line_thickness));
    var line_y = 1.0 - saturate(grid.y / (line_width.y * params.line_thickness));

    // Suppress interior grid lines of multi-cell node footprints. The current
    // cell is floor(coord); the nearest line along each axis separates it from
    // the neighbour on the same side as the fragment. If both cells are inside
    // the same footprint we skip that line. Footprints are compared by cell
    // centre, hence the +0.5.
    let cell = floor(coord);
    let curr_center = (cell + vec2<f32>(0.5, 0.5)) * params.spacing;
    let side = sign(coord - (cell + vec2<f32>(0.5, 0.5)));
    let x_neighbour = (vec2<f32>(cell.x + side.x, cell.y) + vec2<f32>(0.5, 0.5)) * params.spacing;
    let y_neighbour = (vec2<f32>(cell.x, cell.y + side.y) + vec2<f32>(0.5, 0.5)) * params.spacing;
    let suppress_x = line_between_inside_same_footprint(curr_center, x_neighbour);
    let suppress_y = line_between_inside_same_footprint(curr_center, y_neighbour);
    line_x = line_x * (1.0 - suppress_x);
    line_y = line_y * (1.0 - suppress_y);
    let lines = max(line_x, line_y);

    let density = max(line_width.x, line_width.y);
    let density_blend = smoothstep(0.2, 0.6, density);

    // Without lines the distant average has nothing to average either: both
    // collapse to the bare plane, so a volume the caret is not in stays one
    // flat grey surface at every distance.
    let grid_color = mix(params.plane_color, params.line_color, lines * params.lines_active);
    let avg_color = mix(params.plane_color, params.line_color, 0.3 * params.lines_active);
    var color = mix(grid_color, avg_color, density_blend);

    // The surface's own outline: its four mesh edges, drawn whether or not the
    // interior lines are. The planes blend and so never reach the depth
    // buffer, which leaves the depth cue's rim and crease blind to them — this
    // is the only thing that says where a volume ends. `border_color` marks
    // the caret's own volume; every other one is outlined in its line colour.
    if all(params.border_min < params.border_max) {
        let d_x = min(
            abs(world_pos.x - params.border_min.x),
            abs(world_pos.x - params.border_max.x),
        );
        let d_y = min(
            abs(world_pos.y - params.border_min.y),
            abs(world_pos.y - params.border_max.y),
        );
        let bw = fwidth(world_pos) * params.line_thickness * params.border_thickness;
        let on_border = max(
            1.0 - saturate(d_x / bw.x),
            1.0 - saturate(d_y / bw.y),
        );
        let edge_color = select(params.line_color, params.border_color, params.border_active > 0.5);
        color = vec4<f32>(
            mix(color.rgb, edge_color.rgb, on_border),
            max(color.a, on_border * edge_color.a),
        );
    }

    // Measured in three axes from the caret, not in the plane's own two from
    // the origin, and both halves of that matter.
    //
    // `world_pos` drops whichever axis the surface stands on — a Z face's own
    // Z, a floor's Y — so the fade it yields is a cylinder around exactly the
    // axis that surface is displaced along, and a face sitting far down the
    // graph never faded for sitting there at all. A sphere has no privileged
    // axis, so it grades every orientation alike.
    //
    // And it hangs from the caret rather than the world origin, so what is
    // being worked on is what stays lit. `fog_origin` is baked in at spawn:
    // a caret move rebuilds the scene, the same way `lod` reads its grading.
    let dist = length(in.world_position.xyz - params.fog_origin.xyz);
    let fade = 1.0 - saturate((dist - params.fade_start) / (params.fade_end - params.fade_start));

    let out_color = vec4<f32>(color.rgb, color.a * fade);

#ifdef OIT_ENABLED
    // Submit fragment to OIT layer buffer, then discard so the regular
    // forward pass doesn't also write blended color.
    oit_draw(in.position, out_color);
    discard;
#endif

    return out_color;
}
