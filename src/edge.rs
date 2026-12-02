use bevy::asset::{load_internal_asset, uuid_handle};
use bevy::image::{ImageAddressMode, ImageFilterMode, ImageSampler, ImageSamplerDescriptor};
use bevy::mesh::MeshVertexBufferLayoutRef;
use bevy::pbr::{MaterialPipeline, MaterialPipelineKey};
use bevy::prelude::*;
use bevy::reflect::TypePath;
use bevy::render::render_resource::*;
use bevy::shader::ShaderRef;

/// Mesh height of a hairline ribbon; the visible line is a fraction of it.
pub const RIBBON_LINE_HEIGHT: f32 = crate::render::CELL / 4.0;
/// Half-thickness of the hairline in `uv.y` space (a fraction of `RIBBON_LINE_HEIGHT`).
pub const RIBBON_LINE_HALF_THICKNESS_UV: f32 =
    crate::render::STRAND_LINE_THICKNESS * 0.5 / RIBBON_LINE_HEIGHT;
/// Coverage below which a ribbon fragment is cut away; `edge_band.wgsl` repeats this value.
pub const COVERAGE_CUTOFF: f32 = 0.5;
pub const RIBBON_SEGMENTS: usize = 40;

/// Length of one dash-plus-gap of a pending edge's band, in world units along the arc.
pub const RIBBON_DASH_PERIOD: f32 = crate::render::CELL * 0.6;
/// Share of a dash period that is dash.
pub const RIBBON_DASH_DUTY: f32 = 0.6;

/// Bytes of the bundled JetBrainsMono TTF.
pub const FONT_BYTES: &[u8] = include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf");

/// Cubic Bézier between two anchors; tangents leave along −Z from the source and arrive from +Z.
pub struct EdgeCurve {
    pub p0: Vec3,
    pub p1: Vec3,
    pub p2: Vec3,
    pub p3: Vec3,
}

impl EdgeCurve {
    pub fn from_endpoints(from_world: Vec3, to_world: Vec3) -> Self {
        let dz = to_world.z - from_world.z;
        // Clamp so same-Z connections still bulge visibly.
        let mut l = (crate::render::CELL * 0.5)
            .max(0.5 * dz.abs() + 0.25 * (to_world - from_world).length());
        // Cap at the Z-gap so the curve never swings back toward +Z (dz/dt ≤ 0 iff l ≤ |dz|).
        if dz < 0.0 {
            l = l.min(-dz);
        }
        Self {
            p0: from_world,
            p1: from_world + Vec3::NEG_Z * l,
            p2: to_world + Vec3::Z * l,
            p3: to_world,
        }
    }

    pub fn sample(&self, t: f32) -> Vec3 {
        let it = 1.0 - t;
        self.p0 * (it * it * it)
            + self.p1 * (3.0 * it * it * t)
            + self.p2 * (3.0 * it * t * t)
            + self.p3 * (t * t * t)
    }
}

/// Leaf-type discriminant, in the order used by anchor stacks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeafKind {
    Bool,
    Char,
    Int,
    String,
    None,
}

/// Sum types and unsupported variants return `None`.
pub fn leaf_kind_of(t: &crate::infer::EType) -> Option<LeafKind> {
    match t {
        crate::infer::EType::Bool(..) => Some(LeafKind::Bool),
        crate::infer::EType::Char(..) => Some(LeafKind::Char),
        crate::infer::EType::Int(..) => Some(LeafKind::Int),
        crate::infer::EType::String(..) => Some(LeafKind::String),
        crate::infer::EType::None => Some(LeafKind::None),
        _ => None,
    }
}

/// One end of a ribbon: its edges in world Y and `line_mode` (`0.0` band, `1.0` hairline).
pub struct RibbonEnd {
    pub y_top: f32,
    pub y_bottom: f32,
    pub line_mode: f32,
}

impl RibbonEnd {
    /// World height of this end, i.e. what `uv.y` spans; always non-negative.
    pub fn height(&self) -> f32 {
        (self.y_top - self.y_bottom).abs()
    }

