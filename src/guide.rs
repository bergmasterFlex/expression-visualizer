//! Dashed guides from the caret to the faces of the volume it stands in.
//!
//! The dashes come from the shader; one unit cube, scaled along its axis, serves every guide.

use bevy::asset::{load_internal_asset, uuid_handle};
use bevy::mesh::MeshVertexBufferLayoutRef;
use bevy::pbr::{MaterialPipeline, MaterialPipelineKey};
use bevy::prelude::*;
use bevy::reflect::TypePath;
use bevy::render::render_resource::*;
use bevy::shader::ShaderRef;

/// Whether the guides are drawn (a checkbox, off by default).
#[derive(Resource)]
pub struct Guides(pub bool);

impl Default for Guides {
    fn default() -> Self {
        Self(false)
    }
}

pub const GUIDE_SHADER_HANDLE: Handle<Shader> =
    uuid_handle!("47554944-4500-4000-8000-000000000001");

/// Must match `COVERAGE_CUTOFF` in `assets/shaders/guide.wgsl`.
pub const COVERAGE_CUTOFF: f32 = 0.5;

/// Length of one dash-plus-gap in world units; divides the cell so breaks fall on grid lines.
pub const DASH_PERIOD: f32 = crate::render::CELL * 0.5;

pub const DASH_DUTY: f32 = 0.5;

#[derive(Asset, TypePath, AsBindGroup, Clone)]
pub struct GuideMaterial {
    #[uniform(0)]
    pub color: LinearRgba,
    /// The world axis the dashes are counted along. `w` is padding.
    #[uniform(0)]
    pub axis: Vec4,
    #[uniform(0)]
    pub dash_period: f32,
    #[uniform(0)]
    pub dash_duty: f32,
    /// Keeps the uniform block 16-byte aligned.
    #[uniform(0)]
    pub _pad: Vec2,
}

impl GuideMaterial {
    /// A guide along `axis` with linear grey `level`.
    pub fn along(axis: Vec3, level: f32) -> Self {
        Self {
            color: LinearRgba::new(level, level, level, 1.0),
            axis: axis.extend(0.0),
            dash_period: DASH_PERIOD,
            dash_duty: DASH_DUTY,
            _pad: Vec2::ZERO,
        }
    }
}

impl Material for GuideMaterial {
    fn fragment_shader() -> ShaderRef {
        GUIDE_SHADER_HANDLE.into()
    }

    /// Masked so the scene occludes guides and they spend no OIT slots.
    fn alpha_mode(&self) -> AlphaMode {
        AlphaMode::Mask(COVERAGE_CUTOFF)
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

pub struct GuidePlugin;

impl Plugin for GuidePlugin {
    fn build(&self, app: &mut App) {
        load_internal_asset!(
            app,
            GUIDE_SHADER_HANDLE,
            "../assets/shaders/guide.wgsl",
            Shader::from_wgsl
        );
        app.add_plugins(MaterialPlugin::<GuideMaterial>::default());
    }
}
