use bevy::prelude::*;

/// Edge length of one grid cell in world units.
pub const CELL: f32 = 1.0;

/// Layout-to-world scale. Layout space holds non-negative cell addresses; layout
/// +Y maps to world -Y (down) and layout +Z to world -Z (causal Input -> Output).
pub const LAYOUT_SCALE: Vec3 = Vec3::new(CELL, -CELL, -CELL);

/// Returns the cell's origin corner (cell `N` spans `[N, N+1)`), not its centre.
pub fn layout_to_world(pos: Vec3) -> Vec3 {
    pos * LAYOUT_SCALE
}

pub fn cell_center_world(cell: IVec3) -> Vec3 {
    layout_to_world(cell.as_vec3() + Vec3::splat(0.5))
}

/// Inverse of `layout_to_world`; `floor` the result to get the cell address.
pub fn world_to_layout(world: Vec3) -> Vec3 {
    world / LAYOUT_SCALE
}

/// World-space AABB of the inclusive cell range `min..=max`, widened by `pad`
/// cells per side. Re-normalised, since `LAYOUT_SCALE` flips Y and Z.
pub fn layout_range_to_world(min: Vec3, max: Vec3, pad: f32) -> (Vec3, Vec3) {
    let a = layout_to_world(min - Vec3::splat(pad));
    let b = layout_to_world(max + Vec3::splat(1.0 + pad));
    (a.min(b), a.max(b))
}

/// Caret thickness in world units, shared by NORMAL edges and INSERT slabs.
const CARET_THICKNESS: f32 = CELL / 30.0;

const CARET_FACE_ALPHA: f32 = 0.8;

/// Not spent while `CARET_ALPHA_MODE` is opaque.
const CARET_EDGE_ALPHA: f32 = 0.7;

/// Opaque because OIT keeps only a fixed number of fragments per pixel, chosen by draw
/// order, so behind nested volumes the nearest one (the caret) could be dropped.
const CARET_ALPHA_MODE: AlphaMode = AlphaMode::Opaque;

/// Linear brightness the tonemapper (TonyMcMapface, HDR camera) maps to #FFFFFF.
pub const DISPLAY_WHITE: f32 = 8.0;

/// INSERT-mode caret: slabs on the cell's two origin-facing faces (YZ and XY),
/// where a `Return` resp. `Space` insert would open a new layer.
pub fn cell_caret_faces(cell: Vec3) -> Vec<RenderObject> {
    let a = layout_to_world(cell);
    let b = layout_to_world(cell + Vec3::ONE);
    let (lo, hi) = (a.min(b), a.max(b));
    let center = (lo + hi) * 0.5;
    let span = hi - lo;
    let t = CARET_THICKNESS;
    // Grown by half the thickness at each edge, flush with the NORMAL outline.
    let grown = span + Vec3::splat(t);
    let material = || StandardMaterial {
        base_color: Color::LinearRgba(LinearRgba::new(
            DISPLAY_WHITE,
            DISPLAY_WHITE,
            DISPLAY_WHITE,
            CARET_FACE_ALPHA,
        )),
        alpha_mode: CARET_ALPHA_MODE,
        cull_mode: None,
        unlit: true,
        ..default()
    };
    vec![
        RenderObject {
            mesh: Cuboid::new(t, grown.y, grown.z).mesh().build(),
            material: material(),
            transform: Transform::from_translation(Vec3::new(lo.x, center.y, center.z)),
        },
        RenderObject {
            mesh: Cuboid::new(grown.x, grown.y, t).mesh().build(),
            material: material(),
            transform: Transform::from_translation(Vec3::new(center.x, center.y, hi.z)),
        },
    ]
}

/// Wireframe outline of the cell at `cell`: the selection caret.
pub fn cell_caret_edges(cell: Vec3) -> Vec<RenderObject> {
    cell_caret_edges_at(cell, DISPLAY_WHITE)
}

/// Grey of the pointer's caret; below 1.0, where the tonemapper still has slope.
pub const HOVER_GREY: f32 = 0.25;

/// Scale of the pointer's outline within its cell, so it never z-fights the caret.
pub const HOVER_CARET_INSET: f32 = 0.88;

const GUIDE_THICKNESS: f32 = CARET_THICKNESS;

/// Unit cube stretched into every guide; the dash pattern is in world units.
pub fn guide_mesh() -> Mesh {
    Cuboid::new(1.0, 1.0, 1.0).mesh().build()
}

/// Blended so the grid under the tile survives (costs one OIT slot per tile).
pub const GUIDE_TILE_ALPHA: f32 = 0.55;

/// The one-cell quad closing a guide, facing along `axis`.
pub fn guide_tile_mesh(axis: usize) -> Mesh {
    let normal = match axis {
        0 => Vec3::X,
        1 => Vec3::Y,
        _ => Vec3::Z,
    };
    Plane3d::new(normal, Vec2::splat(CELL * 0.5)).mesh().build()
}

/// Layout span from the cell's face to the volume's; `None` where they coincide.
fn guide_span(
    cell: IVec3,
    min: IVec3,
    max: IVec3,
    axis: usize,
    greater: bool,
) -> Option<(f32, f32)> {
    // The cell spans `[c, c+1]` on this axis, the volume `[min, max+1]`.
    let span = if greater {
        ((cell[axis] + 1) as f32, (max[axis] + 1) as f32)
    } else {
        (cell[axis] as f32, min[axis] as f32)
    };
    (span.0 != span.1).then_some(span)
}

/// Transform for `guide_mesh` from the cell's face along `axis` to the greater or
/// lesser face of the volume `min..=max` (inclusive cell addresses).
pub fn cell_guide(
    cell: IVec3,
    min: IVec3,
    max: IVec3,
    axis: usize,
    greater: bool,
) -> Option<Transform> {
    let (from, to) = guide_span(cell, min, max, axis, greater)?;
    let centre = cell.as_vec3() + Vec3::splat(0.5);
    let mut near = centre;
    near[axis] = from;
    let mut far = centre;
    far[axis] = to;
    // Convert both ends: `LAYOUT_SCALE` negates Y and Z.
    let (near, far) = (layout_to_world(near), layout_to_world(far));
    let mut scale = Vec3::splat(GUIDE_THICKNESS);
    scale[axis] = (far[axis] - near[axis]).abs();
    Some(Transform::from_translation((near + far) * 0.5).with_scale(scale))
}

/// Transform for `guide_tile_mesh` on the cell the guide ends on, lifted inward
/// by `BODY_FACE_LIFT` so it doesn't z-fight the grid surface there.
pub fn cell_guide_tile(
    cell: IVec3,
    min: IVec3,
    max: IVec3,
    axis: usize,
    greater: bool,
) -> Option<Transform> {
    let (_, face) = guide_span(cell, min, max, axis, greater)?;
    let mut at = cell.as_vec3() + Vec3::splat(0.5);
    let inward = if greater {
        -BODY_FACE_LIFT
    } else {
        BODY_FACE_LIFT
    };
    at[axis] = face + inward;
    Some(Transform::from_translation(layout_to_world(at)))
}

/// Offset from a cell's origin corner to its centre, in world orientation.
pub fn cell_centre_offset() -> Vec3 {
    layout_to_world(Vec3::splat(0.5))
}