    /// A hairline centred on `y`, carried by a `RIBBON_LINE_HEIGHT` tall mesh.
    fn hairline(y: f32) -> Self {
        let half = RIBBON_LINE_HEIGHT * 0.5;
        Self {
            y_top: y + half,
            y_bottom: y - half,
            line_mode: 1.0,
        }
    }
}

/// The ribbon end meeting leaf row `row_center_y`, claiming `span` of it.
///
/// A line row is met at its middle; a degenerate span attaches at the band's top edge.
pub fn ribbon_end(row_center_y: f32, span: &crate::infer::RowSpan, as_line: bool) -> RibbonEnd {
    let (y_top, y_bottom) = crate::render::row_span_world_y(row_center_y, span);
    if as_line {
        RibbonEnd::hairline(row_center_y)
    } else if span.is_degenerate() {
        RibbonEnd::hairline(y_top)
    } else {
        RibbonEnd {
            y_top,
            y_bottom,
            line_mode: 0.0,
        }
    }
}

/// Build a vertical ribbon along `curve`, its top and bottom edge ramping from `start` to `end`.
///
/// The curve's own Y is ignored; Y ramps by XZ arc length, not by curve parameter.
/// UV.x is arc length in world units, UV.y is 0 at the top edge.
/// Returns the mesh and its total arc length.
pub fn build_tapered_ribbon_mesh(
    curve: &EdgeCurve,
    start: &RibbonEnd,
    end: &RibbonEnd,
) -> (Mesh, f32) {
    let n = RIBBON_SEGMENTS;

    let mut positions: Vec<[f32; 3]> = Vec::with_capacity((n + 1) * 2);
    let mut normals: Vec<[f32; 3]> = Vec::with_capacity((n + 1) * 2);
    let mut uvs: Vec<[f32; 2]> = Vec::with_capacity((n + 1) * 2);

    // Arc length is measured in XZ only, since the sampled Y is discarded.
    let mut samples: Vec<(Vec3, f32)> = Vec::with_capacity(n + 1);
    let mut arc = 0.0_f32;
    let mut prev = curve.sample(0.0);
    for i in 0..=n {
        let p = curve.sample(i as f32 / n as f32);
        if i > 0 {
            arc += Vec2::new(p.x - prev.x, p.z - prev.z).length();
        }
        prev = p;
        samples.push((p, arc));
    }
    let arc_total = arc;

    for (p, travelled) in samples {
        // A zero-length curve collapses onto `start`.
        let s = if arc_total > 0.0 {
            travelled / arc_total
        } else {
            0.0
        };
        let y_bottom = start.y_bottom + (end.y_bottom - start.y_bottom) * s;
        let y_top = start.y_top + (end.y_top - start.y_top) * s;
        // Bottom vertex (uv.y = 1), then top (uv.y = 0), for consistent winding.
        positions.push([p.x, y_bottom, p.z]);
        normals.push([0.0, 1.0, 0.0]);
        uvs.push([travelled, 1.0]);
        positions.push([p.x, y_top, p.z]);
        normals.push([0.0, 1.0, 0.0]);
        uvs.push([travelled, 0.0]);
    }

    let mut indices: Vec<u32> = Vec::with_capacity(n * 6);
    for i in 0..n {
        let i = i as u32;
        let b0 = i * 2; // bottom of segment i
        let t0 = i * 2 + 1; // top of segment i
        let b1 = i * 2 + 2; // bottom of segment i+1
        let t1 = i * 2 + 3; // top of segment i+1
        indices.extend_from_slice(&[b0, b1, t0, t0, b1, t1]);
    }

    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        bevy::asset::RenderAssetUsages::default(),
    );
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uvs);
    mesh.insert_indices(bevy::mesh::Indices::U32(indices));
    (mesh, arc_total)
}

pub const EDGE_SHADER_HANDLE: Handle<Shader> = uuid_handle!("45444745-0000-4000-8000-000000000001");

