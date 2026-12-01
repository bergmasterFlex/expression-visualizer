use bevy::prelude::*;

/// Edge length of one grid cell in world units.
///
/// Nodes and anchors span several cells each — a function call is as wide as
/// its inputs and four cells deep — so the cell itself is kept small. Every
/// size that means "a fraction of a cell" is derived from this rather than
/// hard-coded, so retuning the density stays a one-line change.
pub const CELL: f32 = 1.0;

/// Scale factor from layout coordinates to world coordinates.
///
/// Layout space is the pure non-negative address space: every cell address is
/// >= 0 on all three axes, and each scope volume has its origin corner at its
/// own (0,0,0). The axis *orientation* lives here and nowhere else, which is
/// why Y and Z are negated:
///
/// - layout `+X` -> world `+X`, toward the viewer in the default perspective
/// - layout `+Y` -> world `-Y`, downward on screen
/// - layout `+Z` -> world `-Z`, the causal direction `Input -> Output`
///
/// Everything downstream of the conversion (meshes, edge tangents, anchor
/// offsets, camera, lights, base grid) stays in world space and is unaffected
/// by the layout-space sign convention.
pub const LAYOUT_SCALE: Vec3 = Vec3::new(CELL, -CELL, -CELL);

/// Convert a layout *address* to its world-space position.
///
/// A cell is anchored at its address by the corner facing the origin: cell
/// `N` occupies `[N, N+1)` on every axis. So this returns the cell's origin
/// corner, not its centre — use `cell_center_world` to place something inside
/// the cell.
pub fn layout_to_world(pos: Vec3) -> Vec3 {
    pos * LAYOUT_SCALE
}

/// World-space centre of the cell at `cell`. Node meshes and anchors sit here.
///
/// Takes an address and not a point, which is the whole of the difference
/// between this and `layout_to_world`: the half cell added here is the one step
/// that turns the corner a cell *is* into somewhere inside it.
pub fn cell_center_world(cell: IVec3) -> Vec3 {
    layout_to_world(cell.as_vec3() + Vec3::splat(0.5))
}

/// Inverse of `layout_to_world`. Turns a world-space point (e.g. a grid
/// raycast hit) back into layout space; `floor` it to get the containing cell
/// address.
pub fn world_to_layout(world: Vec3) -> Vec3 {
    world / LAYOUT_SCALE
}

/// World-space AABB covering the inclusive cell range `min..=max`, i.e. the
/// volume from the `min` corner to the far corner of `max`. `pad` widens it by
/// that many cells per side.
///
/// `LAYOUT_SCALE` negates Y and Z, so a layout `min` maps to a world `max` on
/// those axes; the result is re-normalised. Callers needing a world rect (grid
/// borders, the footprint uniforms the grid shader compares against) must go
/// through this rather than scaling `min`/`max` individually — otherwise the
/// rect comes out inverted, i.e. empty.
pub fn layout_range_to_world(min: Vec3, max: Vec3, pad: f32) -> (Vec3, Vec3) {
    let a = layout_to_world(min - Vec3::splat(pad));
    let b = layout_to_world(max + Vec3::splat(1.0 + pad));
    (a.min(b), a.max(b))
}

/// Thickness of the caret, in world units: the cross-section of the twelve
/// edges the NORMAL outline is built from, and the depth of the two slabs the
/// INSERT caret stands on. One value, so the same pointer keeps the same
/// weight across a mode switch.
const CARET_THICKNESS: f32 = CELL / 30.0;

/// Alpha of the INSERT-mode caret faces. Nearly solid: the blink is what
/// keeps the cell behind the caret readable, not the paint.
const CARET_FACE_ALPHA: f32 = 0.8;

/// Alpha of the NORMAL-mode caret's edges. Carried but not spent — see
/// `CARET_ALPHA_MODE` — and kept for the same reason the faces keep theirs.
const CARET_EDGE_ALPHA: f32 = 0.7;

/// Why the caret is opaque, when everything about it says it should blend.
///
/// The OIT layer buffer holds eight fragments per pixel and no more. `oit_draw`
/// counts them up and drops everything past the eighth where it stands — and
/// *which* eight survive is settled by draw order, not by depth. The
/// transparent phase runs back to front, so a ray crossing a few nested volumes
/// spends the buffer on their surfaces on the way in, and the caret, being the
/// nearest thing on that ray, is exactly what falls off the end. The picture
/// then put a scope's shell in front of a caret standing in front of it, which
/// is the one thing a pointer must never do.
///
/// There is no way to buy the caret a slot. Draw order is the only lever, the
/// sort key is the mesh's view distance, and the one knob that shifts it —
/// `StandardMaterial::depth_bias` — is not a sort key: `StandardMaterial`'s own
/// `specialize` writes it straight into `DepthBiasState::constant`, so biasing
/// the order biases the depth with it and the caret sinks to the far plane.
///
/// So it leaves the blended path instead. Opaque geometry is drawn in its own
/// pass, writes depth, and cannot be dropped: a shell behind the caret is cut
/// by the depth test, and one genuinely in front still blends over it, because
/// the resolve stops at the opaque depth. It is the reading `edge_band.wgsl`
/// already takes for a strand — cut out rather than blended, to be in the depth
/// buffer at all — and it hands four OIT slots per ray back to the surfaces
/// that still need them.
///
/// The cost is that the caret no longer shows what is behind it. On the NORMAL
/// outline that is twelve hairlines' worth of nothing; on the INSERT faces it
/// is real, and the blink is what answers it — which is what those faces were
/// already relying on rather than on the paint.
const CARET_ALPHA_MODE: AlphaMode = AlphaMode::Opaque;

/// The linear brightness that arrives on screen as #FFFFFF — well past white.
///
/// The camera tonemaps (TonyMcMapface), which maps a linear 1.0 to roughly 0.8
/// on screen: anything painted plain white comes out grey. Overdriving it this
/// far puts it back at #FFFFFF after the curve. It only works because the
/// camera renders HDR; an 8-bit target would clamp this back to 1.0 first.
///
/// A property of the tonemapper rather than of any one thing drawn, so
/// everything that has to read as white goes through it: the caret's faces and
/// the names printed on a body. The floating labels do not — they are UI text
/// and never meet the curve, which is exactly why a name on a body used to
/// look grey beside a label that did not.
pub const DISPLAY_WHITE: f32 = 8.0;