/// `cell_caret_edges` at a chosen brightness.
pub fn cell_caret_edges_at(cell: Vec3, level: f32) -> Vec<RenderObject> {
    let a = layout_to_world(cell);
    let b = layout_to_world(cell + Vec3::ONE);
    let (lo, hi) = (a.min(b), a.max(b));
    let center = (lo + hi) * 0.5;
    let span = hi - lo;
    let t = CARET_THICKNESS;
    let mut out = Vec::with_capacity(12);
    for axis in 0..3usize {
        // The two axes the edge is offset along; the edge runs along `axis`.
        let (u, v) = match axis {
            0 => (1usize, 2usize),
            1 => (0usize, 2usize),
            _ => (0usize, 1usize),
        };
        let mut size = Vec3::splat(t);
        size[axis] = span[axis] + t;
        for (su, sv) in [(-1.0f32, -1.0f32), (-1.0, 1.0), (1.0, -1.0), (1.0, 1.0)] {
            let mut pos = center;
            pos[u] = center[u] + su * span[u] * 0.5;
            pos[v] = center[v] + sv * span[v] * 0.5;
            out.push(RenderObject {
                mesh: Cuboid::new(size.x, size.y, size.z).mesh().build(),
                material: StandardMaterial {
                    base_color: Color::LinearRgba(LinearRgba::new(
                        level,
                        level,
                        level,
                        CARET_EDGE_ALPHA,
                    )),
                    alpha_mode: CARET_ALPHA_MODE,
                    cull_mode: None,
                    unlit: true,
                    ..default()
                },
                transform: Transform::from_translation(pos),
            });
        }
    }
    out
}

pub struct RenderObject {
    pub mesh: Mesh,
    pub material: StandardMaterial,
    pub transform: Transform,
}

/// A body face with text printed on it (e.g. an Input's name on its top face).
/// The spawner rasterises the texture; it alone has `Assets<Image>`.
pub struct RenderTextFace {
    pub mesh: Mesh,
    pub transform: Transform,
    /// Everything but `base_color_texture`, which the spawner supplies.
    pub material: StandardMaterial,
    pub text: String,
    pub cells: u32,
    /// The body's colour under this face.
    pub background: FaceBackground,
}

/// Samples of the body's colour field under a printed face, along and across.
/// Odd across, so a sample lands on the field's kink mid-face.
const FACE_BACKGROUND_ALONG: usize = 9;
const FACE_BACKGROUND_ACROSS: usize = 5;

/// Samples per cell of a body's colour field when its shell is cut.
const BODY_FIELD_SAMPLES_PER_CELL: usize = 4;

/// The body's colour under a printed face, sampled on a small grid.
/// `along` (body length) maps to texture `u`, `across` (face width, -X to +X) to
/// `v`. The samples double as the spawner's texture cache key.
pub struct FaceBackground {
    pub along: usize,
    pub across: usize,
    /// `along * across` colours, row major with `across` varying fastest.
    pub samples: Vec<Color>,
}

impl FaceBackground {
    pub fn flat(color: Color) -> Self {
        Self {
            along: 1,
            across: 1,
            samples: vec![color],
        }
    }

    /// The colour at `(along, across)`, both `0..=1`, bilinear between samples.
    pub fn sample(&self, along: f32, across: f32) -> LinearRgba {
        let pick = |a: usize, c: usize| {
            self.samples[a.min(self.along - 1) * self.across + c.min(self.across - 1)].to_linear()
        };
        let axis = |t: f32, count: usize| {
            let x = t.clamp(0.0, 1.0) * (count - 1) as f32;
            let lower = x.floor();
            (lower as usize, x - lower)
        };
        let (a, fa) = axis(along, self.along);
        let (c, fc) = axis(across, self.across);
        pick(a, c)
            .mix(&pick(a, c + 1), fc)
            .mix(&pick(a + 1, c).mix(&pick(a + 1, c + 1), fc), fa)
    }

    /// Cache key: grid size and the samples as sRGB bytes.
    pub fn key(&self) -> (usize, usize, Vec<[u8; 4]>) {
        (
            self.along,
            self.across,
            self.samples
                .iter()
                .map(|c| c.to_srgba().to_u8_array())
                .collect(),
        )
    }
}

/// Gain that lifts the eight-bit face texture (stored divided by `DISPLAY_WHITE`)
/// back up, so glyphs reach display white and the background its true colour.
fn face_material() -> StandardMaterial {
    StandardMaterial {
        base_color: Color::LinearRgba(LinearRgba::new(
            DISPLAY_WHITE,
            DISPLAY_WHITE,
            DISPLAY_WHITE,
            1.0,
        )),
        unlit: true,
        ..default()
    }
}

pub struct RenderNode {
    /// `None` for nodes drawn purely as strands or loose objects; the node
    /// entity is still spawned so picking and selection keep working.
    pub node: Option<RenderObject>,
    pub anchors: std::collections::HashMap<crate::model::anchor::Id, RenderAnchor>,
    /// Strands owned by the node itself, e.g. a Pattern's band.
    pub strands: Vec<RenderStrand>,
    /// Unpickable extra meshes, e.g. a Constant's line and dot.
    pub objects: Vec<RenderObject>,
    pub labels: Vec<RenderLabel>,
    pub text_faces: Vec<RenderTextFace>,
}

pub struct RenderAnchor {
    /// Hover-pick point and edge endpoint, at the centre of the anchor sheet.
    pub pick_center: Vec3,
    pub strands: Vec<RenderStrand>,
    /// Neutral sheet for anchors that carry no strands (Output,
    /// Match), so they stay visible and pickable.
    pub plain_body: Option<RenderObject>,
}

/// One leaf's strand inside an anchor; the ribbon between anchors is in `edge.rs`.
/// Exactly one of `band` (a type) and `line` (a literal) is present.
pub struct RenderStrand {
    pub band: Option<RenderObject>,
    pub band_label: Option<RenderLabel>,
    /// Thin segment spanning the anchor's depth at its Y-middle.
    pub line: Option<RenderObject>,
    /// The literal, placed in screen space past the line's tip.
    pub line_label: Option<RenderLabel>,
}

pub struct RenderLabel {
    pub text: String,
    pub color: Color,
    pub font_size: f32,
    pub world_pos: Vec3,
    pub offset: Vec2,
    pub align: LabelAlign,
}

/// Horizontal anchoring of a label on its point; vertically it is always centred.
#[derive(Clone, Copy)]
pub enum LabelAlign {
    Centered,
    LeftEdge,
}

/// Height of a band strand, and the pitch of anchor rows (one cell per member).
pub const STRAND_BAND_HEIGHT: f32 = CELL;
const ANCHOR_HALF_DEPTH: f32 = CELL / 4.0;
/// Full Z-depth of an anchor sheet: the half of its cell facing the node body.
const ANCHOR_DEPTH: f32 = 2.0 * ANCHOR_HALF_DEPTH;
/// Y-thickness of a strand drawn as a line; `edge` derives its ribbon from it.
pub const STRAND_LINE_THICKNESS: f32 = CELL / 20.0;
/// Radius of the dot a Constant's value line starts at.
const CONSTANT_DOT_RADIUS: f32 = CELL * 0.05;
/// World-space gap between the line's tip and its value label.
const VALUE_LABEL_Z_PADDING: f32 = CELL / 30.0;
/// Font size of a band's letter and a line's literal.
const STRAND_WORD_FONT_SIZE: f32 = 14.0;
const ANCHOR_CAPTION_FONT_SIZE: f32 = 12.0;
/// Colour of all floating labels; grey so the white names on bodies dominate.
const LABEL_COLOR: Color = Color::srgb(0.78, 0.78, 0.82);
/// Pixel offset of an anchor's letter (below) and caption (above) from the row
/// middle; the letter drops even without a caption so a row stays aligned.
const ANCHOR_WORD_STACK_HALF: f32 = 8.0;
/// Advance width of the monospace label font, as a fraction of its size.
const MONO_ADVANCE: f32 = 0.6;
/// Offset from a type letter's centre to its left edge, where a caption starts.
const TYPE_LETTER_HALF_WIDTH: f32 = STRAND_WORD_FONT_SIZE * MONO_ADVANCE * 0.5;
/// Lift of a text face above its body face, enough to clear the depth buffer.
const BODY_FACE_LIFT: f32 = CELL / 500.0;

/// Vertical sort key of a sum type's rows (higher is drawn higher); `None` for
/// variants that claim no row.
fn type_order(t: &crate::infer::EType) -> Option<u8> {
    match t {
        crate::infer::EType::None => Some(0),
        crate::infer::EType::Bool(..) => Some(1),
        crate::infer::EType::Char(..) => Some(2),
        crate::infer::EType::Int(..) => Some(3),
        crate::infer::EType::String(..) => Some(4),
        _ => None,
    }
}