#[derive(Asset, TypePath, AsBindGroup, Clone)]
pub struct EdgeMaterial {
    /// Strand colour at its start, from `render::strand_color`; only RGB is read.
    #[uniform(0)]
    pub band_color_start: LinearRgba,
    /// Strand colour at its end; differs from the start only at a cast.
    #[uniform(0)]
    pub band_color_end: LinearRgba,
    /// Seconds since app start; not read by the shader yet.
    #[uniform(0)]
    pub time: f32,
    /// Coverage at the start: 0.0 solid band, 1.0 hairline; ramps toward `line_mode_end`.
    #[uniform(0)]
    pub line_mode_start: f32,
    /// Half-thickness of the hairline in `uv.y` space.
    #[uniform(0)]
    pub line_half_thickness: f32,
    /// Coverage style at the ribbon's end.
    #[uniform(0)]
    pub line_mode_end: f32,
    /// World height at the start; lets the shader widen a strand in world units.
    #[uniform(0)]
    pub height_start: f32,
    /// World height of the ribbon at its end.
    #[uniform(0)]
    pub height_end: f32,
    /// Total arc length in world units; `uv.x` is divided by it.
    #[uniform(0)]
    pub arc_total: f32,
    /// World length of one dash-plus-gap; `0.0` means solid (only pending edges are dashed).
    #[uniform(0)]
    pub dash_period: f32,
    /// Share of a period that is dash.
    #[uniform(0)]
    pub dash_duty: f32,
    /// Level-of-detail opacity at the start (`lod::Lod::content` of the source anchor).
    #[uniform(0)]
    pub opacity_start: f32,
    /// Opacity at the end; differs from the start when a strand crosses a wall.
    #[uniform(0)]
    pub opacity_end: f32,
}

/// Per-end strand opacity for `EdgeMaterial`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StrandOpacity {
    pub start: f32,
    pub end: f32,
}

impl StrandOpacity {
    pub const fn uniform(opacity: f32) -> Self {
        Self {
            start: opacity,
            end: opacity,
        }
    }

    pub fn invisible(&self) -> bool {
        self.start <= 0.0 && self.end <= 0.0
    }
}

impl Material for EdgeMaterial {
    fn fragment_shader() -> ShaderRef {
        EDGE_SHADER_HANDLE.into()
    }

    /// Masked so strands write depth for the depth cue; blended only while LOD grading dims
    /// either end.
    fn alpha_mode(&self) -> AlphaMode {
        if self.opacity_start >= 1.0 && self.opacity_end >= 1.0 {
            AlphaMode::Mask(COVERAGE_CUTOFF)
        } else {
            AlphaMode::Blend
        }
    }

    fn specialize(
        _pipeline: &MaterialPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        _layout: &MeshVertexBufferLayoutRef,
        _key: MaterialPipelineKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        descriptor.primitive.cull_mode = None;
        Ok(())
    }
}

pub struct EdgePlugin;

impl Plugin for EdgePlugin {
    fn build(&self, app: &mut App) {
        load_internal_asset!(
            app,
            EDGE_SHADER_HANDLE,
            "../assets/shaders/edge_band.wgsl",
            Shader::from_wgsl
        );
        app.add_plugins(MaterialPlugin::<EdgeMaterial>::default())
            .add_systems(Update, update_edge_material_time);
    }
}

/// Push the current time into every `EdgeMaterial` (reserved for a future edge animation).
fn update_edge_material_time(time: Res<Time>, mut materials: ResMut<Assets<EdgeMaterial>>) {
    let t = time.elapsed_secs();
    for (_id, m) in materials.iter_mut() {
        m.time = t;
    }
}

/// Pixels per cell in a body-face text texture; sized for the near end of the zoom range.
const FACE_TEX_CELL_PX: u32 = 128;