/// The INSERT-mode caret: the two faces of the addressed cell that look back
/// toward the scope origin — the YZ face at the cell's lower X, the XY face at
/// its lower Z. Those are the planes a `Return` resp. `Space` insert opens
/// along, so the caret shows the corner the new layer would appear at.
///
/// Each is a slab `CARET_THICKNESS` deep rather than a plane, centred on its
/// face the way the NORMAL outline's edges are centred on theirs — so a mode
/// switch moves nothing, it only fills in what the outline left open. Half
/// the thickness is added at every in-plane edge too, which is exactly how
/// far an outline edge centred on that same corner reaches: the slab ends
/// flush with the outline rather than stopping short inside it.
///
/// `cell` is a layout address, and layout Y and Z are negated on the way to
/// world space — which is why the origin-facing side is the world *maximum* on
/// Z and only X reads the way it looks.
pub fn cell_caret_faces(cell: Vec3) -> Vec<RenderObject> {
    let a = layout_to_world(cell);
    let b = layout_to_world(cell + Vec3::ONE);
    let (lo, hi) = (a.min(b), a.max(b));
    let center = (lo + hi) * 0.5;
    let span = hi - lo;
    let t = CARET_THICKNESS;
    // The slab's in-plane extent: the cell's own span with half the thickness
    // laid on at each of the four edges, which is the same `span + t` outer
    // measure the NORMAL outline comes to. Only the two axes lying in the
    // plane are read off this — the third carries the thickness itself.
    let grown = span + Vec3::splat(t);
    let material = || StandardMaterial {
        base_color: Color::LinearRgba(LinearRgba::new(
            DISPLAY_WHITE,
            DISPLAY_WHITE,
            DISPLAY_WHITE,
            CARET_FACE_ALPHA,
        )),
        // The alpha above is carried but not spent — see `CARET_ALPHA_MODE`.
        // Kept rather than dropped because it is what the face goes back to the
        // moment the caret is allowed into the blended path again.
        alpha_mode: CARET_ALPHA_MODE,
        cull_mode: None,
        unlit: true,
        ..default()
    };
    vec![
        // A Cuboid is axis aligned, so each slab is named by which axis carries
        // the thickness — no quarter turn to put a quad on its side.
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

/// Wireframe outline of the cell at `cell`: twelve thin cuboids spanning the
/// volume from `cell` to `cell + (1,1,1)`. This is the selection caret — it
/// encloses the addressed cell space itself rather than marking a point, and
/// is drawn whether or not a node occupies the cell.
pub fn cell_caret_edges(cell: Vec3) -> Vec<RenderObject> {
    cell_caret_edges_at(cell, DISPLAY_WHITE)
}

/// The grey the pointer's own caret wears.
///
/// Deliberately not a fraction of `DISPLAY_WHITE`. That figure is an overdrive
/// — 8.0 linear is what arrives as #FFFFFF *after* the tonemapper, and the
/// curve is nearly flat up there, so any fraction of it large enough to be
/// worth writing would still come out white. Grey lives below 1.0, where the
/// curve still has a slope to it.
pub const HOVER_GREY: f32 = 0.25;

/// How much the pointer's outline is drawn inside the cell it marks.
///
/// Both carets are opaque cuboids of identical geometry, so standing them on
/// the same cell would z-fight. Holding the pointer's back a little answers
/// that without hiding it — and where the two do coincide, a smaller box nested
/// inside the caret's reads as exactly what it is: the pointer on the cell the
/// caret already addresses.
pub const HOVER_CARET_INSET: f32 = 0.88;

/// Thickness of a guide line.
///
/// The caret's own, so a guide reads as something leaving the caret rather than
/// as a thing standing in its own right.
const GUIDE_THICKNESS: f32 = CARET_THICKNESS;

/// The unit cube every guide is made of.
///
/// One mesh for all twelve of them: a dashed line's pattern is the shader's,
/// counted in world units, so stretching the cube to length leaves the dashes
/// the size they were. Geometry dashes would mean rebuilding a mesh every time
/// the pointer crossed a cell.
pub fn guide_mesh() -> Mesh {
    Cuboid::new(1.0, 1.0, 1.0).mesh().build()
}

/// Alpha the tile closing a guide is filled with.
///
/// A fill and not an outline, so it still reads as a marked cell from the far
/// end of a long volume. Blended rather than opaque, so the grid lines under it
/// survive — which costs an OIT slot per tile, and is why there are only ever
/// twelve of them.
pub const GUIDE_TILE_ALPHA: f32 = 0.55;

/// The one-cell quad closing a guide, facing along `axis`.
///
/// Three meshes and no rotation: the plane carries its own normal, and an
/// entity's axis never changes once it is spawned. Both half-sizes are the
/// same, so which in-plane axis `Plane3d` maps them onto does not arise.
pub fn guide_tile_mesh(axis: usize) -> Mesh {
    let normal = match axis {
        0 => Vec3::X,
        1 => Vec3::Y,
        _ => Vec3::Z,
    };
    Plane3d::new(normal, Vec2::splat(CELL * 0.5)).mesh().build()
}

/// The stretch of `axis` a guide covers, in layout coordinates: from the cell's
/// own face to the volume's, on whichever side is asked for.
///
/// `None` where the two are the same face — a cell standing at the volume's own
/// edge has nothing to point at on that side. Both the line and the tile ask
/// through here, so neither can come to a different answer about whether that
/// direction exists at all.
fn guide_span(
    cell: IVec3,
    min: IVec3,
    max: IVec3,
    axis: usize,
    greater: bool,
) -> Option<(f32, f32)> {
    // In layout addresses the cell spans `[c, c+1]` on this axis and the volume
    // spans `[min, max+1]`, so a guide runs from one face to the other.
    let span = if greater {
        ((cell[axis] + 1) as f32, (max[axis] + 1) as f32)
    } else {
        (cell[axis] as f32, min[axis] as f32)
    };
    (span.0 != span.1).then_some(span)
}

/// Where to stand `guide_mesh` so it becomes the guide leaving `cell` along
/// `axis`, toward either the greater or the lesser face of the volume
/// `min..=max` (inclusive cell addresses).
///
/// It starts at the cell's own face rather than at its centre, so the guide
/// begins where the caret ends instead of running through it.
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
    // Both ends through `layout_to_world`, never a length scaled by hand:
    // `LAYOUT_SCALE` negates Y and Z, so a span measured in layout and then
    // scaled would come out mirrored on two axes out of the three.
    let (near, far) = (layout_to_world(near), layout_to_world(far));
    let mut scale = Vec3::splat(GUIDE_THICKNESS);
    scale[axis] = (far[axis] - near[axis]).abs();
    Some(Transform::from_translation((near + far) * 0.5).with_scale(scale))
}

/// Where to stand `guide_tile_mesh` so it covers the cell the guide ends on.
///
/// Lifted off the volume's face by `BODY_FACE_LIFT`, toward the inside. Four of
/// the six sides have a grid surface standing exactly there — the floor, the
/// back wall and the two Z faces — and a quad sharing a plane with one would
/// z-fight it. The lift is taken in layout and converted afterwards, so "toward
/// the inside" needs no case for the two axes `LAYOUT_SCALE` negates.
///
/// The other two sides have no surface at all: `spawn_volume_surfaces` leaves
/// the volume open at `+X` and above. The tile stands there regardless, marking
/// where the volume ends rather than what is drawn there — which is the whole
/// of what the guide was measuring to.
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
///
/// `layout_to_world` answers with the corner (cell `N` covers `[N, N+1)`), and
/// anything that has to be scaled or rotated in place needs the middle. Derived
/// rather than written out, so the axis negation in `LAYOUT_SCALE` stays stated
/// in exactly one place.
pub fn cell_centre_offset() -> Vec3 {
    layout_to_world(Vec3::splat(0.5))
}

/// `cell_caret_edges` at a chosen brightness, which is the one thing the
/// pointer's outline and the caret's differ by: same twelve edges, same
/// thickness, same opaque reading — see `CARET_ALPHA_MODE`, whose argument is
/// about draw order and holds for whichever of the two is nearer.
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

/// A face of a body with text printed on it — the name an Input carries on its
/// top face, rather than a label floating beside the node.
///
/// The texture is the spawner's job, not the renderer's: rasterising one needs
/// `Assets<Image>`, which only the spawner has. So this hands over the string
/// and how many cells it has to fill, and the spawner rasterises, caches and
/// fills in `base_color_texture`. The background is the body's own colour,
/// baked into the texture so the face and the body under it are
/// indistinguishable.
pub struct RenderTextFace {
    pub mesh: Mesh,
    pub transform: Transform,
    /// Everything but `base_color_texture`, which the spawner supplies.
    pub material: StandardMaterial,
    pub text: String,
    pub cells: u32,
    /// The body's own colour over the patch of it this face covers.
    pub background: FaceBackground,
}

/// How many samples of a body's colour field a printed face carries along the
/// body's length, and how many across its width.
///
/// Across is the finer measure of the two relative to what it spans: the face
/// is one cell wide and the field's one kink across it — where a column's own
/// colour stops holding and the passage to the next one opens — falls on the
/// middle, so an odd count puts a sample exactly on it. Along the length the
/// field only ever curves, so a handful of samples carry it.
const FACE_BACKGROUND_ALONG: usize = 9;
const FACE_BACKGROUND_ACROSS: usize = 5;

/// How finely a body's colour field is sampled per cell when its shell is cut.
///
/// See `mesh::graded_frustum_shell_mesh` for why the cuts are a sampling rate
/// and not a set of edges. Four to a cell holds the passage between two
/// neighbouring colours to within a quarter of a cell before it starts reading
/// as a fold — and a passage that narrow is close enough to the step it came
/// from that the difference cannot be told.
const BODY_FIELD_SAMPLES_PER_CELL: usize = 4;

/// The body's colour under a printed face, sampled on a small grid.
///
/// One colour was enough while a body was one colour, and every body but a
/// function call's still is. A call's roof is not: its inputs run into one
/// another across it as well as along it, so the face has to carry a patch of
/// that field rather than one line through it — or it sits on the body as a
/// visibly different strip, with the seam running the whole length of the name.
///
/// `along` runs the body's length, near end to far end, and lands on the
/// texture's `u`; `across` runs the face's width, the body's −X edge to its +X
/// one, and lands on the texture's `v`. That is the way round the rectangle's
/// rotation leaves them — see the `name_face` transforms, which say the same
/// thing about where the letters point.
///
/// Sampled rather than handed over as a function because the spawner caches
/// these textures and a cache needs a key. The samples *are* the key: two faces
/// that sample alike are the same face.
pub struct FaceBackground {
    pub along: usize,
    pub across: usize,
    /// `along * across` colours, row major with `across` varying fastest.
    pub samples: Vec<Color>,
}

impl FaceBackground {
    /// One colour over the whole face.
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
        // A single sample on an axis pins every position on it to that sample:
        // the step is zero and the index clamps, so both ends of the mix are
        // the same colour.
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

    /// What a cache keys this background by: the grid it was taken on, and the
    /// samples as the bytes they will reach the texture as.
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

/// What a printed face is painted with: the gain that carries its texture up
/// into the range the tonemapper turns back into real colour.
///
/// `base_color` *multiplies* `base_color_texture`, and that multiplication is
/// doing a job here rather than being tolerated. The texture is eight-bit and
/// so cannot hold a value past 1.0, but a name has to reach `DISPLAY_WHITE` to
/// come out white on screen. So `edge::rasterize_face_text` stores everything
/// divided by that gain and this puts it back — the body's colour lands on
/// exactly the body's colour, and the glyphs land past white.
///
/// Painting this in the body's colour, which is what it did first, squared the
/// background and pulled the glyphs down to the body's own colour; painting it
/// plain white fixed the background but left the glyphs at a linear 1.0, which
/// the curve delivers as grey.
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
    /// Strands belonging to the node itself rather than to an anchor. A
    /// Pattern uses this: it declares the type its arm matches and is drawn as
    /// that type's band, but owns no anchor to hang it on.
    pub strands: Vec<RenderStrand>,
    /// Meshes that are neither the node's own body nor an anchor's: the line
    /// and the point a Constant is drawn as. They carry no identity — nothing
    /// picks them and no edge ends on them.
    pub objects: Vec<RenderObject>,
    pub labels: Vec<RenderLabel>,
    pub text_faces: Vec<RenderTextFace>,
}

pub struct RenderAnchor {
    /// World point used for screen-space hover picking and as the edge
    /// endpoint. Sits at the centre of the anchor sheet (or sheet stack).
    pub pick_center: Vec3,
    pub strands: Vec<RenderStrand>,
    /// Neutral sheet for anchors that carry no strands (Output,
    /// Match), so they stay visible and pickable.
    pub plain_body: Option<RenderObject>,
}

/// One leaf's strand where it passes through an anchor.
///
/// A strand is drawn one of two ways — as a band when it carries a type, as a
/// line when it carries a literal — and it wears that shape for its whole
/// length. This is the short stretch of it inside an anchor; the long curved
/// stretch between two anchors is the same strand, built as a ribbon in
/// `edge.rs`. The two ask the same question of the same leaf
/// (`leaf_is_drawn_as_line`) and take their colour from the same place
/// (`strand_color`), so they cannot meet each other wearing different shapes.
///
/// Exactly one of `band` and `line` is present, never both.
pub struct RenderStrand {
    /// The type band. Absent when the leaf carries a literal: the line replaces
    /// it entirely, the same way a value-carrying ribbon drops its band for a
    /// hairline.
    pub band: Option<RenderObject>,
    /// The type's letter, written across the band.
    pub band_label: Option<RenderLabel>,
    /// A thin coloured segment spanning the anchor's full depth, at its
    /// Y-middle. Present iff this leaf's anchor carries a graph-level literal.
    pub line: Option<RenderObject>,
    /// Present alongside `line`. The literal itself, projected into screen
    /// space past the line's tip.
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

/// Which edge of a label's box is hung on the point it is pinned to, in X.
///
/// Y is always the box's middle: a word sits on the height it is given. X is
/// not, because two words of different lengths pinned to the same point read as
/// a stack only if they start in the same place — centred, a four-character
/// caption would reach two characters further left than a one-character letter
/// and the pair would look kicked over rather than stacked.
#[derive(Clone, Copy)]
pub enum LabelAlign {
    /// Centred on the point. What a single word on a row wants: the letter on
    /// its band, the literal past a tip.
    Centered,
    /// Left edge on the point. What a caption wants, so that a word of any
    /// length starts where the letter under it starts.
    LeftEdge,
}

/// Height of a strand drawn as a band, and so also the pitch of the anchor
/// rows — a sum type's bands are stacked flush, which is what makes it read as
/// one unbroken band rather than as a pile of separate ones.
///
/// Exactly one cell, since an anchor claims one cell per sum-type member. The
/// band fills the cell in Y but stays slim in X and Z, so the graph keeps its
/// airy look. The connecting strand is built to this same height, which is what
/// lets a band leave an anchor without a step.
pub const STRAND_BAND_HEIGHT: f32 = CELL;
const ANCHOR_HALF_DEPTH: f32 = CELL / 4.0;
/// Full Z-depth of an anchor sheet: half its cell.
///
/// An anchor occupies the half of its cell that faces the node body, so it
/// visibly hangs off the thing it belongs to instead of floating mid-cell. In
/// cell-local terms an input takes `0.5..1` and an output `0..0.5`; since
/// layout +Z is world −Z, that is the −Z half for inputs and the +Z half for
/// outputs. Both meet the cell centre, which is where their edges attach.
const ANCHOR_DEPTH: f32 = 2.0 * ANCHOR_HALF_DEPTH;
/// Y-thickness of a strand drawn as a line — the shape a leaf takes when it
/// carries a literal rather than a type.
///
/// The single source for that thickness. `edge::RIBBON_LINE_HALF_THICKNESS_UV`
/// derives its own fraction from this rather than stating a number of its own,
/// so the segment inside an anchor and the strand leaving it cannot come apart
/// the way they had: this used to be a fiftieth of a cell here against a
/// twentieth out there, and the two met at the anchor's outward face.
///
/// A twentieth of a cell is thin like a grid line, and at the default zoom it
/// is two pixels — which is what a line drawn by an alpha cutout, with no
/// multisampling to fall back on, needs to stay a closed line.
pub const STRAND_LINE_THICKNESS: f32 = CELL / 20.0;
/// The point a Constant's value starts at, sitting at the centre of its body
/// cell. A couple of times the line's own thickness, which is what makes it
/// read as the end of the line rather than as a ball threaded onto it.
const CONSTANT_DOT_RADIUS: f32 = CELL * 0.05;
/// World-space padding between the tip of the gizmo line and the value
/// label's projection point.
const VALUE_LABEL_Z_PADDING: f32 = CELL / 30.0;
/// Size of the word a strand writes: the type's letter across a band, the
/// literal past a line's tip.
const STRAND_WORD_FONT_SIZE: f32 = 14.0;
/// Size of an anchor's caption, a step under the letter it stands over — the
/// letter is what the strand *is*, the caption only says which one it is.
const ANCHOR_CAPTION_FONT_SIZE: f32 = 12.0;
/// Colour of every word floated beside the graph: type letters, literals and
/// anchor captions. Grey, so they stay a step behind the names printed white
/// on the bodies instead of competing with them for the eye.
const LABEL_COLOR: Color = Color::srgb(0.78, 0.78, 0.82);
/// How far the words on an anchor stand from the middle of the row they name,
/// in screen-space pixels: the type's letter this far below it, the caption
/// this far above.
///
/// The letter drops whether or not a caption stands over it. A row of anchors
/// reads as a row only if every word in it sits on the same line, and tying the
/// drop to the caption would put the letters of a call's parameters at two
/// heights depending on which of them the declaration happened to name.
///
/// Measured in pixels rather than in world units because both are glyphs of a
/// fixed pixel size: a gap stated in pixels then holds at every zoom, while one
/// stated in world units would close as the camera pulls back.
const ANCHOR_WORD_STACK_HALF: f32 = 8.0;
/// Advance width of the label font as a fraction of its size. JetBrains Mono is
/// monospaced at 0.6 em and Bevy's `font_size` *is* the em size — unlike
/// `ab_glyph`'s `PxScale`, which `edge.rs` has to divide out against the face's
/// ascent-to-descent span — so every glyph is exactly this wide.
const MONO_ADVANCE: f32 = 0.6;
/// Where a type letter's left edge lies relative to the point it is centred
/// on, and so where a caption flush with it has to start.
const TYPE_LETTER_HALF_WIDTH: f32 = STRAND_WORD_FONT_SIZE * MONO_ADVANCE * 0.5;
/// How far a text face floats above the body face it prints on.
///
/// Coplanar is not an option: both surfaces would land in the same depth
/// bucket. It used to be two reasons — a scope's grid plane lay at world Y=0,
/// exactly the plane a body's top face lies in, and washed its 55% veil over
/// every top face in the scene. The plane is the volume's floor now and meets
/// the *bottom* faces of the last row instead, so only the depth argument is
/// left. It carries the constant on its own.
///
/// The bound camera's depth axis is world X and its elevation is a shear, not
/// a tilt, so a lift of `l` in Y buys about `1.6 · l` of depth separation. The
/// depth buffer resolves some `2·10⁻⁵` world units over its range, so a
/// five-hundredth of a cell clears it by two orders of magnitude while staying
/// under a third of a pixel at the tightest zoom.
const BODY_FACE_LIFT: f32 = CELL / 500.0;

/// Sort key that fixes the vertical order of the rows of a sum type. Returns
/// `None` for variants that claim no row.
///
/// `ordered_supported_leaves` sorts by the *reverse* of this, and row 0 is the
/// topmost — so the highest number is drawn at the top and `none`, lowest, at
/// the bottom. That is where it belongs: a sum type reads as "one of these, or
/// else nothing", and the "or else" is the last thing said, not the first.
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

/// The letter a type is written with, on the middle of the strand carrying it.
///
/// `none` asks for one too, and its arm is the interesting one. It is the only
/// leaf drawn as a *line* that still wears a letter rather than a value —
/// because its value is its type, so the type is the only thing there is to
/// write. That is what puts `n` flush with `i`, `s`, `c` and `b` instead of
/// spelling the word out past the strand's tip the way a literal does.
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

/// The colour a strand of type `t` is drawn in, wherever it appears: the
/// segment inside an anchor, the strand running between two of them, and the
/// body of a node that declares it.
///
/// The palette is Okabe–Ito, and it is not a matter of taste. Colour is the
/// only thing that says which type a strand carries — there is no second
/// channel saying it again — so a reader who cannot separate two of these
/// cannot read the graph at all. Okabe–Ito is chosen for exactly that: its
/// hues stay apart under the common forms of colour blindness, which an
/// ad-hoc red/green/blue set does not.
///
/// Written as bytes rather than as floats so that what stands here is the
/// palette as it is published, and a value can be checked against the source
/// without converting anything first.
///
/// Opaque, and that is the whole of the other choice. A strand used to blend
/// at 0.6 so the grid showed through it, but only opaque geometry writes
/// depth, and a strand that writes no depth is invisible to the depth cue —
/// which is exactly the wrong way round, since a strand's height above the
/// plane is the hardest thing in the picture to judge by eye. The node bodies
/// had already worked around the old alpha by forcing it back to 1.0 at the
/// call site.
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
        // vermillion, #D55E00 — the palette's nearest neighbour to the orange
        // above, and deliberately so: `none` is the sad path of a type, not a
        // type of its own, and reads as a darker, redder cousin of one.
        crate::infer::EType::None => Color::srgb_u8(213, 94, 0),
        // Pending, and whatever else has not been decided. Outside the palette
        // on purpose: neutral grey is the absence of a hue, which is the
        // absence of a type.
        _ => Color::srgb(0.5, 0.5, 0.5),
    }
}