/// The letter a strand is labelled with; `none` gets one too, as its value is its type.
fn type_letter(t: &crate::infer::EType) -> &'static str {
    match t {
        crate::infer::EType::Bool(..) => "b",
        crate::infer::EType::Char(..) => "c",
        crate::infer::EType::Int(..) => "i",
        crate::infer::EType::String(..) => "s",
        crate::infer::EType::None => "n",
        _ => "?",
    }
}

/// Strand colour for type `t` (Okabe-Ito, colour-blind safe); opaque so strands
/// write depth for the depth cue.
pub fn strand_color(t: &crate::infer::EType) -> Color {
    match t {
        // reddish purple, #CC79A7
        crate::infer::EType::Bool(..) => Color::srgb_u8(204, 121, 167),
        // bluish green, #009E73
        crate::infer::EType::Char(..) => Color::srgb_u8(0, 158, 115),
        // blue, #0072B2
        crate::infer::EType::Int(..) => Color::srgb_u8(0, 114, 178),
        // orange, #E69F00
        crate::infer::EType::String(..) => Color::srgb_u8(230, 159, 0),
        // vermillion, #D55E00
        crate::infer::EType::None => Color::srgb_u8(213, 94, 0),
        // Pending/undecided: neutral grey, outside the palette.
        _ => Color::srgb(0.5, 0.5, 0.5),
    }
}

/// The two grid cells `p` (0..=1) falls between and the blend factor between them.
/// `blur` is the transition width as a share of the centre distance (0 = step,
/// 1 = ramp); the outer half cells clamp to the edge cell.
fn grid_blend(p: f32, cells: usize, blur: f32) -> (usize, usize, f32) {
    // In cells, with centres on the whole numbers.
    let x = p * cells as f32 - 0.5;
    let lower = x.floor();
    let across = x - lower;
    let last = cells as isize - 1;
    (
        (lower as isize).clamp(0, last) as usize,
        (lower as isize + 1).clamp(0, last) as usize,
        // `EPSILON` so a zero blur degenerates to a step.
        (0.5 + (across - 0.5) / blur.max(f32::EPSILON)).clamp(0.0, 1.0),
    )
}

/// World-space Y offset of leaf row `index` from the anchor's own (first) row.
pub fn leaf_row_offset(index: usize) -> f32 {
    index as f32 * LAYOUT_SCALE.y.signum() * STRAND_BAND_HEIGHT
}
/// Order of two same-kind leaves by value, descending; `Less` puts `a` above `b`.
/// Integers compare numerically, unparsable ones last.
fn literal_order(a: &crate::infer::EType, b: &crate::infer::EType) -> std::cmp::Ordering {
    match (crate::infer::leaf_literal(a), crate::infer::leaf_literal(b)) {
        (None, None) => std::cmp::Ordering::Equal,
        (None, Some(_)) => std::cmp::Ordering::Less,
        (Some(_), None) => std::cmp::Ordering::Greater,
        (Some(x), Some(y)) => match a {
            crate::infer::EType::Int(_) => match (x.parse::<i128>().ok(), y.parse::<i128>().ok()) {
                (Some(x), Some(y)) => y.cmp(&x),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => y.cmp(x),
            },
            _ => y.cmp(x),
        },
    }
}

/// The row-claiming leaves of `t` in stacking order: `type_order`, then `literal_order`.
pub fn ordered_supported_leaves(t: &crate::infer::EType) -> Vec<crate::infer::EType> {
    let mut leaves = crate::infer::row_leaves(t);
    let kind = |leaf: &crate::infer::EType| type_order(leaf).unwrap_or(u8::MAX);
    leaves.sort_by(|a, b| kind(b).cmp(&kind(a)).then_with(|| literal_order(a, b)));
    leaves
}

/// The rows an anchor draws, each with its row index in the declared type's layout.
/// A run that reached the anchor keeps only the row its value took (narrowed to
/// the value), or every row if the value matches none.
pub fn drawn_rows(
    declared: &crate::infer::EType,
    taken: Option<&crate::infer::EType>,
) -> Vec<(usize, crate::infer::EType)> {
    let rows = ordered_supported_leaves(declared);
    let Some(taken) = taken else {
        return rows.into_iter().enumerate().collect();
    };
    match rows
        .iter()
        .position(|row| crate::infer::types_match(row, taken))
    {
        Some(index) => vec![(index, taken.clone())],
        None => rows.into_iter().enumerate().collect(),
    }
}

/// World-space Y of the top and bottom of `span` within the leaf row centred at
/// `row_center_y`, top (larger Y) first.
pub fn row_span_world_y(row_center_y: f32, span: &crate::infer::RowSpan) -> (f32, f32) {
    let step = LAYOUT_SCALE.y.signum() * STRAND_BAND_HEIGHT;
    let row_top = row_center_y - step * 0.5;
    (row_top + span.top * step, row_top + span.bottom * step)
}

/// The literal a leaf carries: its own, else the anchor's `graph_value`.
/// `none` never carries one (its value is its type), even if the anchor does.
fn leaf_value_text(leaf: &crate::infer::EType, graph_value: Option<&str>) -> Option<String> {
    if matches!(leaf, crate::infer::EType::None) {
        return None;
    }
    crate::infer::leaf_literal(leaf)
        .or(graph_value)
        .map(str::to_string)
}

/// True when a leaf is drawn as a thin line rather than as a band: it is
/// `none`, whose value is its type, or a literal is pinned to it.
pub fn leaf_is_drawn_as_line(leaf: &crate::infer::EType, graph_value: Option<&str>) -> bool {
    matches!(leaf, crate::infer::EType::None) || leaf_value_text(leaf, graph_value).is_some()
}

/// The literal an input anchor's strands are drawn with: a parameter or cast input
/// shows one only once a run settled it; Output, Tunnel and Match show the incoming one.
pub fn input_anchor_value(
    flat_graph: &crate::model::expr_graph::ExprGraph,
    input_anchor: &crate::model::anchor::Id,
    known: &crate::infer::Known,
) -> Option<String> {
    let node_id = flat_graph.anchor_to_node.get(input_anchor)?;
    match flat_graph.nodes.get(node_id)? {
        crate::model::node::ENode::FunctionCall { .. }
        | crate::model::node::ENode::TypeCast { .. } => known
            .at_input(flat_graph, input_anchor)
            .and_then(crate::infer::leaf_literal)
            .map(str::to_string),
        crate::model::node::ENode::Output { .. }
        | crate::model::node::ENode::Tunnel { .. }
        | crate::model::node::ENode::Match { .. } => {
            crate::infer::incoming_anchor_literal(flat_graph, input_anchor, known)
        }
        // Everything else has no input anchor to draw.
        _ => None,
    }
}

/// Whether an edge's strand is a line where it leaves and where it lands; the ribbon
/// morphs between the two. Without `landing` it keeps its source shape.
pub fn strand_ends_as_line(
    leaf: &crate::infer::EType,
    source_value: Option<&str>,
    landing: Option<(&crate::infer::EType, Option<&str>)>,
) -> (bool, bool) {
    let leaves_as_line = leaf_is_drawn_as_line(leaf, source_value);
    let lands_as_line = landing.map_or(leaves_as_line, |(row, target_value)| {
        leaf_is_drawn_as_line(row, target_value)
    });
    (leaves_as_line, lands_as_line)
}

/// The face of an anchor's band facing the node body (far face of an input, near
/// face of an output), where Match links attach instead of the cell centre.
pub fn anchor_body_face_world(anchor_world_pos: Vec3, is_input: bool) -> Vec3 {
    let sign = if is_input { -1.0 } else { 1.0 };
    Vec3::new(
        anchor_world_pos.x,
        anchor_world_pos.y,
        anchor_world_pos.z + sign * ANCHOR_DEPTH,
    )
}

/// The +Z boundary of an input anchor's cell: where an edge stops that the anchor
/// doesn't accept, leaving the empty half cell as a visible gap.
pub fn input_cell_near_boundary_world(anchor_world_pos: Vec3) -> Vec3 {
    anchor_world_pos + Vec3::Z * (CELL * 0.5)
}

