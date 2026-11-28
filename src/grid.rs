use bevy::asset::{load_internal_asset, uuid_handle};
use bevy::mesh::MeshVertexBufferLayoutRef;
use bevy::pbr::{MaterialPipeline, MaterialPipelineKey};
use bevy::prelude::*;
use bevy::reflect::TypePath;
use bevy::render::render_resource::*;
use bevy::shader::ShaderRef;

// --- Configuration ---

#[derive(Resource)]
pub struct GridConfig {
    pub spacing: f32,
    pub half_extent: f32,
    /// Distance (in world units) from origin where the grid starts fading out.
    pub fade_start: f32,
    /// Distance where the grid becomes fully transparent.
    pub fade_end: f32,
}

impl Default for GridConfig {
    fn default() -> Self {
        Self {
            spacing: crate::render::CELL,
            half_extent: 200.0,
            fade_start: crate::render::CELL * 5.0,
            fade_end: crate::render::CELL * 34.0,
        }
    }
}

// --- Shader Material ---

pub const GRID_SHADER_HANDLE: Handle<Shader> = uuid_handle!("47524944-4d41-4000-8000-000000000001");

/// Maximum number of multi-cell node footprints that can suppress interior
/// grid lines in a single grid mesh. Must match `MAX_FOOTPRINTS` in
/// `assets/shaders/grid.wgsl`.
pub const MAX_FOOTPRINTS: usize = 16;

#[derive(Asset, TypePath, AsBindGroup, Clone)]
pub struct GridMaterial {
    #[uniform(0)]
    pub plane_color: LinearRgba,
    #[uniform(0)]
    pub line_color: LinearRgba,
    #[uniform(0)]
    pub spacing: f32,
    #[uniform(0)]
    pub fade_start: f32,
    #[uniform(0)]
    pub fade_end: f32,
    #[uniform(0)]
    pub line_thickness: f32,
    /// Plane coordinates of the surface's own outline, min corner. The outline
    /// is drawn whenever `border_min < border_max` on both axes — an empty rect
    /// draws none.
    #[uniform(0)]
    pub border_min: Vec2,
    /// Plane coordinates of the surface's own outline, max corner.
    #[uniform(0)]
    pub border_max: Vec2,
    /// The outline's colour while `border_active` is on.
    #[uniform(0)]
    pub border_color: LinearRgba,
    /// 1.0 = outline in `border_color`, 0.0 = in `line_color`.
    #[uniform(0)]
    pub border_active: f32,
    /// Multiplier over the normal line width for the border.
    #[uniform(0)]
    pub border_thickness: f32,
    /// Number of active entries in `footprints` (0..=MAX_FOOTPRINTS).
    #[uniform(0)]
    pub footprint_count: u32,
    /// 1.0 = draw the interior grid lines, 0.0 = only the bare plane (and its
    /// outline, which `border_min`/`border_max` govern on their own).
    #[uniform(0)]
    pub lines_active: f32,
    /// World axes the plane's 2D grid coordinates are read along: a fragment
    /// at world `p` sits at `(dot(p, axis_u), dot(p, axis_v))`. `X`/`Z` for a
    /// horizontal plane, `X`/`Y` for a plane standing on the Z axis. Every
    /// other 2D uniform here — hover, border, footprints — is in those same
    /// coordinates. `w` is unused padding.
    #[uniform(0)]
    pub axis_u: Vec4,
    #[uniform(0)]
    pub axis_v: Vec4,
    /// The point the distance fade is measured from: the centre of the cell the
    /// caret stands on, in world space. The one uniform here that is *not* in
    /// the plane's own two coordinates — the fade needs all three axes, or it
    /// would be blind to the one each surface stands on. `w` is unused padding.
    #[uniform(0)]
    pub fog_origin: Vec4,
    /// World-space footprints of multi-cell nodes: `xy = min.xz`, `zw =
    /// max.xz`. Fragments whose neighbours across the nearest grid line all
    /// lie inside the same footprint suppress that line.
    #[uniform(0)]
    pub footprints: [Vec4; MAX_FOOTPRINTS],
}