/// Which two cells of a `cells`-wide grid the point at `p` falls between, and
/// how far across from the first to the second it stands.
///
/// `blur` is how wide the passage from one cell to the next is, measured as a
/// share of the distance between their centres. At `0.0` one colour gives way
/// to the next in a step, on the boundary the two share. At `1.0` the passage
/// is the whole way from centre to centre, which is a plain ramp and no grid
/// left to see. Between the two it is a passage of that width around the
/// boundary, which is what lets a body start with its inputs apart and let
/// them run together further along.
///
/// The outer half cells answer with one cell twice, so an edge holds its own
/// colour instead of fading off the end of the grid.
fn grid_blend(p: f32, cells: usize, blur: f32) -> (usize, usize, f32) {
    // Measured in cells, with the centres on the whole numbers — so one step
    // is one cell and the boundary between two of them falls on the half.
    let x = p * cells as f32 - 0.5;
    let lower = x.floor();
    let across = x - lower;
    let last = cells as isize - 1;
    (
        (lower as isize).clamp(0, last) as usize,
        (lower as isize + 1).clamp(0, last) as usize,
        // `f32::EPSILON` and not zero: a blur of nothing is a step, and a step
        // is this ramp made infinitely steep rather than a second case to
        // write out.
        (0.5 + (across - 0.5) / blur.max(f32::EPSILON)).clamp(0.0, 1.0),
    )
}