/// World centre of the cell a Pattern names its arm's type on.
pub fn pattern_band_world(layout_node: &crate::layout::LayoutNode, extra_offset: IVec3) -> Vec3 {
    cell_center_world(
        layout_node.pos + extra_offset + IVec3::new(0, 0, crate::layout::PATTERN_TYPE_LOCAL_Z),
    )
}

/// World centre of the cell a TypeCast names its target type on.
pub fn cast_band_world(layout_node: &crate::layout::LayoutNode, extra_offset: IVec3) -> Vec3 {
    cell_center_world(layout_node.pos + extra_offset + IVec3::new(0, 0, crate::layout::CAST_TYPE_Z))
}

/// Whether a strand stack writes its letters; silenced where a neighbour already does.
#[derive(Clone, Copy)]
enum Lettering {
    Spelled,
    Silent,
}

/// How much of its cell a strand stack fills along Z.
#[derive(Clone, Copy)]
enum Span {
    /// The half facing the node body; both halves meet the cell centre.
    AnchorHalf { is_input: bool },
    /// The whole cell, centred on it, for an Input's declared type.
    WholeCell,
}

impl Span {
    const fn input() -> Self {
        Span::AnchorHalf { is_input: true }
    }

    const fn output() -> Self {
        Span::AnchorHalf { is_input: false }
    }

    fn depth(self) -> f32 {
        match self {
            Span::AnchorHalf { .. } => ANCHOR_DEPTH,
            Span::WholeCell => CELL,
        }
    }

    /// Direction from the sheet's centre toward its far end, where a literal's label goes.
    fn sign(self) -> f32 {
        match self {
            Span::AnchorHalf { is_input } => {
                if is_input {
                    -1.0
                } else {
                    1.0
                }
            }
            // Same as an input: the end the body lies behind.
            Span::WholeCell => -1.0,
        }
    }

    /// World Z of the sheet's centre, given the world Z of its cell's centre.
    fn z_center(self, cell_center_z: f32) -> f32 {
        match self {
            // The cell centre is the anchor's outward face.
            Span::AnchorHalf { .. } => cell_center_z + self.sign() * ANCHOR_HALF_DEPTH,
            Span::WholeCell => cell_center_z,
        }
    }
}

/// Build the stack of type strands at an anchor. `anchor_world_pos` is the centre
/// of the first row's cell; further rows go down. Leaves carrying a literal, and
/// `none`, are drawn as a line instead of a band.
fn build_anchor_strands(
    t: &crate::infer::EType,
    graph_value: Option<&str>,
    taken: Option<&crate::infer::EType>,
    anchor_world_pos: Vec3,
    span: Span,
    lettering: Lettering,
) -> Vec<RenderStrand> {
    let rows = drawn_rows(t, taken);
    if rows.is_empty() {
        return vec![];
    }
    let sign = span.sign();
    let full_depth = span.depth();
    let full_rect_z_center = span.z_center(anchor_world_pos.z);
    let line_tip_z = full_rect_z_center + sign * full_depth * 0.5;

    rows.into_iter()
        .map(|(k, leaf)| {
            let y_center = anchor_world_pos.y + leaf_row_offset(k);
            let color = strand_color(&leaf);
            let letter = type_letter(&leaf).to_string();
            let center = Vec3::new(anchor_world_pos.x, y_center, full_rect_z_center);
            if leaf_is_drawn_as_line(&leaf, graph_value) {
                // A literal writes its value past the tip; `none` writes its type
                // letter where a band's letter would sit.
                let (label_text, label_world, label_offset) =
                    match leaf_value_text(&leaf, graph_value) {
                        Some(value) => (
                            crate::infer::spell_literal(&leaf, &value),
                            Vec3::new(
                                anchor_world_pos.x,
                                y_center,
                                line_tip_z + sign * VALUE_LABEL_Z_PADDING,
                            ),
                            Vec2::ZERO,
                        ),
                        None => (letter, center, Vec2::new(0.0, ANCHOR_WORD_STACK_HALF)),
                    };
                RenderStrand {
                    band: None,
                    band_label: None,
                    line: Some(RenderObject {
                        mesh: Cuboid::new(0.0, STRAND_LINE_THICKNESS, full_depth)
                            .mesh()
                            .build(),
                        material: StandardMaterial {
                            base_color: color,
                            cull_mode: None,
                            unlit: true,
                            ..default()
                        },
                        transform: Transform::from_translation(center),
                    }),
                    line_label: match lettering {
                        Lettering::Spelled => Some(RenderLabel {
                            text: label_text,
                            color: LABEL_COLOR,
                            font_size: STRAND_WORD_FONT_SIZE,
                            world_pos: label_world,
                            offset: label_offset,
                            align: LabelAlign::Centered,
                        }),
                        Lettering::Silent => None,
                    },
                }
            } else {
                RenderStrand {
                    band: Some(RenderObject {
                        // Flat in X, matching the ribbon leaving it.
                        mesh: Cuboid::new(0.0, STRAND_BAND_HEIGHT, full_depth)
                            .mesh()
                            .build(),
                        material: StandardMaterial {
                            base_color: color,
                            cull_mode: None,
                            unlit: true,
                            ..default()
                        },
                        transform: Transform::from_translation(center),
                    }),
                    band_label: match lettering {
                        Lettering::Spelled => Some(RenderLabel {
                            text: letter,
                            color: LABEL_COLOR,
                            font_size: STRAND_WORD_FONT_SIZE,
                            world_pos: center,
                            offset: Vec2::new(0.0, ANCHOR_WORD_STACK_HALF),
                            align: LabelAlign::Centered,
                        }),
                        Lettering::Silent => None,
                    },
                    line: None,
                    line_label: None,
                }
            }
        })
        .collect()
}

/// Anchor from an inferred type: a strand stack, or the neutral grey body if the
/// type has no renderable leaves (e.g. `Pending`).
fn typed_anchor(
    t: &crate::infer::EType,
    graph_value: Option<&str>,
    taken: Option<&crate::infer::EType>,
    cell_center: Vec3,
    is_input: bool,
    lettering: Lettering,
) -> RenderAnchor {
    let strands = build_anchor_strands(
        t,
        graph_value,
        taken,
        cell_center,
        Span::AnchorHalf { is_input },
        lettering,
    );
    RenderAnchor {
        // The cell centre is the anchor's outward face, so edges meet it there.
        pick_center: cell_center,
        plain_body: strands
            .is_empty()
            .then(|| plain_anchor_body(cell_center, Span::AnchorHalf { is_input })),
        strands,
    }
}

/// A declared type drawn on its own cell like an input anchor (band or literal
/// line), or neutral grey if none is chosen yet. Used by Pattern arms, TypeCast
/// targets and Input types.
fn declared_type_cell(
    r#type: Option<&crate::model::r#type::EType>,
    cell_center: Vec3,
    span: Span,
    lettering: Lettering,
) -> (Vec<RenderStrand>, Vec<RenderObject>) {
    let etype = r#type
        .map(crate::infer::from_model_type)
        .unwrap_or(crate::infer::EType::Pending);
    let literal = r#type.and_then(crate::layout::value_of_etype);
    // No `taken`: a run narrows what arrives, never what was declared.
    let strands = build_anchor_strands(
        &etype,
        literal.as_deref(),
        None,
        cell_center,
        span,
        lettering,
    );
    let objects = strands
        .is_empty()
        .then(|| plain_anchor_body(cell_center, span))
        .into_iter()
        .collect();
    (strands, objects)
}

/// Neutral grey sheet for anchors without strands (unconstrained inputs, pending
/// outputs), filling the same span a strand would.
fn plain_anchor_body(cell_center: Vec3, span: Span) -> RenderObject {
    let center = Vec3::new(cell_center.x, cell_center.y, span.z_center(cell_center.z));
    RenderObject {
        mesh: Cuboid::new(0.0, STRAND_BAND_HEIGHT, span.depth())
            .mesh()
            .build(),
        material: StandardMaterial {
            base_color: strand_color(&crate::infer::EType::Pending),
            cull_mode: None,
            unlit: true,
            ..default()
        },
        transform: Transform::from_translation(center),
    }
}