impl GridMaterial {
    /// The style every volume surface shares: the floor a volume stands on, the
    /// back wall behind it, and the two Z faces closing it. `axis_u`/`axis_v`
    /// orient the grid on the plane.
    ///
    /// `fade` is what survives of this volume at the distance it stands from the
    /// caret's, as `lod::Lod::content` grades it. It takes the alpha of both
    /// colours and leaves the hues alone: a volume further off is the same
    /// surface seen through more walls, not a differently coloured one.
    ///
    /// `tone` is the outward half of the grading, `lod::Lod::tone`: it scales
    /// both colours toward black, so the volumes the caret has climbed out of
    /// darken around the one it is in. Brightness only — the hue stays put for
    /// the same reason `fade` leaves it alone.
    ///
    /// `fog_origin` is where the *other* fade hangs from — the smooth one the
    /// shader runs on distance, as against the stepped one `fade` carries. It
    /// is the caret's cell centre, and passing it rather than assuming the
    /// origin is what lets the lit region travel with the work. Baked in here
    /// because a caret move rebuilds the scene, the reading `lod` already
    /// takes.
    ///
    /// Outline, lines and footprints all start off. `spawn_volume_surfaces`
    /// gives every surface its outline and footprints to the floor;
    /// `lines_active` and `border_active` follow the caret.
    pub fn scope_surface(
        axis_u: Vec3,
        axis_v: Vec3,
        fade: f32,
        tone: f32,
        fog_origin: Vec3,
    ) -> Self {
        Self {
            // Neutral, like the background it is laid over.
            plane_color: LinearRgba::new(0.075 * tone, 0.075 * tone, 0.075 * tone, 0.55 * fade),
            line_color: LinearRgba::new(0.22 * tone, 0.22 * tone, 0.22 * tone, 0.4 * fade),
            spacing: crate::render::CELL,
            fade_start: crate::render::CELL * 5.0,
            fade_end: crate::render::CELL * 34.0,
            line_thickness: 1.5,
            border_min: Vec2::ZERO,
            border_max: Vec2::ZERO,
            border_color: LinearRgba::WHITE,
            border_active: 0.0,
            border_thickness: 1.8,
            footprint_count: 0,
            lines_active: 0.0,
            axis_u: axis_u.extend(0.0),
            axis_v: axis_v.extend(0.0),
            fog_origin: fog_origin.extend(0.0),
            footprints: [Vec4::ZERO; MAX_FOOTPRINTS],
        }
    }
}

impl Material for GridMaterial {
    fn fragment_shader() -> ShaderRef {
        GRID_SHADER_HANDLE.into()
    }

    fn alpha_mode(&self) -> AlphaMode {
        AlphaMode::Blend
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

// --- Plugin ---

pub struct GridPlugin;

impl Plugin for GridPlugin {
    fn build(&self, app: &mut App) {
        load_internal_asset!(
            app,
            GRID_SHADER_HANDLE,
            "../assets/shaders/grid.wgsl",
            Shader::from_wgsl
        );
        // `spawn_grid` is deliberately not registered — see its own note. The
        // resource and the material plugin stay: every scope surface is a
        // `GridMaterial`, and `GridConfig` is what a returning base grid would
        // read.
        app.init_resource::<GridConfig>()
            .add_plugins(MaterialPlugin::<GridMaterial>::default());
    }
}

/// Marker for the base (Y=0) grid so hover/click systems can skip it — the
/// base grid is a passive visual hint, not an interactive surface.
///
/// Nothing wears it at the moment: the base grid is not spawned. Kept with
/// `spawn_grid`, which is the only thing that ever put it on.
#[allow(dead_code)]
#[derive(Component)]
pub struct BaseGridEntity;

/// The world-wide Y=0 grid, 400 cells on a side.
///
/// Not registered any more (see `GridPlugin::build`). The scope surfaces frame
/// each volume themselves now — a floor, a back wall, and the graph's two Z
/// faces — and a plane running out past all of them said nothing they do not
/// say better, while lying under every one of them in the blend order.
///
/// Kept whole rather than deleted: it is a handful of lines, and wanting a
/// ground back is the kind of thing that happens.
#[allow(dead_code)]
fn spawn_grid(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<GridMaterial>>,
    config: Res<GridConfig>,
) {
    let size = config.half_extent * 2.0;
    commands.spawn((
        Mesh3d(meshes.add(Plane3d::default().mesh().size(size, size).build())),
        MeshMaterial3d(materials.add(GridMaterial {
            plane_color: LinearRgba::new(0.21, 0.21, 0.21, 0.08),
            line_color: LinearRgba::new(0.22, 0.22, 0.22, 0.15),
            spacing: config.spacing,
            fade_start: config.fade_start,
            fade_end: config.fade_end,
            line_thickness: 0.6,
            border_min: Vec2::ZERO,
            border_max: Vec2::ZERO,
            border_color: LinearRgba::WHITE,
            border_active: 0.0,
            border_thickness: 1.8,
            footprint_count: 0,
            lines_active: 1.0,
            axis_u: Vec3::X.extend(0.0),
            axis_v: Vec3::Z.extend(0.0),
            // The world origin, which is what this grid's fade always hung
            // from — a ground plane is not addressed by the caret, so it has
            // nothing else to centre on.
            fog_origin: Vec4::ZERO,
            footprints: [Vec4::ZERO; MAX_FOOTPRINTS],
        })),
        BaseGridEntity,
    ));
}