/// World-space Y offset of leaf row `index` relative to the anchor's own row.
///
/// Rows run from the anchor's cell along +Y in layout space, which is downward
/// in world space — so the offset is negative and grows with the index. The
/// leaves are no longer centred on the anchor: an anchor's address is its
/// first row.
///
/// Both the strand stack (`build_anchor_strands`) and the edge ribbons
/// (`spawn_graph_nodes`) go through this, so they cannot drift apart.
pub fn leaf_row_offset(index: usize) -> f32 {
    index as f32 * LAYOUT_SCALE.y.signum() * STRAND_BAND_HEIGHT
}
/// Order of two leaves of the same kind: by value, descending (Kap. 3.2.3) —
/// strings and characters in reverse alphabetical order, integers from high to
/// low, `true` above `false`. `Less` puts `a` above `b`.
///
/// Reverse order of the written literal does it for all but `Integer`, `Bool`
/// included, since `"true"` sorts after `"false"`. An `Integer` is compared as
/// a number, so `10` stands above `9`; one that does not parse goes below every
/// one that does, which keeps the order total.
///
/// A base type and a literal of its own kind never share a sum once
/// `infer::normalize_leaves` has run — the base swallows the literal. Should
/// they meet anyway, the whole band goes above its values.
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

/// The row-claiming leaves of `t`, in the order they are stacked: String at the
/// top, then Int, Char, Bool, and `none` at the bottom (`type_order`), and
/// within one kind by value, descending (`literal_order`).
///
/// Both keys sit in the same comparison. The sort is stable, so a key left to
/// a second pass would leave the order to whatever the first pass kept — the
/// branch order `infer::normalize_leaves` hands over — and an author could
/// reorder two literals by reordering the arms, which Kap. 3.2.3 rules out.
///
/// Which leaves claim a row is decided by `infer::row_leaves`, so the render
/// stack and the cell addressing can never disagree about how tall an anchor
/// is; this only fixes their order. Both the strand stack and the edge ribbons
/// read it, which is what keeps a strand meeting the row it belongs to.
pub fn ordered_supported_leaves(t: &crate::infer::EType) -> Vec<crate::infer::EType> {
    let mut leaves = crate::infer::row_leaves(t);
    let kind = |leaf: &crate::infer::EType| type_order(leaf).unwrap_or(u8::MAX);
    leaves.sort_by(|a, b| kind(b).cmp(&kind(a)).then_with(|| literal_order(a, b)));
    leaves
}

/// The rows an anchor draws, each paired with the row index it owns.
///
/// Without a run this is `ordered_supported_leaves` and its own indices: every
/// leaf of the declared type, in stacking order.
///
/// A run that has reached this anchor drops the rows it did not take. A
/// `Char|None` that produced `'b'` never went down the `none` row, and drawing
/// that row would say the outcome is still open when it has been settled. What
/// stays is the row the value landed on — narrowed to the value, so it is drawn
/// as a line rather than as a band.
///
/// The index travels with it rather than being recounted, and that is the whole
/// point of returning pairs. The layout reserved cells from the *declared* type
/// (`infer::anchor_rows`, deliberately blind to any run — see `infer::Known`),
/// so a surviving row that slid up to position 0 would leave its strand hanging
/// off the node and miss every ribbon aimed at it.
///
/// Which row the value landed on is asked with `infer::types_match`, the
/// comparison that ignores literals and asks only what *kind* of thing this is
/// — `30` lands on the `Integer` row. A value matching no declared row can only
/// come of a graph edited between two steps; the run is then talking about a
/// node that no longer exists as it was, and the written type is the better
/// answer than an empty cell, so every row is kept.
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

/// World-space Y of the top and bottom edge of `span` within the leaf row
/// centred at `row_center_y`.
///
/// A span is stated in the band's own reading direction — `0.0` is its top edge
/// — while rows are stacked along layout +Y, which is world −Y. The step is
/// therefore taken from `LAYOUT_SCALE` exactly as `leaf_row_offset` takes it,
/// so a flip of the axis convention moves both together instead of leaving this
/// one silently upside down.
///
/// The pair is returned top first, i.e. the larger world Y first.
pub fn row_span_world_y(row_center_y: f32, span: &crate::infer::RowSpan) -> (f32, f32) {
    let step = LAYOUT_SCALE.y.signum() * STRAND_BAND_HEIGHT;
    let row_top = row_center_y - step * 0.5;
    (row_top + span.top * step, row_top + span.bottom * step)
}

/// The literal a leaf carries, if it carries one: the one the leaf itself is
/// pinned to, or the one pinned to its anchor.
///
/// The leaf's own literal comes first and the anchor's is the fallback. A leaf
/// carries a literal when the type says so — one row of a `1|2` — and the
/// anchor carries one when the *node* says so, which a Constant does for a type
/// that names no value of its own. Where both speak they agree; where only one
/// does, it is the one that knows.
///
/// `none` is answered `None` outright, before either of them is asked, and
/// that is not a gap: it carries no literal because its *value is its type*.
/// It is still drawn as a line — see `leaf_is_drawn_as_line` — but a line
/// labelled with a type letter rather than with a word, which is the whole of
/// what makes it read as the type it is.
///
/// Asked outright rather than left to `leaf_literal`, which answers `None` for
/// it too and would then hand the question straight to the fallback. The
/// fallback is the *node's* word, and `none` is not a value of the node: a
/// partial cast to `42` has an output of `42|none` and an anchor that carries
/// `42`, so its sad row wore the target's literal instead of its own letter —
/// the one row in the picture that says the cast failed, spelled as the value
/// it failed to produce.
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
///
/// Both the strand stack and every ribbon that meets it ask this, of the same
/// leaf, so the two cannot disagree about what shape they are joining.
pub fn leaf_is_drawn_as_line(leaf: &crate::infer::EType, graph_value: Option<&str>) -> bool {
    matches!(leaf, crate::infer::EType::None) || leaf_value_text(leaf, graph_value).is_some()
}

/// The literal an input anchor's strand stack is drawn with — the
/// `graph_value` its rows are asked `leaf_is_drawn_as_line` with.
///
/// Two answers, and which one depends on the node. A parameter and a cast's
/// input show what *may* arrive, so they carry a word only once a run has
/// settled what did. An `Output`, a Tunnel and a Match show what *does*
/// arrive, literal and all, and read it off the anchor that sent it. The arms
/// of `layoutnode_to_rendernode` say why for each of them.
///
/// Decided here rather than at each arm because the anchor is not the only
/// thing that has to know. An edge's strand lands on one of these rows, and
/// it can only meet the row in the shape the row is drawn in if it asks the
/// same question of the same answer.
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

/// Whether an edge's strand is a line where it leaves and where it lands —
/// the two shapes the ribbon between them has to join.
///
/// `leaf` and `source_value` are what the source row is drawn from, `landing`
/// the row at the target that admits the strand and the target's own
/// `input_anchor_value`. Each end is asked `leaf_is_drawn_as_line` of its own
/// row, so a strand meets every row in the shape the row is drawn in, and the
/// ribbon becomes the one shape from the other over its length (Kap. 3.2.3:
/// *„the thin line broadens into the full band over the course of the
/// edge"*).
///
/// The shape is asked per strand and of nothing but its own two rows. Several
/// literals landing on one band therefore each open on their own, and lie on
/// top of each other where they arrive — there is no shared stretch where they
/// first meet and then open together, because nothing in the graph stands at
/// that meeting point.
///
/// With no `landing` — a strand no row there accepts, which stops short of
/// the anchor — the strand *„keeps its shape and its Y level"*, so it ends the
/// way it began.
///
/// The other direction, a band narrowing into a line, no wired edge can
/// draw: a base type is admitted only by a row of the base type, and such a
/// row shows a value only when the anchor that feeds it sends one — which is
/// this strand's own source, and that would have made it a line already. A
/// draft can, when it is aimed at an input something else still feeds, and it
/// is answered the same way: the strand meets the row as the row is drawn.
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

/// The face of an anchor's band that faces the node body — the far face of an
/// input, the near face of an output.
///
/// An anchor's *cell centre* is its outward face, which is where an ordinary
/// edge arrives (see `ANCHOR_DEPTH`). The connections a Match is made of leave
/// and arrive on the other side, so they need this one instead: a link aimed at
/// the cell centre of an output would run through the whole band before
/// stopping at its back.
pub fn anchor_body_face_world(anchor_world_pos: Vec3, is_input: bool) -> Vec3 {
    let sign = if is_input { -1.0 } else { 1.0 };
    Vec3::new(
        anchor_world_pos.x,
        anchor_world_pos.y,
        anchor_world_pos.z + sign * ANCHOR_DEPTH,
    )
}

/// The boundary of an input anchor's cell that faces the edge arriving at it —
/// where an edge stops when it does not reach the anchor.
///
/// An input's band fills the half of its cell facing its body, so the other
/// half is empty, and an edge that stops at this boundary leaves exactly that
/// half standing open between itself and the band. That half cell *is* the
/// gap: what a strand no case of the anchor accepts ends at, and what a pending
/// one ends at, because a type with no cases is accepted by none.
///
/// The edge arrives from +Z whatever the two ends' order in Z
/// (`edge::EdgeCurve::from_endpoints` leaves the target along +Z), so the
/// boundary is always the +Z one.
pub fn input_cell_near_boundary_world(anchor_world_pos: Vec3) -> Vec3 {
    anchor_world_pos + Vec3::Z * (CELL * 0.5)
}