/// Render data for one layout node. `extra_offset` (in cells) shifts pattern
/// sub-graph nodes; `flat_graph` holds every edge, as `layout_graph` may be a
/// node-only sub-layout.
pub fn layoutnode_to_rendernode(
    layout_node: &crate::layout::LayoutNode,
    layout_graph: &crate::layout::LayoutGraph,
    flat_graph: &crate::model::expr_graph::ExprGraph,
    function_declarations: &std::collections::HashMap<
        crate::model::function_declaration::FunctionDeclarationId,
        crate::model::function_declaration::FunctionDeclaration,
    >,
    // Only the literals are read; rows always follow the declared type.
    known: &crate::infer::Known,
    extra_offset: IVec3,
) -> RenderNode {
    let graph = &layout_graph.graph;
    let cell = |x: i32, y: i32, z: i32| {
        cell_center_world(layout_node.pos + extra_offset + IVec3::new(x, y, z))
    };
    let node = graph.nodes.get(&layout_node.node_id).unwrap();
    match node {
        // Declared type cell, then a body in that type's colour with the name on
        // top, then the output anchor.
        crate::model::node::ENode::Input {
            name,
            r#type,
            output_anchor,
        } => {
            let name_depth = crate::layout::name_body_cells(name);
            let type_world = cell(0, 0, crate::layout::INPUT_TYPE_Z);
            let output_world = cell(0, 0, crate::layout::INPUT_NAME_Z + name_depth);
            // Base type, literal stripped: an Input's value comes from the prompt.
            let output_etype = r#type
                .as_ref()
                .map(|t| crate::infer::base_type_of(&crate::infer::from_model_type(t)))
                .unwrap_or(crate::infer::EType::Pending);
            let output_value = crate::infer::anchor_literal(flat_graph, output_anchor, known);
            // A drawn-only input cell in front of the node (outside the volume, not
            // pickable), showing the offered type and the prompt index.
            let input_world = cell(0, 0, -1);
            // Shows the prompt's answer as soon as it is offered; the output anchor
            // only once the Input is evaluated.
            let offered = known.offered_at(&layout_node.node_id);
            let input_strands = build_anchor_strands(
                &output_etype,
                offered.and_then(crate::infer::leaf_literal),
                offered,
                input_world,
                Span::input(),
                Lettering::Spelled,
            );
            // Same point `build_anchor_strands` centres the first row's letter on.
            let index_label_world = Vec3::new(
                input_world.x,
                input_world.y,
                Span::input().z_center(input_world.z),
            );
            let index_label =
                layout_graph
                    .input_index(&layout_node.node_id)
                    .map(|index| RenderLabel {
                        text: format!("[{}]", index),
                        color: LABEL_COLOR,
                        font_size: ANCHOR_CAPTION_FONT_SIZE,
                        world_pos: index_label_world,
                        // Half a line above the middle, left-aligned with the letter.
                        offset: Vec2::new(-TYPE_LETTER_HALF_WIDTH, -ANCHOR_WORD_STACK_HALF),
                        align: LabelAlign::LeftEdge,
                    });
            let body_color = strand_color(&output_etype);
            // Whole cell, so the value runs through it; silent, since the band in
            // front already spelled the type.
            let (type_strands, type_objects) = declared_type_cell(
                r#type.as_ref(),
                type_world,
                Span::WholeCell,
                Lettering::Silent,
            );
            let cell_x = LAYOUT_SCALE.x.abs();
            let cell_y = LAYOUT_SCALE.y.abs();
            let cell_z = LAYOUT_SCALE.z.abs();
            // Midpoint of the first and last name cell.
            let body_center = (cell(0, 0, crate::layout::INPUT_NAME_Z)
                + cell(0, 0, crate::layout::INPUT_NAME_Z + name_depth - 1))
                * 0.5;
            // One cell tall: an Input declares a leaf type, never a sum.
            let body_size = Vec3::new(cell_x, cell_y, name_depth as f32 * cell_z);
            // Layout +Y is world -Y, so the top face is half a cell above the centre.
            let top_y = body_center.y + cell_y * 0.5;
            // Unlit, so the body and the name face on it match exactly.
            let body_material = StandardMaterial {
                base_color: body_color,
                unlit: true,
                ..default()
            };
            let name_face = RenderTextFace {
                // Width runs along local +X, height along local +Y; the
                // rotation below maps those onto world −Z and −X.
                mesh: Rectangle::new(name_depth as f32 * cell_z, cell_x)
                    .mesh()
                    .build(),
                transform: Transform {
                    translation: Vec3::new(body_center.x, top_y + BODY_FACE_LIFT, body_center.z),
                    // Lay the XY rectangle flat and turn it so the text reads along
                    // world -Z (left to right on screen), right-handed so it isn't mirrored.
                    rotation: Quat::from_rotation_y(std::f32::consts::FRAC_PI_2)
                        * Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2),
                    scale: Vec3::ONE,
                },
                material: face_material(),
                text: name.clone(),
                cells: name_depth as u32,
                background: FaceBackground::flat(body_color),
            };
            RenderNode {
                node: Some(RenderObject {
                    mesh: Cuboid::new(body_size.x, body_size.y, body_size.z)
                        .mesh()
                        .build(),
                    material: body_material,
                    transform: Transform::from_translation(body_center),
                }),
                anchors: std::collections::HashMap::from([(
                    output_anchor.clone(),
                    RenderAnchor {
                        pick_center: output_world,
                        strands: build_anchor_strands(
                            &output_etype,
                            output_value.as_deref(),
                            None,
                            output_world,
                            Span::output(),
                            Lettering::Spelled,
                        ),
                        plain_body: None,
                    },
                )]),
                strands: input_strands.into_iter().chain(type_strands).collect(),
                objects: type_objects,
                labels: index_label.into_iter().collect(),
                text_faces: vec![name_face],
            }
        }
        // A literal: a dot in body cell `0|0`, its value line leaving through `0|1`.
        crate::model::node::ENode::Constant {
            r#type,
            output_anchor,
        } => {
            let body_world = cell(0, 0, 0);
            let output_world = cell(0, 0, 1);
            let output_etype = crate::infer::from_model_type(r#type);
            let output_value = crate::layout::value_of_etype(r#type);
            let color = strand_color(&output_etype);
            // The anchor-facing half of the body cell, meeting the anchor's line at
            // the cell boundary.
            let half_depth = LAYOUT_SCALE.z.abs() * 0.5;
            let line_center = Vec3::new(
                body_world.x,
                body_world.y,
                // Layout +Z is world -Z: the anchor side is at lower world Z.
                body_world.z - half_depth * 0.5,
            );
            let line = RenderObject {
                mesh: Cuboid::new(0.0, STRAND_LINE_THICKNESS, half_depth)
                    .mesh()
                    .build(),
                material: StandardMaterial {
                    base_color: color,
                    cull_mode: None,
                    unlit: true,
                    ..default()
                },
                transform: Transform::from_translation(line_center),
            };
            // Where the value begins; white, since the line already carries the type.
            let dot = RenderObject {
                mesh: Sphere::new(CONSTANT_DOT_RADIUS).mesh().build(),
                material: StandardMaterial {
                    base_color: Color::WHITE,
                    unlit: true,
                    ..default()
                },
                transform: Transform::from_translation(body_world),
            };
            RenderNode {
                node: None,
                anchors: std::collections::HashMap::from([(
                    output_anchor.clone(),
                    RenderAnchor {
                        pick_center: output_world,
                        strands: build_anchor_strands(
                            &output_etype,
                            output_value.as_deref(),
                            None,
                            output_world,
                            Span::output(),
                            Lettering::Spelled,
                        ),
                        plain_body: None,
                    },
                )]),
                strands: vec![],
                objects: vec![line, dot],
                labels: vec![],
                text_faces: vec![],
            }
        }
        // Input `0|0`, gap `0|1`, target type `0|2`, output `0|3`: a one-arm Match rhythm.
        crate::model::node::ENode::TypeCast {
            r#type,
            input_anchor,
            output_anchor,
        } => {
            let input_world = cell(0, 0, 0);
            let body_world = cast_band_world(layout_node, extra_offset);
            let output_world = cell(0, 0, crate::layout::CAST_OUTPUT_Z);
            // `Sum(target, none)` for a cast that can fail, `Pending` until input and
            // target exist (`infer::type_cast_output_type`).
            let output_etype =
                crate::infer::anchor_type(flat_graph, output_anchor, function_declarations)
                    .unwrap_or(crate::infer::EType::Pending);
            let input_etype =
                crate::infer::incoming_anchor_type(flat_graph, input_anchor, function_declarations);
            let elim_value = r#type.as_ref().and_then(crate::layout::value_of_etype);
            // Built first: whether the target cell speaks depends on this one.
            let output_anchor_render = typed_anchor(
                &output_etype,
                elim_value.as_deref(),
                known.at_output(flat_graph, output_anchor),
                output_world,
                false,
                Lettering::Spelled,
            );
            // Drawn like a Pattern's arm band; speaks only while the output anchor
            // draws nothing (e.g. nothing wired in), as it is then the only hint.
            let (strands, objects) = declared_type_cell(
                r#type.as_ref(),
                body_world,
                Span::input(),
                if output_anchor_render.strands.is_empty() {
                    Lettering::Spelled
                } else {
                    Lettering::Silent
                },
            );
            RenderNode {
                // No body of its own: the band is the node.
                node: None,
                anchors: std::collections::HashMap::from([
                    (
                        input_anchor.clone(),
                        match input_etype {
                            // A cast constrains nothing: its input shows whatever arrives.
                            Some(t) => {
                                let taken = known.at_input(flat_graph, input_anchor);
                                typed_anchor(
                                    &t,
                                    input_anchor_value(flat_graph, input_anchor, known).as_deref(),
                                    taken,
                                    input_world,
                                    true,
                                    Lettering::Spelled,
                                )
                            }
                            None => RenderAnchor {
                                pick_center: input_world,
                                strands: vec![],
                                plain_body: Some(plain_anchor_body(input_world, Span::input())),
                            },
                        },
                    ),
                    (output_anchor.clone(), output_anchor_render),
                ]),
                strands,
                objects,
                labels: vec![],
                text_faces: vec![],
            }
        }
        // Input anchors along `i|0`, body spanning the full width from `z=1` to
        // as deep as the function's name needs, output one cell behind it.
        crate::model::node::ENode::FunctionCall {
            function_declaration_id,
            input_anchors,
            output_anchor,
        } => {
            let function_declaration = function_declarations
                .get(function_declaration_id)
                .expect("function call refers to unknown function declaration");
            let width = input_anchors.len().max(1) as i32;
            // Must match `layout::node_shape`.
            let depth = crate::layout::name_body_cells(&function_declaration.name);
            let cell_x = LAYOUT_SCALE.x.abs();
            let cell_y = LAYOUT_SCALE.y.abs();
            let cell_z = LAYOUT_SCALE.z.abs();
            // A frustum from the input block (near face) to the output anchor (far
            // face), both top-aligned on row 0.
            let input_rows = input_anchors
                .iter()
                .map(|a| crate::infer::anchor_rows(flat_graph, a, function_declarations))
                .max()
                .unwrap_or(1);
            let output_rows =
                crate::infer::anchor_rows(flat_graph, output_anchor, function_declarations);
            let first_col = cell(0, 0, 0);
            let last_col = cell(width - 1, 0, 0);
            // Upper edge of row 0, shared by both faces.
            let top_y = first_col.y + cell_y * 0.5;
            // Front face of the first body cell and back face of the last.
            let near_z = cell(0, 0, 1).z + cell_z * 0.5;
            let far_z = cell(0, 0, depth).z - cell_z * 0.5;
            let body_center = Vec3::new(
                (first_col.x + last_col.x) * 0.5,
                top_y - input_rows.max(output_rows) as f32 * cell_y * 0.5,
                (near_z + far_z) * 0.5,
            );
            let quad = |x_min: f32, x_max: f32, y_top: f32, y_bottom: f32, z: f32| {
                // CCW seen from +Z, i.e. from in front of the near face.
                [
                    Vec3::new(x_min, y_bottom, z) - body_center,
                    Vec3::new(x_max, y_bottom, z) - body_center,
                    Vec3::new(x_max, y_top, z) - body_center,
                    Vec3::new(x_min, y_top, z) - body_center,
                ]
                .map(|v| v.to_array())
            };
            let base_quad = quad(
                first_col.x - cell_x * 0.5,
                last_col.x + cell_x * 0.5,
                top_y,
                top_y - input_rows as f32 * cell_y,
                near_z,
            );
            let top_quad = quad(
                first_col.x - cell_x * 0.5,
                first_col.x + cell_x * 0.5,
                top_y,
                top_y - output_rows as f32 * cell_y,
                far_z,
            );
            let output_world = cell(0, 0, depth + 1);
            // The type each input anchor shows, also used to paint the body. An
            // unconstrained parameter (`=`, `!=`) shows whatever arrives.
            let shown_input_types: Vec<Option<crate::infer::EType>> = input_anchors
                .iter()
                .enumerate()
                .map(|(i_anchor, anchor_id)| {
                    let declared = function_declaration
                        .inputs
                        .get(i_anchor)
                        .and_then(|param| param.r#type.clone());
                    declared.or_else(|| {
                        crate::infer::incoming_anchor_type(
                            flat_graph,
                            anchor_id,
                            function_declarations,
                        )
                    })
                })
                .collect();
            // The body blends from each input's colour at the near face to the
            // output's at the far face; declared types only, never run-narrowed.
            let input_leaf_rows: Vec<Vec<crate::infer::EType>> = shown_input_types
                .iter()
                .map(|t| t.as_ref().map(ordered_supported_leaves).unwrap_or_default())
                .collect();
            let output_leaf_rows = ordered_supported_leaves(&function_declaration.output_type);
            // Rows no type claims are grey, as `plain_anchor_body` draws them.
            let pending = strand_color(&crate::infer::EType::Pending).to_linear();
            let cell_color = |column: usize, row: usize| {
                input_leaf_rows
                    .get(column)
                    .and_then(|rows| rows.get(row))
                    .map(|leaf| strand_color(leaf).to_linear())
                    .unwrap_or(pending)
            };
            // Near-face colour at `(u, v)`, blended across columns and rows.
            let near_color = |u: f32, v: f32, blur: f32| {
                let (c0, c1, across) = grid_blend(u, width as usize, blur);
                let (r0, r1, down) = grid_blend(v, input_rows, blur);
                let row = |r: usize| cell_color(c0, r).mix(&cell_color(c1, r), across);
                row(r0).mix(&row(r1), down)
            };
            // And the far face, which is one column, so only its rows blend.
            let far_color = |v: f32, blur: f32| {
                let row_color = |row: usize| {
                    output_leaf_rows
                        .get(row)
                        .map(|leaf| strand_color(leaf).to_linear())
                        .unwrap_or(pending)
                };
                let (r0, r1, down) = grid_blend(v, output_rows, blur);
                row_color(r0).mix(&row_color(r1), down)
            };
            // Each end is exact at its face and blurs with distance from it, so the
            // inputs run together on the way to the output.
            let body_color_at =
                |u: f32, v: f32, w: f32| near_color(u, v, w).mix(&far_color(v, 1.0 - w), w);
            // The same sampling rate on all three axes.
            let sampled = |cells: usize| {
                let steps = cells * BODY_FIELD_SAMPLES_PER_CELL;
                (0..=steps).map(move |k| k as f32 / steps as f32)
            };
            let u_cuts: Vec<f32> = sampled(width as usize).collect();
            // Cuts from both faces, so they line up along the sides; the mesh merges them.
            let v_cuts: Vec<f32> = sampled(input_rows).chain(sampled(output_rows)).collect();
            let w_cuts: Vec<f32> = sampled(depth as usize).collect();
            // The roof patch under the name, sampled from the body's own field. The
            // body tapers in X but the face doesn't, hence `columns_at`.
            let columns_at = |w: f32| width as f32 - (width as f32 - 1.0) * w;
            let name_background = FaceBackground {
                along: FACE_BACKGROUND_ALONG,
                across: FACE_BACKGROUND_ACROSS,
                samples: (0..FACE_BACKGROUND_ALONG)
                    .flat_map(|a| {
                        let w = a as f32 / (FACE_BACKGROUND_ALONG - 1) as f32;
                        (0..FACE_BACKGROUND_ACROSS).map(move |c| {
                            let across = c as f32 / (FACE_BACKGROUND_ACROSS - 1) as f32;
                            (across * (1.0 - crate::mesh::FIELD_SAMPLE_INSET), w)
                        })
                    })
                    .map(|(across, w)| {
                        Color::LinearRgba(body_color_at(across / columns_at(w), 0.0, w))
                    })
                    .collect(),
            };
            // Over column x=0, the only column whose roof line is flat at `top_y`.
            let name_face = RenderTextFace {
                mesh: Rectangle::new(depth as f32 * cell_z, cell_x).mesh().build(),
                transform: Transform {
                    translation: Vec3::new(
                        first_col.x,
                        top_y + BODY_FACE_LIFT,
                        (near_z + far_z) * 0.5,
                    ),
                    rotation: Quat::from_rotation_y(std::f32::consts::FRAC_PI_2)
                        * Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2),
                    scale: Vec3::ONE,
                },
                material: face_material(),
                text: function_declaration.name.clone(),
                cells: depth as u32,
                background: name_background,
            };
            RenderNode {
                node: Some(RenderObject {
                    mesh: crate::mesh::graded_frustum_shell_mesh(
                        base_quad,
                        top_quad,
                        &u_cuts,
                        &v_cuts,
                        &w_cuts,
                        |u, v, w| body_color_at(u, v, w).to_f32_array(),
                    ),
                    material: StandardMaterial {
                        // White: the colour is in the vertices; alpha is what `lod::faded`
                        // drives. If made lit, `highlight_hovered` would glow white.
                        base_color: Color::WHITE,
                        unlit: true,
                        ..default()
                    },
                    transform: Transform::from_translation(body_center),
                }),
                anchors: input_anchors
                    .iter()
                    .enumerate()
                    .map(|(i_anchor, anchor_id)| {
                        let input_world = cell(i_anchor as i32, 0, 0);
                        let shown = shown_input_types[i_anchor].clone();
                        // A run's settled row carries the arriving literal.
                        let arriving = known.at_input(flat_graph, anchor_id);
                        (
                            anchor_id.clone(),
                            match shown {
                                Some(t) => typed_anchor(
                                    &t,
                                    input_anchor_value(flat_graph, anchor_id, known).as_deref(),
                                    arriving,
                                    input_world,
                                    true,
                                    Lettering::Spelled,
                                ),
                                None => RenderAnchor {
                                    pick_center: input_world,
                                    strands: vec![],
                                    plain_body: Some(plain_anchor_body(input_world, Span::input())),
                                },
                            },
                        )
                    })
                    .chain([(
                        output_anchor.clone(),
                        typed_anchor(
                            &function_declaration.output_type,
                            // Carries a literal only once the call has run.
                            crate::infer::anchor_literal(flat_graph, output_anchor, known)
                                .as_deref(),
                            known.at_output(flat_graph, output_anchor),
                            output_world,
                            false,
                            Lettering::Spelled,
                        ),
                    )])
                    .collect(),
                strands: vec![],
                objects: vec![],
                // Each parameter's `[index]:name` caption at its anchor.
                labels: input_anchors
                    .iter()
                    .enumerate()
                    .filter_map(|(i_anchor, _)| {
                        let name = &function_declaration.inputs.get(i_anchor)?.name;
                        let input_world = cell(i_anchor as i32, 0, 0);
                        Some(RenderLabel {
                            text: format!("[{}]:{}", i_anchor, name),
                            color: LABEL_COLOR,
                            font_size: ANCHOR_CAPTION_FONT_SIZE,
                            // On the anchor's own half, where the letter is.
                            world_pos: Vec3::new(
                                input_world.x,
                                input_world.y,
                                Span::input().z_center(input_world.z),
                            ),
                            // Above the letter, flush with its left edge.
                            offset: Vec2::new(-TYPE_LETTER_HALF_WIDTH, -ANCHOR_WORD_STACK_HALF),
                            align: LabelAlign::LeftEdge,
                        })
                    })
                    .collect(),
                text_faces: vec![name_face],
            }
        }
        // Only an input anchor on the scope's last Z row; it takes whatever type
        // arrives, silently.
        crate::model::node::ENode::Output { input_anchor } => {
            let input_world = cell(0, 0, 0);
            let incoming =
                crate::infer::incoming_anchor_type(flat_graph, input_anchor, function_declarations);
            // Shows the literal of the upstream anchor that owns it.
            let incoming_value = input_anchor_value(flat_graph, input_anchor, known);
            // Silent: the upstream anchor already named it; the program's Output
            // speaks on the far side (`outgoing_strands`).
            let anchor = match incoming.as_ref() {
                Some(t) => typed_anchor(
                    t,
                    incoming_value.as_deref(),
                    known.at_input(flat_graph, input_anchor),
                    input_world,
                    true,
                    Lettering::Silent,
                ),
                None => RenderAnchor {
                    pick_center: input_world,
                    strands: vec![],
                    plain_body: Some(plain_anchor_body(input_world, Span::input())),
                },
            };
            // Drawn-only exit cell against the back face (not pickable), mirroring
            // an Input's entry cell; only for the program's Output.
            let outgoing_world = cell(0, 0, 1);
            let is_program_output = layout_node.node_id == flat_graph.output_node_id;
            let outgoing_strands = if is_program_output {
                incoming
                    .as_ref()
                    .map(|t| {
                        build_anchor_strands(
                            t,
                            incoming_value.as_deref(),
                            known.at_input(flat_graph, input_anchor),
                            outgoing_world,
                            Span::output(),
                            Lettering::Spelled,
                        )
                    })
                    .unwrap_or_default()
            } else {
                vec![]
            };
            // The exit is always drawn, grey until a non-pending type arrives.
            let outgoing_objects: Vec<RenderObject> = (is_program_output
                && outgoing_strands.is_empty())
            .then(|| plain_anchor_body(outgoing_world, Span::output()))
            .into_iter()
            .collect();
            RenderNode {
                node: None,
                anchors: std::collections::HashMap::from([(input_anchor.clone(), anchor)]),
                strands: outgoing_strands,
                objects: outgoing_objects,
                labels: vec![],
                text_faces: vec![],
            }
        }
        // A Pattern owns no anchor; it is drawn as its arm type's band, silent
        // since the BranchInput behind it names the type.
        crate::model::node::ENode::Pattern { r#type, .. } => {
            let (strands, objects) = declared_type_cell(
                r#type.as_ref(),
                pattern_band_world(layout_node, extra_offset),
                Span::input(),
                Lettering::Silent,
            );
            RenderNode {
                node: None,
                anchors: std::collections::HashMap::new(),
                strands,
                objects,
                labels: vec![],
                text_faces: vec![],
            }
        }
        // Mirror of the `Output`: a single output anchor at the branch origin. Its
        // type is the owning Pattern's, resolved through `infer::anchor_type`.
        crate::model::node::ENode::BranchInput { output_anchor, .. } => {
            let output_world = cell(0, 0, 0);
            let output_etype =
                crate::infer::anchor_type(flat_graph, output_anchor, function_declarations)
                    .unwrap_or(crate::infer::EType::Pending);
            let output_value = crate::infer::anchor_literal(flat_graph, output_anchor, known);
            RenderNode {
                node: None,
                anchors: std::collections::HashMap::from([(
                    output_anchor.clone(),
                    typed_anchor(
                        &output_etype,
                        output_value.as_deref(),
                        known.at_output(flat_graph, output_anchor),
                        output_world,
                        false,
                        Lettering::Spelled,
                    ),
                )]),
                strands: vec![],
                objects: vec![],
                labels: vec![],
                text_faces: vec![],
            }
        }
        // Input outside the front face (a real, pickable anchor), declared type cell,
        // output: unlike a BranchInput, edges from the enclosing graph end here.
        crate::model::node::ENode::Tunnel {
            r#type,
            input_anchor,
            output_anchor,
        } => {
            let input_world = cell(0, 0, -1);
            let type_world = cell(0, 0, crate::layout::TUNNEL_TYPE_Z);
            let output_world = cell(0, 0, crate::layout::TUNNEL_OUTPUT_Z);
            // One declared type for all three; `Pending` while none is declared.
            let etype = r#type
                .as_ref()
                .map(crate::infer::from_model_type)
                .unwrap_or(crate::infer::EType::Pending);
            // What waits at the input vs. what has left the output, one step apart.
            let incoming_value = input_anchor_value(flat_graph, input_anchor, known);
            let outgoing_value = crate::infer::anchor_literal(flat_graph, output_anchor, known);
            // Whole cell between the input and output bands; silent, the input names it.
            let (type_strands, type_objects) = declared_type_cell(
                r#type.as_ref(),
                type_world,
                Span::WholeCell,
                Lettering::Silent,
            );
            RenderNode {
                node: None,
                anchors: std::collections::HashMap::from([
                    (
                        input_anchor.clone(),
                        typed_anchor(
                            &etype,
                            incoming_value.as_deref(),
                            known.at_input(flat_graph, input_anchor),
                            input_world,
                            true,
                            Lettering::Spelled,
                        ),
                    ),
                    (
                        output_anchor.clone(),
                        typed_anchor(
                            &etype,
                            outgoing_value.as_deref(),
                            known.at_output(flat_graph, output_anchor),
                            output_world,
                            false,
                            Lettering::Silent,
                        ),
                    ),
                ]),
                strands: type_strands,
                objects: type_objects,
                labels: vec![],
                text_faces: vec![],
            }
        }
        crate::model::node::ENode::Match {
            patterns,
            input_anchor,
            output_anchor,
        } => {
            // No body of its own, only its two anchors. Input at local 0|0.
            let input_world = cell(0, 0, 0);
            let incoming =
                crate::infer::incoming_anchor_type(flat_graph, input_anchor, function_declarations);
            // Literal from upstream, as for an `Output`; it decides the arms' link shape.
            let incoming_value = input_anchor_value(flat_graph, input_anchor, known);
            // Output behind the deepest branch (`match_output_z`).
            let out_world = cell(0, 0, layout_graph.match_output_z(patterns));
            let output_etype =
                crate::infer::anchor_type(flat_graph, output_anchor, function_declarations)
                    .unwrap_or(crate::infer::EType::Pending);
            RenderNode {
                node: None,
                anchors: std::collections::HashMap::from([
                    (
                        input_anchor.clone(),
                        match incoming {
                            Some(t) => typed_anchor(
                                &t,
                                incoming_value.as_deref(),
                                known.at_input(flat_graph, input_anchor),
                                input_world,
                                true,
                                Lettering::Spelled,
                            ),
                            None => RenderAnchor {
                                pick_center: input_world,
                                strands: vec![],
                                plain_body: Some(plain_anchor_body(input_world, Span::input())),
                            },
                        },
                    ),
                    (
                        output_anchor.clone(),
                        typed_anchor(
                            &output_etype,
                            crate::infer::anchor_literal(flat_graph, output_anchor, known)
                                .as_deref(),
                            known.at_output(flat_graph, output_anchor),
                            out_world,
                            false,
                            Lettering::Spelled,
                        ),
                    ),
                ]),
                strands: vec![],
                objects: vec![],
                labels: vec![],
                text_faces: vec![],
            }
        }
        crate::model::node::ENode::Root { .. } => {
            unreachable!("Root node has no layout position and is never rendered directly")
        }
    }
}

pub fn emissive_color(color: Color) -> LinearRgba {
    let c = color.to_linear();
    LinearRgba::new(c.red * 0.15, c.green * 0.15, c.blue * 0.15, 1.0)
}

#[cfg(test)]
mod tests {
    /// A leaf's letter and literal; `infer::EType` has no `PartialEq`.
    fn spelled(leaves: &[crate::infer::EType]) -> Vec<(&'static str, Option<String>)> {
        leaves
            .iter()
            .map(|leaf| {
                (
                    super::type_letter(leaf),
                    crate::infer::leaf_literal(leaf).map(str::to_string),
                )
            })
            .collect()
    }

    fn stacked(leaves: Vec<crate::infer::EType>) -> Vec<(&'static str, Option<String>)> {
        spelled(&super::ordered_supported_leaves(
            &crate::infer::EType::SumType(leaves),
        ))
    }

    fn string(v: &str) -> crate::infer::EType {
        crate::infer::EType::String(Some(v.to_string()))
    }
    fn int(v: &str) -> crate::infer::EType {
        crate::infer::EType::Int(Some(v.to_string()))
    }
    fn char(v: &str) -> crate::infer::EType {
        crate::infer::EType::Char(Some(v.to_string()))
    }
    fn bool(v: &str) -> crate::infer::EType {
        crate::infer::EType::Bool(Some(v.to_string()))
    }

    /// `"b" "a" 7 3 'b' 'a' true false none`, whatever the arm order.
    #[test]
    fn leaves_stack_by_kind_then_value() {
        let expected = spelled(&[
            string("b"),
            string("a"),
            int("7"),
            int("3"),
            char("b"),
            char("a"),
            bool("true"),
            bool("false"),
            crate::infer::EType::None,
        ]);
        let shuffled = vec![
            bool("false"),
            int("3"),
            crate::infer::EType::None,
            string("a"),
            char("a"),
            bool("true"),
            int("7"),
            char("b"),
            string("b"),
        ];
        assert_eq!(stacked(shuffled), expected);
    }

    #[test]
    fn strand_opens_where_a_literal_meets_its_base_type() {
        let integer = crate::infer::EType::Int(None);
        let ends = super::strand_ends_as_line;

        // `3` and `5` into one `Integer` band each open on their own.
        assert_eq!(
            ends(&int("3"), Some("3"), Some((&integer, None))),
            (true, false)
        );
        assert_eq!(
            ends(&int("5"), Some("5"), Some((&integer, None))),
            (true, false)
        );
        // A Tunnel shows the `3` that arrives, so its row is a line already.
        assert_eq!(
            ends(&int("3"), Some("3"), Some((&integer, Some("3")))),
            (true, true),
        );
        // A literal onto its own literal row, a type onto its own type, and
        // `none` onto the `none` row of a `Char|None`.
        assert_eq!(
            ends(&int("1"), Some("1"), Some((&int("1"), None))),
            (true, true)
        );
        assert_eq!(ends(&integer, None, Some((&integer, None))), (false, false));
        assert_eq!(
            ends(
                &crate::infer::EType::None,
                None,
                Some((&crate::infer::EType::None, None)),
            ),
            (true, true),
        );
        // A strand nothing accepts ends the way it began.
        assert_eq!(ends(&int("3"), Some("3"), None), (true, true));
        assert_eq!(ends(&integer, None, None), (false, false));
        // A band onto a row showing a value narrows (only a draft can do this).
        assert_eq!(
            ends(&integer, None, Some((&integer, Some("3")))),
            (false, true),
        );
    }

    #[test]
    fn integers_compare_as_numbers() {
        assert_eq!(
            stacked(vec![int("9"), int("-2"), int("10"), int("0")]),
            spelled(&[int("10"), int("9"), int("0"), int("-2")]),
        );
    }
}
