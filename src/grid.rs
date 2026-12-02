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

/// Must match `MAX_FOOTPRINTS` in `assets/shaders/grid.wgsl`.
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
    /// Outline min corner in plane coordinates; an empty rect draws no outline.
    #[uniform(0)]
    pub border_min: Vec2,
    /// Outline max corner in plane coordinates.
    #[uniform(0)]
    pub border_max: Vec2,
    #[uniform(0)]
    pub border_color: LinearRgba,
    /// 1.0 = outline in `border_color`, 0.0 = in `line_color`.
    #[uniform(0)]
    pub border_active: f32,
    /// Multiplier over `line_thickness` for the border.
    #[uniform(0)]
    pub border_thickness: f32,
    /// Active entries in `footprints` (0..=MAX_FOOTPRINTS).
    #[uniform(0)]
    pub footprint_count: u32,
    /// 1.0 = draw interior grid lines; the outline is governed by `border_min`/`border_max`.
    #[uniform(0)]
    pub lines_active: f32,
    /// World axes defining the plane's 2D coordinates, which all other 2D uniforms use.
    /// `w` is padding.
    #[uniform(0)]
    pub axis_u: Vec4,
    #[uniform(0)]
    pub axis_v: Vec4,
    /// World-space point the distance fade is measured from (the caret's cell). `w` is padding.
    #[uniform(0)]
    pub fog_origin: Vec4,
    /// Footprints of multi-cell nodes (`xy` = min, `zw` = max), inside which grid lines are hidden.
    #[uniform(0)]
    pub footprints: [Vec4; MAX_FOOTPRINTS],
}

impl GridMaterial {
    /// Shared style of every volume surface. `fade` scales alpha (`lod::Lod::surface`), `tone`
    /// scales brightness (`lod::Lod::tone`). Outline, lines and footprints start off.
    pub fn scope_surface(
        axis_u: Vec3,
        axis_v: Vec3,
        fade: f32,
        tone: f32,
        fog_origin: Vec3,
    ) -> Self {
        Self {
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
        // `spawn_grid` is not registered; scope surfaces frame each volume instead.
        app.init_resource::<GridConfig>()
            .add_plugins(MaterialPlugin::<GridMaterial>::default());
    }
}

/// Marker for the base (Y=0) grid, which hover/click systems skip.
#[allow(dead_code)]
#[derive(Component)]
pub struct BaseGridEntity;

/// The world-wide Y=0 grid, 400 cells on a side; unused but kept in case a ground plane returns.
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
            fog_origin: Vec4::ZERO,
            footprints: [Vec4::ZERO; MAX_FOOTPRINTS],
        })),
        BaseGridEntity,
    ));
}