/// Rasterise `text` across a `cells`-by-one-cell body face at a fixed pitch of
/// `layout::NAME_CHARS_PER_CELL` characters per cell, white glyphs over `background`.
///
/// Opaque; texels are stored divided by `render::DISPLAY_WHITE`, which the material restores.
pub fn rasterize_face_text(
    font: &ab_glyph::FontRef<'_>,
    text: &str,
    cells: u32,
    background: &crate::render::FaceBackground,
    images: &mut Assets<Image>,
) -> Handle<Image> {
    let w = (cells.max(1) * FACE_TEX_CELL_PX) as usize;
    let h = FACE_TEX_CELL_PX as usize;

    // Background in linear space, pre-divided by the material's gain. `x / (w - 1)` lands the
    // ramp's ends exactly on the face edges under clamp-to-edge sampling.
    let stored_bg = |x: usize, y: usize| {
        let axis = |i: usize, n: usize| {
            if n > 1 {
                i as f32 / (n - 1) as f32
            } else {
                0.0
            }
        };
        let sampled = background.sample(axis(x, w), axis(y, h));
        LinearRgba::new(
            sampled.red / crate::render::DISPLAY_WHITE,
            sampled.green / crate::render::DISPLAY_WHITE,
            sampled.blue / crate::render::DISPLAY_WHITE,
            1.0,
        )
    };

    // Coverage per pixel; overlapping glyphs keep the maximum.
    let mut coverage = vec![0.0f32; w * h];

    let pitch = FACE_TEX_CELL_PX as f32 / crate::layout::NAME_CHARS_PER_CELL as f32;
    // `PxScale` is relative to ascent-to-descent, not the em square: size off the advance.
    let unit = ab_glyph::Font::as_scaled(font, ab_glyph::PxScale::from(1.0));
    let unit_advance =
        ab_glyph::ScaleFont::h_advance(&unit, ab_glyph::Font::glyph_id(unit.font, '0'));
    let px = ab_glyph::PxScale::from(if unit_advance > 0.0 {
        pitch / unit_advance
    } else {
        pitch
    });
    let scaled = ab_glyph::Font::as_scaled(font, px);
    let ascent = ab_glyph::ScaleFont::ascent(&scaled);
    let descent = ab_glyph::ScaleFont::descent(&scaled);
    let baseline_y = ascent + (FACE_TEX_CELL_PX as f32 - (ascent - descent)) * 0.5;
    // Centre the name within its whole-cell body.
    let used = text.chars().count() as f32 * pitch;
    let mut pen_x = (w as f32 - used) * 0.5;

    for c in text.chars() {
        let glyph = ab_glyph::Font::glyph_id(scaled.font, c)
            .with_scale_and_position(px, ab_glyph::point(pen_x, baseline_y));
        if let Some(outline) = ab_glyph::Font::outline_glyph(font, glyph) {
            let bounds = outline.px_bounds();
            outline.draw(|gx, gy, ink| {
                let px_x = gx as i32 + bounds.min.x as i32;
                let px_y = gy as i32 + bounds.min.y as i32;
                if px_x < 0 || px_y < 0 || px_x as usize >= w || px_y as usize >= h {
                    return;
                }
                let cell = &mut coverage[px_y as usize * w + px_x as usize];
                *cell = cell.max(ink);
            });
        }
        pen_x += pitch;
    }

    // Mix from the stored background up to a stored 1.0 (= `DISPLAY_WHITE` after the gain).
    let mut buf: Vec<u8> = Vec::with_capacity(w * h * 4);
    for (i, ink) in coverage.into_iter().enumerate() {
        let bg = stored_bg(i % w, i / w);
        let lit = LinearRgba::new(
            bg.red + (1.0 - bg.red) * ink,
            bg.green + (1.0 - bg.green) * ink,
            bg.blue + (1.0 - bg.blue) * ink,
            1.0,
        );
        buf.extend_from_slice(&Color::LinearRgba(lit).to_srgba().to_u8_array());
    }

    let mut image = Image::new(
        Extent3d {
            width: w as u32,
            height: h as u32,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        buf,
        TextureFormat::Rgba8UnormSrgb,
        bevy::asset::RenderAssetUsages::RENDER_WORLD,
    );
    image.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
        address_mode_u: ImageAddressMode::ClampToEdge,
        address_mode_v: ImageAddressMode::ClampToEdge,
        address_mode_w: ImageAddressMode::ClampToEdge,
        mag_filter: ImageFilterMode::Linear,
        min_filter: ImageFilterMode::Linear,
        mipmap_filter: ImageFilterMode::Linear,
        ..default()
    });
    images.add(image)
}