/// World centre of the cell a Pattern names its arm's type on.
///
/// A Pattern owns no anchor, so this address exists nowhere else — and it is
/// needed twice, by the node pass that draws the band and by the link pass that
/// has to meet it. Written once here so the two cannot drift.
pub fn pattern_band_world(layout_node: &crate::layout::LayoutNode, extra_offset: IVec3) -> Vec3 {
    cell_center_world(
        layout_node.pos + extra_offset + IVec3::new(0, 0, crate::layout::PATTERN_TYPE_LOCAL_Z),
    )
}

/// World centre of the cell a TypeCast names its target type on. The same
/// address a Pattern's arm has, one node-local hop instead of two: a cast
/// borrows the Match's rhythm but has no Pattern node to go through.
pub fn cast_band_world(layout_node: &crate::layout::LayoutNode, extra_offset: IVec3) -> Vec3 {
    cell_center_world(layout_node.pos + extra_offset + IVec3::new(0, 0, crate::layout::CAST_TYPE_Z))
}

/// Whether a strand stack writes in words what its shape already says.
///
/// The type is in the colour and the value is in the shape — a band for a type,
/// a line for a value — so the writing is a convenience, not the statement. Once
/// several bands of the same type stand within a cell or two of each other, the
/// convenience turns into noise: the same word five times over two cells is
/// harder to read past than no word at all.
#[derive(Clone, Copy)]
enum Lettering {
    /// The type's letter across a band, the literal beside a line.
    Spelled,
    /// Neither. Something adjacent has already spelled it.
    Silent,
}

/// How much of its cell a strand stack fills along Z, and on which side.
///
/// An anchor takes the half of its cell that faces the node body, so it hangs
/// off the thing it belongs to instead of floating mid-cell — which is what
/// makes the cell centre its outward face, the point an edge meets. A cell that
/// *is* the connection takes the whole of its cell instead: nothing hangs off
/// anything there, and a half-cell band would read as a stub with a gap behind
/// it rather than as a value running through.
#[derive(Clone, Copy)]
enum Span {
    /// The half facing the node body: cell-local `0.5..1` for an input,
    /// `0..0.5` for an output. Since layout +Z is world −Z that is the world
    /// −Z half for an input and the +Z half for an output, and both meet the
    /// cell centre.
    AnchorHalf { is_input: bool },
    /// The whole cell, centred on it. What an Input's declared type takes —
    /// the value runs through that cell on its way into the body rather than
    /// stopping inside it.
    WholeCell,
}

impl Span {
    /// The half an input takes: the one behind it, where its node's body is.
    const fn input() -> Self {
        Span::AnchorHalf { is_input: true }
    }

    /// The half an output takes: the one in front of it, for the same reason.
    const fn output() -> Self {
        Span::AnchorHalf { is_input: false }
    }

    /// Depth of the sheet along Z.
    fn depth(self) -> f32 {
        match self {
            Span::AnchorHalf { .. } => ANCHOR_DEPTH,
            Span::WholeCell => CELL,
        }
    }

    /// Direction from the sheet's centre toward its far end — the tip a
    /// literal's label is written past.
    fn sign(self) -> f32 {
        match self {
            Span::AnchorHalf { is_input } => {
                if is_input {
                    -1.0
                } else {
                    1.0
                }
            }
            // The same direction an input's points, and for the same reason:
            // layout +Z is world −Z, so this is the end the body lies behind.
            Span::WholeCell => -1.0,
        }
    }

    /// World Z of the sheet's centre, given the world Z of its cell's centre.
    fn z_center(self, cell_center_z: f32) -> f32 {
        match self {
            // The cell centre is the anchor's outward face, so the sheet lies
            // wholly within its own half, starting there.
            Span::AnchorHalf { .. } => cell_center_z + self.sign() * ANCHOR_HALF_DEPTH,
            Span::WholeCell => cell_center_z,
        }
    }
}

/// Build the stack of translucent type rectangles at an anchor.
///
/// `anchor_world_pos` is the world centre of the anchor's **first row** cell.
/// Each further leaf sits one cell further along +Y in layout space (see
/// `leaf_row_offset`), so the stack grows downward from the anchor's address
/// rather than being centred on it.
///
/// In Z each rect fills whatever `span` says of its cell — the half facing the
/// node body for an anchor, the whole of it for a cell that is itself the
/// connection.
///
/// `graph_value` is the graph-level literal on the anchor's type, if any. When
/// present the band is dropped entirely and the leaf is drawn as a single
/// thin line plus the literal — a value is shown as the value, not as its
/// type. In practice value-carrying nodes have a single leaf, so this only
/// fires on one strand per anchor.
///
/// `none` takes that same line whether or not anything was pinned to the
/// anchor, and it is the one leaf that does: it is the type whose value *is*
/// the type, so there is no band it could honestly wear. That is why the
/// choice is made per leaf rather than per anchor — in `Char|None` the `Char`
/// keeps its band and only the `none` row becomes a line.
///
/// `lettering` says whether the stack writes any of that down. Where several
/// bands for the same type stand within a cell or two of each other — a Match's
/// input, its arm, the BranchInput behind it — only one of them needs the
/// word, and the rest read better without it.
///
/// `taken` is the row a run settled on, `None` where none has. It drops the
/// rows the run did not take while leaving the taken one on the index it always
/// had — see `drawn_rows`, which both this and the ribbons meeting it go
/// through.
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
    // Where the sheet lies within its cell and which way its far end points —
    // see `Span`, which is the one place that decides both.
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
            // Whether this row is drawn as a line at all — asked through the
            // one function every ribbon meeting this row asks, so a strand
            // joins the shape it actually finds.
            if leaf_is_drawn_as_line(&leaf, graph_value) {
                // A line across the anchor's full depth, its colour carrying
                // the type. No band — the same choice the edge shader makes for
                // value-carrying strands.
                //
                // What is written on it depends on *why* it is a line, and the
                // two reasons want different places. A literal writes its value
                // out past the tip, where a word of any length has room. `none`
                // carries no literal — its value is its type — so it writes the
                // type's own letter on the strand's middle, at the very
                // `center` the band branch below gives `i`, `s`, `c` and `b`.
                // That is the whole of what puts it flush with them: the same
                // position, not a correction applied to a different one.
                //
                // The drop off the middle follows from the same split: a
                // literal stands past the tip and has nothing over it, while
                // the letter sits on the middle with the anchor's caption over
                // it and takes the drop every band's letter takes.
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
                        // Flat in X, exactly as the ribbon leaving it is.
                        // An anchor's segment and the strand that continues
                        // it are one surface running along Z, and a segment
                        // carrying a thickness the strand has no way to match
                        // reads as a second thing wearing the same colour.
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
                            // Below the middle of the row, always: see
                            // `ANCHOR_WORD_STACK_HALF`. Whatever caption the
                            // anchor carries stands the same distance above it.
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

/// Anchor rendered from an inferred type: a strand stack when the type
/// has renderable leaves, otherwise the neutral grey body. `Pending` has no
/// leaves, so an output whose type the inferer cannot decide yet reads exactly
/// like the typeless (unconstrained) inputs.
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
        // The cell centre is the anchor's outward face, so edges meet it there
        // no matter how many rows the anchor spans.
        pick_center: cell_center,
        plain_body: strands
            .is_empty()
            .then(|| plain_anchor_body(cell_center, Span::AnchorHalf { is_input })),
        strands,
    }
}

/// A declared type drawn on a cell the way an input anchor is drawn — the
/// type's band, or its literal's line — and the neutral grey where no type has
/// been chosen yet.
///
/// Two kinds hang a type on a cell of their own rather than on an anchor: a
/// Pattern, whose cell is the arm it matches, and a TypeCast, whose cell is what
/// it converts to. Both are drawn input-side — the cell centre is the near face
/// the incoming strands meet — and there the likeness ends. A Pattern's cell
/// names what may *arrive* at it; a cast's names what *leaves* it, which is a
/// different sentence about the same shape.
///
/// Usually neither writes anything: a declared type stands between an anchor
/// that names the same type and one that names what it narrows to, so it is
/// never the only place the word could be read. `lettering` is how a caller says
/// that this time it is — which happens to a cast with nothing wired into it,
/// whose input and output are both grey and whose target cell is then the only
/// thing on screen that knows the type.
///
/// It returns two vectors because `RenderNode::strands` has no `plain_body` slot
/// the way `RenderAnchor` does — an unchosen type has no leaves, so
/// `build_anchor_strands` yields nothing and the grey goes into `objects`.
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
    // No `taken`: a declared cell says what the program asks for, and a run
    // narrows what *arrives*, never what was asked.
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

/// A neutral grey anchor sheet for anchors that carry no strands
/// (unconstrained inputs, pending outputs), so they stay visible and pickable.
/// `cell_center` is the anchor cell's centre; the sheet fills that cell's
/// body-facing half, like a strand would.
fn plain_anchor_body(cell_center: Vec3, span: Span) -> RenderObject {
    // Exactly the stretch of cell a strand would occupy, so a typeless anchor
    // hangs off its node like a typed one and a typeless connection runs its
    // cell's whole length like a typed one.
    let center = Vec3::new(cell_center.x, cell_center.y, span.z_center(cell_center.z));
    RenderObject {
        // Flat in X for the reason the typed bands are — see
        // `build_anchor_strands`. A grey anchor is the same shape as a
        // coloured one, undecided rather than different.
        mesh: Cuboid::new(0.0, STRAND_BAND_HEIGHT, span.depth())
            .mesh()
            .build(),
        material: StandardMaterial {
            // Through the same call the grey strands go through, so a typeless
            // anchor and the undecided strand leaving it cannot end up wearing
            // two different greys.
            base_color: strand_color(&crate::infer::EType::Pending),
            cull_mode: None,
            unlit: true,
            ..default()
        },
        transform: Transform::from_translation(center),
    }
}

/// Spawn the graph node meshes.
///
/// `extra_offset` (in cells) is added to `layout_node.pos` before the
/// grid→world conversion; used for pattern sub-graph nodes whose positions are
/// relative to the containing pattern.
///
/// `flat_graph` is the program's flattened graph. Type inference needs it because
/// every edge — including those inside Pattern branches — lives in the
/// program-level edge table, while `layout_graph` may be a sub-layout that holds
/// only nodes.
pub fn layoutnode_to_rendernode(
    layout_node: &crate::layout::LayoutNode,
    layout_graph: &crate::layout::LayoutGraph,
    flat_graph: &crate::model::expr_graph::ExprGraph,
    function_declarations: &std::collections::HashMap<
        crate::model::function_declaration::FunctionDeclarationId,
        crate::model::function_declaration::FunctionDeclaration,
    >,
    // What a run has narrowed, `Known::nothing()` while none is going. Only
    // the literals are read from it: an anchor's rows are the ones its declared
    // type reserved, evaluated or not, so the node keeps its footprint.
    known: &crate::infer::Known,
    extra_offset: IVec3,
) -> RenderNode {
    let graph = &layout_graph.graph;
    // World centre of a node-local cell. Every part of a node — each anchor
    // row, the body — lives in its own cell, so placement goes through this
    // rather than nudging sub-meshes around inside a single cell.
    let cell = |x: i32, y: i32, z: i32| {
        cell_center_world(layout_node.pos + extra_offset + IVec3::new(x, y, z))
    };
    let node = graph.nodes.get(&layout_node.node_id).unwrap();
    match node {
        // Three things in a row: the type it declares, drawn as a band on a
        // cell of its own the way every declared type is; behind that an opaque
        // body in the colour of that type, as long as its name needs and with
        // the name printed on the top face; behind that the output anchor.
        crate::model::node::ENode::Input {
            name,
            r#type,
            output_anchor,
        } => {
            let name_depth = crate::layout::name_body_cells(name);
            let type_world = cell(0, 0, crate::layout::INPUT_TYPE_Z);
            let output_world = cell(0, 0, crate::layout::INPUT_NAME_Z + name_depth);
            // Base type, literal stripped: what an Input produces comes from
            // the evaluation prompt, so a literal written on it types nothing
            // (see `infer::anchor_type`). The literal is still *shown* — it
            // travels beside the type as `output_value` and the output anchor
            // draws it as a line, the way any pinned value is drawn.
            //
            // Asked of the anchor rather than read off the declaration,
            // because this is the one node whose written literal was never the
            // value: what a run hands on is the prompt's answer, and that is
            // what an Input shows once it has actually handed it on. Not
            // before — the cell in front of the node carries what is waiting,
            // and this one carries what left.
            //
            // `Pending` while nothing is declared, the way an unchosen arm or
            // cast target is: the node is drawn grey and says so rather than
            // wearing a type nobody gave it.
            let output_etype = r#type
                .as_ref()
                .map(|t| crate::infer::base_type_of(&crate::infer::from_model_type(t)))
                .unwrap_or(crate::infer::EType::Pending);
            let output_value = crate::infer::anchor_literal(flat_graph, output_anchor, known);
            // An `Input` has no input in the graph — it *is* where a value comes
            // in from outside — but the value has to be seen arriving
            // somewhere, so one is drawn all the same, one cell in front of the
            // node. It says the type the Input declares and carries the index
            // the evaluation prompt asks by, which is otherwise written down
            // nowhere: the index is the lateral order, so it is read off the
            // node's place rather than off the node.
            //
            // It says the same type the cell behind it does, and that is not a
            // repetition: this one is what the world offers, that one what the
            // program asks for. While nothing is running they agree and the
            // pair reads as one statement made twice; a run is exactly when
            // they come apart.
            //
            // Visual only. It is not in `anchors`, so no edge can end here and
            // the pointer cannot pick it, and it claims no cell: layout Z=0 is
            // the scope's first row, so this hangs outside the volume, against
            // its front face.
            let input_world = cell(0, 0, -1);
            // The declared type and nothing else while the program is only
            // written: a literal on an Input is not the value it is evaluated
            // with — that one comes from the prompt — so what arrives here is
            // a value *of this type* and nothing narrower can be said.
            //
            // A run answered at the prompt says something narrower, and says it
            // *here* before it says it anywhere. This cell is outside the
            // volume, in front of the node: what stands on it is the world's
            // and not the program's, so it may carry the answer from the moment
            // it is typed — which is the whole of what step 0 shows. The output
            // anchor at the far end of the node stays a band until the Input
            // is actually evaluated, and the distance between the two is the
            // step that carries the value across.
            //
            // Read off the node, `offered_at`, and not off an anchor: this cell
            // has none. That is why a value may stand on it without the program
            // having read it — there is nothing here for an edge to reach.
            let offered = known.offered_at(&layout_node.node_id);
            let input_strands = build_anchor_strands(
                &output_etype,
                offered.and_then(crate::infer::leaf_literal),
                offered,
                input_world,
                Span::input(),
                Lettering::Spelled,
            );
            // The point `build_anchor_strands` centres the first row's type
            // letter on — the same span, asked the same question, so the
            // caption cannot land on a plane the letter left.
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
                        // The way a FunctionCall's parameters are captioned:
                        // the same kind of label, naming an anchor over the
                        // letter that types it.
                        color: LABEL_COLOR,
                        font_size: ANCHOR_CAPTION_FONT_SIZE,
                        world_pos: index_label_world,
                        // Half a line over the middle, where the letter stands
                        // half a line under it, and starting where the letter
                        // starts rather than spreading either side of it.
                        offset: Vec2::new(-TYPE_LETTER_HALF_WIDTH, -ANCHOR_WORD_STACK_HALF),
                        align: LabelAlign::LeftEdge,
                    });
            // The body wears the type it declares, in the same colour every
            // strand of that type wears. It used to have to force the alpha
            // back to 1.0 here, because strands were translucent and a body is
            // not; strands are opaque now, so the two agree by construction.
            let body_color = strand_color(&output_etype);
            // The type the Input declares, on the cell that declares it — the
            // same band a Pattern's arm and a TypeCast's target wear, drawn by
            // the same helper, because it is the same act: a type hung on a
            // cell the node owns rather than on an anchor.
            //
            // `WholeCell`: this cell is not an anchor hanging off a body, it
            // is the length the value travels before it reaches the name, so
            // the band runs the cell's whole depth. It meets the drawn-only
            // band in front of it and the body's face behind it, and the three
            // read as one run rather than as a stub with a gap either side.
            //
            // `Silent` for that same reason: the band it runs out of has
            // already spelled the type, and one word along a single run is
            // enough.
            let (type_strands, type_objects) = declared_type_cell(
                r#type.as_ref(),
                type_world,
                Span::WholeCell,
                Lettering::Silent,
            );
            let cell_x = LAYOUT_SCALE.x.abs();
            let cell_y = LAYOUT_SCALE.y.abs();
            let cell_z = LAYOUT_SCALE.z.abs();
            // Midpoint of the first and last body cell — no sign juggling, and
            // it stays right whichever way `LAYOUT_SCALE` points. The body
            // begins behind the type cell, so what this spans is the name's
            // cells and not the node's whole length.
            let body_center = (cell(0, 0, crate::layout::INPUT_NAME_Z)
                + cell(0, 0, crate::layout::INPUT_NAME_Z + name_depth - 1))
                * 0.5;
            // One cell tall: an Input declares a leaf type, never a sum, so
            // its output is always a single row. Were that ever to change, the
            // body would follow `anchor_rows` the way a FunctionCall's far
            // face does.
            let body_size = Vec3::new(cell_x, cell_y, name_depth as f32 * cell_z);
            // Layout Y=0 is the body's upper bound and layout +Y is world −Y,
            // so the top face lies half a cell *above* the centre in world
            // terms.
            let top_y = body_center.y + cell_y * 0.5;
            // `emissive` would be dead weight here: for an unlit material the
            // shader skips the lighting pass that would add it. Unlit also
            // keeps the body and the name face lying on it identical by
            // construction — a lit body would shade with its orientation while
            // the face, being its own entity at its own angle, would not.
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
                    // A `Rectangle` is built in the XY plane. Laying it flat
                    // alone (the `x` term) would run the text along world +X,
                    // which slants away from the viewer; the `y` term turns it
                    // so the text reads along world −Z, i.e. layout +Z, which
                    // the projection draws exactly left to right. What is left
                    // — local +Y onto world −X — keeps the basis right-handed,
                    // which is what stops the glyphs coming out mirrored.
                    rotation: Quat::from_rotation_y(std::f32::consts::FRAC_PI_2)
                        * Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2),
                    scale: Vec3::ONE,
                },
                material: face_material(),
                text: name.clone(),
                cells: name_depth as u32,
                // An Input declares one leaf type and its body is that one
                // colour from end to end, so there is no field to sample.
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
                            // An Input declares one leaf, so there is no second
                            // row a run could drop — and the literal beside it
                            // already turns the one it has into a line.
                            None,
                            output_world,
                            Span::output(),
                            Lettering::Spelled,
                        ),
                        plain_body: None,
                    },
                )]),
                // Neither band hangs off an anchor, so both belong to the node
                // itself — the same place a Pattern's band lives. The one in
                // front says what arrives from outside, the one behind it what
                // the Input declares it will be.
                strands: input_strands.into_iter().chain(type_strands).collect(),
                objects: type_objects,
                // The name is on the body, and the type is on the cell in
                // front of it and in the body's colour — the index is the one
                // thing left that has to be written beside the node.
                labels: index_label.into_iter().collect(),
                text_faces: vec![name_face],
            }
        }
        // A literal: the line its value travels on, starting at a point in the
        // body cell `0|0` and leaving through the output anchor at `0|1`.
        crate::model::node::ENode::Constant {
            r#type,
            output_anchor,
        } => {
            let body_world = cell(0, 0, 0);
            let output_world = cell(0, 0, 1);
            let output_etype = crate::infer::from_model_type(r#type);
            let output_value = crate::layout::value_of_etype(r#type);
            let color = strand_color(&output_etype);
            // The half of the body cell that faces the anchor, so the segment
            // continues the value line the anchor draws into its own half
            // (`build_anchor_strands`) and the two meet exactly at the cell
            // boundary. Every constant has that line now, `none` included —
            // its value is its type, so the anchor draws it as a value like
            // any other.
            let half_depth = LAYOUT_SCALE.z.abs() * 0.5;
            let line_center = Vec3::new(
                body_world.x,
                body_world.y,
                // Layout +Z is world −Z, so the anchor side of the cell is the
                // one at the lower world Z.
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
            // Where the value begins. White rather than the type's colour: the
            // line already carries the type along its whole length, and what
            // the point says is that this is the end of it — nothing is behind
            // a constant.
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
                            // A Constant declares one leaf and is its own
                            // value, so a run neither drops a row here nor
                            // narrows one: it has always been the line it is.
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
                // A literal draws itself: the value hangs off the output
                // anchor, so there is nothing for a body label to add.
                labels: vec![],
                text_faces: vec![],
            }
        }
        // Input anchor at `0|0`, a gap at `0|1`, the target type at `0|2`,
        // output at `0|3` — a Match's rhythm with one arm, which is how a cast
        // reads. Reads, and no more than that: an arm takes a share of the
        // band and leaves the rest, a cast turns the whole band into one of
        // two things.
        crate::model::node::ENode::TypeCast {
            r#type,
            input_anchor,
            output_anchor,
        } => {
            let input_world = cell(0, 0, 0);
            let body_world = cast_band_world(layout_node, extra_offset);
            let output_world = cell(0, 0, crate::layout::CAST_OUTPUT_Z);
            // The output reflects a cast that can fail as `Sum(target, none)`,
            // and stays `Pending` while nothing flows in at all, or while
            // nothing has been cast *to*; that logic lives in
            // `infer::type_cast_output_type`, which counts up `cast_kind` row
            // by row — the same call the strands are drawn from, so the row
            // this anchor grows is the row a strand is aimed at. Nothing falls back to
            // the declared type here: what the cast will produce is a question
            // about what arrives, not about what it aims at.
            let output_etype =
                crate::infer::anchor_type(flat_graph, output_anchor, function_declarations)
                    .unwrap_or(crate::infer::EType::Pending);
            let input_etype =
                crate::infer::incoming_anchor_type(flat_graph, input_anchor, function_declarations);
            let elim_value = r#type.as_ref().and_then(crate::layout::value_of_etype);
            // Built before the target cell, because whether that cell speaks
            // depends on whether this one does.
            let output_anchor_render = typed_anchor(
                &output_etype,
                elim_value.as_deref(),
                known.at_output(flat_graph, output_anchor),
                output_world,
                false,
                Lettering::Spelled,
            );
            // Drawn as its arm's band, exactly as a Pattern is — the shape is
            // shared, the statement is not. A pattern names what it takes out
            // of the band; a cast names what it turns the whole band into.
            //
            // A Pattern can stay silent because its BranchInput stands right
            // behind it wearing the same type and saying so. A cast has no such
            // neighbour: with nothing wired in, its input is grey and its output
            // is `Pending`, which claims no row and so draws grey too — and the
            // one thing on screen that knows the type would be the only thing
            // not saying it. So the target cell speaks exactly as long as
            // nothing downstream of it does.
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
                // No body of its own — the band *is* the node, the way a
                // Pattern's is. The node entity is still spawned for picking.
                node: None,
                anchors: std::collections::HashMap::from([
                    (
                        input_anchor.clone(),
                        match input_etype {
                            // A typecast constrains nothing, so its input shows
                            // whatever arrives — and a neutral body when idle.
                            Some(t) => {
                                // The row a run settled on, and its word read
                                // off that row rather than fetched upstream: an
                                // unevaluated cast input shows the type that
                                // arrives and never the literal behind it, and
                                // that is not a run's business to change.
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
            // The same rule the shape uses (`layout::node_shape`), read off the
            // same name — the two are hand-written copies of one cell map and
            // must not drift.
            let depth = crate::layout::name_body_cells(&function_declaration.name);
            let cell_x = LAYOUT_SCALE.x.abs();
            let cell_y = LAYOUT_SCALE.y.abs();
            let cell_z = LAYOUT_SCALE.z.abs();
            // The body is a frustum spanning what goes in to what comes out:
            // the near face covers the whole input anchor block, the far face
            // matches the output anchor. Both anchor stacks grow downward from
            // row 0, so the two faces are top aligned, not centred on one
            // another — which is why this builds explicit corners.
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
            // The type each input anchor shows. Hoisted out of the `anchors`
            // closure below, which used to be the only place it was worked
            // out: the body is painted from the same answer, and two
            // hand-written copies of one lookup are exactly the drift the cell
            // map above warns about.
            //
            // A parameter that constrains nothing — `=` and `!=` take any two
            // values — reads like a TypeCast input: whatever arrives, and a
            // neutral body when idle.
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
            // The body wears the types it joins: it starts at the near face in
            // each input's own colour and arrives at the far face in the
            // output's, so the frustum's taper — all the inputs narrowing to
            // the one output — is said in colour as well as in shape. It used
            // to be one fixed blue, the only body in the picture outside the
            // palette and so the only one saying nothing about its types.
            //
            // Declared types, never what a run has narrowed. The geometry
            // counts its rows through `infer::anchor_rows`, which is
            // deliberately blind to `infer::Known`, and an Input's body reads
            // its own declared type for the same reason: a value passing
            // through does not change the shape it passed through.
            let input_leaf_rows: Vec<Vec<crate::infer::EType>> = shown_input_types
                .iter()
                .map(|t| t.as_ref().map(ordered_supported_leaves).unwrap_or_default())
                .collect();
            let output_leaf_rows = ordered_supported_leaves(&function_declaration.output_type);
            // A row no type claims — a column shorter than the tallest one, or
            // an unconstrained parameter with nothing arriving yet. Grey is not
            // a colour here but the absence of one, and it is the same grey
            // `plain_anchor_body` draws that very anchor in.
            let pending = strand_color(&crate::infer::EType::Pending).to_linear();
            let cell_color = |column: usize, row: usize| {
                input_leaf_rows
                    .get(column)
                    .and_then(|rows| rows.get(row))
                    .map(|leaf| strand_color(leaf).to_linear())
                    .unwrap_or(pending)
            };
            // What the near face says at `(u, v)`, drawn with edges `blur`
            // wide: the input grid, blended across columns and down rows at
            // once.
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
            // The whole field. Each end is exact where it stands and loses its
            // edges with the distance from it: the inputs arrive as separate
            // colours and run into one another on the way across, and the
            // output's rows form out of that as they come up on the anchor
            // that names them. So the body draws the call itself — several
            // things going in and one thing coming out — and not only its two
            // ends with a straight ramp in between.
            //
            // The near face's own colour never moves: `grid_blend` leaves the
            // outer half cells alone, so a column's centre line holds its
            // colour whatever the blur, and it is the *edges* between columns
            // that go soft.
            let body_color_at =
                |u: f32, v: f32, w: f32| near_color(u, v, w).mix(&far_color(v, 1.0 - w), w);
            // Where the shell is cut. One count for all three axes because
            // they are all the same measure — how finely the field is sampled
            // per cell — and see `mesh::graded_frustum_shell_mesh` for why a
            // cut list is a sampling rate here rather than a set of edges.
            let sampled = |cells: usize| {
                let steps = cells * BODY_FIELD_SAMPLES_PER_CELL;
                (0..=steps).map(move |k| k as f32 / steps as f32)
            };
            let u_cuts: Vec<f32> = sampled(width as usize).collect();
            // Rows from both faces at once: the near face is `input_rows` tall
            // and the far one `output_rows`, and a cut either face asks for has
            // to reach all the way through or the two would not line up along
            // the sides. `graded_frustum_shell_mesh` sorts and merges them.
            let v_cuts: Vec<f32> = sampled(input_rows).chain(sampled(output_rows)).collect();
            let w_cuts: Vec<f32> = sampled(depth as usize).collect();
            // The patch of roof the name is printed on: one cell of width at
            // every depth, the body's whole length, along the top row. Read off
            // the very field the body is built from, so the printed strip and
            // the roof either side of it cannot come apart.
            //
            // One cell of *width* is not one cell of `u`, and that is the whole
            // of what this has to get right. The body tapers in X toward the
            // output while the face does not — both faces share the near edge
            // at `x_min`, and the far one reaches only one cell out from it —
            // so the grid narrows under a strip that stays put: the face covers
            // `width` columns' worth of `u` at the far end and one at the near.
            // Hence the divisor, which is the body's width in cells at `w`.
            //
            // The far edge in `u` sits, at the near end, exactly on the boundary
            // column 0 shares with the next one — which is exactly where the
            // field steps. So it is read from just inside, the way every quad of
            // the shell reads its own corners.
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
            // The function's name, printed along the body the way an Input's is
            // — same rectangle, same rotation, same lift.
            //
            // Over column x=0 alone, and that is not only what "along the x=0
            // row" asks for: the body is a frustum that tapers in X toward the
            // output, so x=0 is the one column whose roof line both faces share
            // at `top_y`. A face spanning the full input width would float over
            // a sloped roof everywhere else.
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
                        // White because the colour is in the mesh now, and
                        // white is the identity of the multiply the shader
                        // applies to a vertex colour. Its alpha stays at 1.0
                        // for the same reason: that is the handle `lod::faded`
                        // takes hold of, and vertex alpha is left alone so the
                        // grading still has exactly one place to act.
                        //
                        // `emissive` would be dead weight, as on an Input's
                        // body — an unlit material skips the lighting pass that
                        // would add it. Were this ever made lit, note that
                        // `highlight_hovered` derives the glow from
                        // `base_color`, and every call would then glow white.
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
                        // Worked out once, above, because the body is painted
                        // from the same answer.
                        let shown = shown_input_types[i_anchor].clone();
                        // A parameter owns no literal — a declaration says
                        // what may arrive, never what does — and a written
                        // graph leaves it at that. A run does not: what arrived
                        // is settled, so the row it arrived on carries its
                        // word, read off that row and fetched from nowhere
                        // else.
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
                            // A call as written carries no literal: its output
                            // is whatever the declaration promises. A call that
                            // has *run* carries one, and then the promise is
                            // beside the point — `*` that produced `30` is a
                            // `30` and draws as the line one is.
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
                // The function's name is printed on the body now, not floated
                // over its centre — what is left beside the node is each
                // parameter's place in the call, at the anchor it belongs to.
                //
                // Index and name both: the name says what the parameter means,
                // the index says which argument it is — and the index is what
                // everything but the eye knows the anchor by, its place in
                // `input_anchors` and so the `order_num` a cell resolves
                // through.
                labels: input_anchors
                    .iter()
                    .enumerate()
                    .filter_map(|(i_anchor, _)| {
                        let name = &function_declaration.inputs.get(i_anchor)?.name;
                        let input_world = cell(i_anchor as i32, 0, 0);
                        Some(RenderLabel {
                            text: format!("[{}]:{}", i_anchor, name),
                            // Like every other word floated beside the graph.
                            color: LABEL_COLOR,
                            font_size: ANCHOR_CAPTION_FONT_SIZE,
                            // On the anchor's own half, which is where the
                            // letter is: the cell centre is the outward face
                            // and would put the caption half an anchor in
                            // front of the word it belongs to.
                            world_pos: Vec3::new(
                                input_world.x,
                                input_world.y,
                                Span::input().z_center(input_world.z),
                            ),
                            // Over the middle the letter stands under, and
                            // flush with its left edge so the two read as a
                            // stack however long the name is.
                            offset: Vec2::new(-TYPE_LETTER_HALF_WIDTH, -ANCHOR_WORD_STACK_HALF),
                            align: LabelAlign::LeftEdge,
                        })
                    })
                    .collect(),
                text_faces: vec![name_face],
            }
        }
        // Nothing but an input anchor, sitting alone on the scope's last Z row.
        // It constrains nothing, so it takes the shape of whatever type arrives
        // — a neutral body when idle — but it takes it silently, and the
        // program's Output alone speaks again on the far side of the back wall.
        crate::model::node::ENode::Output { input_anchor } => {
            let input_world = cell(0, 0, 0);
            let incoming =
                crate::infer::incoming_anchor_type(flat_graph, input_anchor, function_declarations);
            // An Output constrains nothing, so it owns no type to pin a literal
            // to — but it is where a branch's value comes to rest, and a value
            // is drawn as the value. So the literal is read off the anchor
            // upstream, the one that does own it, and the Output shows what
            // actually arrived rather than the shape of what might have.
            let incoming_value = input_anchor_value(flat_graph, input_anchor, known);
            // The Output's own anchor says nothing in words. Whatever reaches it
            // was already named by the anchor it left — an Output adds no step, it
            // only ends one — and inside a branch it stands two cells from the
            // Match's output, which names the same thing again.
            //
            // The program's Output is the exception, and it says its piece on the
            // far side instead. See `outgoing_strands`.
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
            // Mirror of the drawn-only input an `Input` hangs against the front
            // face: the program's result, named once, where the program ends.
            //
            // Visual only, like that one. It is not in `anchors`, so no edge can
            // end here and the pointer cannot pick it, and it claims no cell —
            // `grid_bounds` stops at the Output's own row, so this hangs outside
            // the volume against its back face. Drawn as an *output* so the band
            // fills the half of its cell that faces the volume and sits flush
            // against that face, the way the Input's sits flush against the
            // front one.
            //
            // Only the program's Output. A branch's Output is followed by its
            // Match's output two cells on, which already names the same value,
            // and the cell right behind it belongs to that Match's envelope.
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
            // The exit is always drawn, grey until there is something to say —
            // it belongs to the program and not to its state. A program has an
            // end whether or not anything reaches it yet, and a wall with
            // nothing on it reads as a program with nothing wired rather than as
            // a program without an end.
            //
            // Grey covers both ways of having nothing: no edge into the Output,
            // and an edge whose type is still `Pending` — which claims no row,
            // so it builds no strands either. Asking the strands rather than the
            // type is what folds the two together, the same way
            // `declared_type_cell` folds them.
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
        // A Pattern declares the type its arm matches and fixes its branch's
        // row, but owns no anchor — the branch draws its value from its own
        // BranchInput, behind it in the branch volume. It is drawn as that
        // type's band, like an input anchor: the value it accepts is what the
        // band names. Its first cell is the gap it holds open and stays empty.
        //
        // Silent unconditionally, unlike a cast's target: the BranchInput is
        // one cell behind it wearing the same type and naming it, whatever the
        // Match's input happens to be.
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
            // Both type and literal come from the owning Pattern, so the
            // BranchInput shows exactly what its arm matched.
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
        // Three segments in a row and no body: what arrives, what it must be,
        // what leaves. The middle one is the declaration and the only one of
        // the three that is a cell of this scope at all.
        //
        // The first sits *outside*: one cell in front of the entry row,
        // against the scope's front face, exactly where an Input draws the
        // arrival it only mimes. Here it is the real thing — in `anchors`, so
        // the pointer picks it and an edge from the enclosing graph ends on
        // it. That is the whole difference between a Tunnel and the
        // BranchInput beside it, and it is the whole point of the node.
        crate::model::node::ENode::Tunnel {
            r#type,
            input_anchor,
            output_anchor,
        } => {
            let input_world = cell(0, 0, -1);
            let type_world = cell(0, 0, crate::layout::TUNNEL_TYPE_Z);
            let output_world = cell(0, 0, crate::layout::TUNNEL_OUTPUT_Z);
            // One type for all three, read off the node rather than inferred:
            // both anchors answer with the declaration now (`infer::anchor_type`),
            // so asking the graph would be the long way round to the field
            // that is right here. `Pending` while nothing is declared, drawn
            // grey the way an unchosen cast target is.
            let etype = r#type
                .as_ref()
                .map(crate::infer::from_model_type)
                .unwrap_or(crate::infer::EType::Pending);
            // Two questions and not one, now that the two bands stand for two
            // moments: what is waiting at the input, and what has left the
            // output. A Tunnel's own declaration pins no literal — it is
            // always a base type — so both stay empty until a run fills them,
            // and then they fill one step apart.
            let incoming_value = input_anchor_value(flat_graph, input_anchor, known);
            let outgoing_value = crate::infer::anchor_literal(flat_graph, output_anchor, known);
            // The declared type on the cell that declares it, filling the
            // cell's whole depth: this one is not an anchor hanging off a
            // body, it is the stretch the value crosses on its way in. It
            // meets the input band in front and the output band behind, and
            // the three read as one run.
            //
            // `Silent` for exactly that reason — three bands of one colour
            // end to end need the word once, and the input says it first.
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
                            // What *arrives*, which is one step ahead of what
                            // the Tunnel has handed on — and the step between
                            // the two is the one this node performs. The same
                            // split an Input's two bands make.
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
            // The Match draws no body of its own: each Pattern is its own type
            // band, and the branches speak for themselves. All it contributes
            // are its two anchors.
            //
            // Input anchor owns the Match's own cell at local 0|0.
            let input_world = cell(0, 0, 0);
            let incoming =
                crate::infer::incoming_anchor_type(flat_graph, input_anchor, function_declarations);
            // A Match constrains its input no more than an `Output` does, so the
            // literal comes from upstream for the same reason — and here it
            // decides the shape the arms are joined to: a value arriving at a
            // Match is a line, and an arm that accepts a whole type is a band,
            // which is what makes the link between them widen along its length.
            let incoming_value = input_anchor_value(flat_graph, input_anchor, known);
            // The output owns its own cell directly behind the deepest branch;
            // `match_output_z` decides which one. Its type is the union of the
            // branch types, or `Pending` while the inferer cannot decide it.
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
    /// A leaf as the stack shows it: its letter and its value. `infer::EType`
    /// has no `PartialEq`, and its `to_string` spells `"b"` and `'b'` alike.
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

    /// §16 of `todo.md`: the stack of `figures/notation-typeorder.tex`,
    /// `"b" "a" 7 3 'b' 'a' true false none`, whatever order the arms are in.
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

    /// §5 of `todo.md`: a literal running into a row of its base type leaves as
    /// a line and arrives as a band, and every other strand keeps one shape.
    #[test]
    fn strand_opens_where_a_literal_meets_its_base_type() {
        let integer = crate::infer::EType::Int(None);
        let ends = super::strand_ends_as_line;

        // `3` and `5` into one parameter's `Integer` band: each opens on its
        // own, into the same band.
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
        // A band onto a row that shows a value narrows instead. No wired edge
        // can do it — what a row shows is what its own source sends — but a
        // draft aimed at an input someone else feeds meets that input as it is
        // drawn.
        assert_eq!(
            ends(&integer, None, Some((&integer, Some("3")))),
            (false, true),
        );
    }

    /// An `Integer` is a number and not its spelling: `10` stands above `9`,
    /// and a negative below zero.
    #[test]
    fn integers_compare_as_numbers() {
        assert_eq!(
            stacked(vec![int("9"), int("-2"), int("10"), int("0")]),
            spelled(&[int("10"), int("9"), int("0"), int("-2")]),
        );
    }
}
