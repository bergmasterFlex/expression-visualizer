//! Full-screen post-process that darkens the unlit scene by depth: halo, rim and crease.
//! Reads the main depth texture: OIT already makes it bindable, so no depth prepass is needed.
//! Only opaque geometry writes depth, so blended overlays (caret, grid, Z planes) stay out of it.

use bevy::asset::{load_internal_asset, uuid_handle};
use bevy::core_pipeline::core_3d::graph::{Core3d, Node3d};
use bevy::core_pipeline::FullscreenShader;
use bevy::ecs::query::QueryItem;
use bevy::image::BevyDefault;
use bevy::prelude::*;
use bevy::render::extract_component::{
    ComponentUniforms, DynamicUniformIndex, ExtractComponent, ExtractComponentPlugin,
    UniformComponentPlugin,
};
use bevy::render::render_graph::{
    NodeRunError, RenderGraphContext, RenderGraphExt, RenderLabel, ViewNode, ViewNodeRunner,
};
use bevy::render::render_resource::binding_types::{
    sampler, texture_2d, texture_depth_2d, uniform_buffer,
};
use bevy::render::render_resource::*;
use bevy::render::renderer::{RenderContext, RenderDevice};
use bevy::render::view::{ViewDepthTexture, ViewTarget};
use bevy::render::{RenderApp, RenderStartup};

pub const DEPTH_CUE_SHADER_HANDLE: Handle<Shader> =
    uuid_handle!("44455054-4820-4355-8000-000000000001");

/// Depth-cue parameters, extracted to the view entity as a dynamic uniform.
#[derive(Component, Clone, Copy, ExtractComponent, ShaderType)]
pub struct DepthCue {
    /// Depth-carrying entries of `clip_from_view`; they invert stored depth for any projection.
    pub clip_z_scale: f32,
    pub clip_z_offset: f32,
    pub clip_w_scale: f32,
    pub clip_w_offset: f32,
    /// Pixels per cell at the caret plane; all lengths below are in cells.
    pub cell_pixels: f32,
    /// Reach of the halo, in cells.
    pub halo_radius: f32,
    /// How dark the halo goes at full separation, `0.0..=1.0`.
    pub halo_strength: f32,
    /// Separation in cells at which one neighbour counts as fully nearer; caps the background's pull.
    pub halo_depth: f32,
    /// Reach of the rim, in cells.
    pub edge_radius: f32,
    /// How dark the edge goes at full separation, `0.0..=1.0`.
    pub edge_strength: f32,
    /// Separation, in cells, at which a single neighbour counts as fully nearer.
    pub edge_depth: f32,
    /// Width of the crease line (fold between two faces of one body), in cells.
    pub crease_width: f32,
    /// How dark the crease goes at a full bend, `0.0..=1.0`.
    pub crease_strength: f32,
    /// Bend in radians at which a crease reaches full strength; it starts at half of this.
    pub crease_angle: f32,
    /// Which of [`MODE_CREASE`], [`MODE_DARKENING`] the pass draws.
    pub mode: u32,
}

/// The crease line alone; both modes draw creases.
pub const MODE_CREASE: u32 = 0;
/// Depth darkening at both scales on top of the crease line — the cue proper.
pub const MODE_DARKENING: u32 = 1;

// Defaults. Every length is in cells, not pixels; the shader scales by `cell_pixels`.
const HALO_RADIUS: f32 = 0.4;
const HALO_STRENGTH: f32 = 0.55;
const HALO_DEPTH: f32 = 2.0;
const EDGE_RADIUS: f32 = 0.05;
const EDGE_STRENGTH: f32 = 0.45;
const EDGE_DEPTH: f32 = 0.5;
const CREASE_WIDTH: f32 = 0.05;
const CREASE_STRENGTH: f32 = 0.22;
const CREASE_ANGLE: f32 = 0.35;

impl Default for DepthCue {
    /// Projection fields are placeholders until `sync_depth_cue` overwrites them.
    fn default() -> Self {
        Self {
            clip_z_scale: 1.0,
            clip_z_offset: 0.0,
            clip_w_scale: 0.0,
            clip_w_offset: 1.0,
            cell_pixels: crate::camera::DEFAULT_CELL_PIXELS,
            halo_radius: HALO_RADIUS,
            halo_strength: HALO_STRENGTH,
            halo_depth: HALO_DEPTH,
            edge_radius: EDGE_RADIUS,
            edge_strength: EDGE_STRENGTH,
            edge_depth: EDGE_DEPTH,
            crease_width: CREASE_WIDTH,
            crease_strength: CREASE_STRENGTH,
            crease_angle: CREASE_ANGLE,
            mode: MODE_DARKENING,
        }
    }
}

/// Read off the projection matrix itself, so it is right for any semi-ortho blend.
fn sync_depth_cue(
    orbit: Res<super::camera::OrbitCamera>,
    mut cues: Query<(&Projection, &mut DepthCue)>,
) {
    for (projection, mut cue) in &mut cues {
        let clip_from_view = projection.get_clip_from_view();
        // Column-major: `z_axis` scales view Z into clip, `w_axis` is the constant term.
        let z = clip_from_view.z_axis;
        let w = clip_from_view.w_axis;
        // Write only on change so extraction's change detection stays meaningful.
        if cue.clip_z_scale != z.z
            || cue.clip_z_offset != w.z
            || cue.clip_w_scale != z.w
            || cue.clip_w_offset != w.w
            || cue.cell_pixels != orbit.cell_pixels
        {
            cue.clip_z_scale = z.z;
            cue.clip_z_offset = w.z;
            cue.clip_w_scale = z.w;
            cue.clip_w_offset = w.w;
            cue.cell_pixels = orbit.cell_pixels;
        }
    }
}

pub struct DepthCuePlugin;

impl Plugin for DepthCuePlugin {
    fn build(&self, app: &mut App) {
        load_internal_asset!(
            app,
            DEPTH_CUE_SHADER_HANDLE,
            "../assets/shaders/depth_cue.wgsl",
            Shader::from_wgsl
        );

        app.add_plugins((
            ExtractComponentPlugin::<DepthCue>::default(),
            UniformComponentPlugin::<DepthCue>::default(),
        ))
        .add_systems(Update, sync_depth_cue);

        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            return;
        };

        render_app
            .add_systems(RenderStartup, init_pipeline)
            .add_render_graph_node::<ViewNodeRunner<DepthCueNode>>(Core3d, DepthCueLabel)
            // After the OIT resolve and before tonemapping, so it darkens in linear HDR.
            .add_render_graph_edges(
                Core3d,
                (Node3d::EndMainPass, DepthCueLabel, Node3d::Tonemapping),
            );
    }
}

#[derive(Debug, Hash, PartialEq, Eq, Clone, RenderLabel)]
struct DepthCueLabel;

#[derive(Resource)]
struct DepthCuePipeline {
    layout: BindGroupLayoutDescriptor,
    sampler: Sampler,
    pipeline_id: CachedRenderPipelineId,
    pipeline_id_hdr: CachedRenderPipelineId,
}

fn init_pipeline(
    mut commands: Commands,
    render_device: Res<RenderDevice>,
    fullscreen_shader: Res<FullscreenShader>,
    pipeline_cache: Res<PipelineCache>,
) {
    let layout = BindGroupLayoutDescriptor::new(
        "depth_cue_bind_group_layout",
        &BindGroupLayoutEntries::sequential(
            ShaderStages::FRAGMENT,
            (
                texture_2d(TextureSampleType::Float { filterable: true }),
                sampler(SamplerBindingType::Filtering),
                // Single-sampled: OIT panics with MSAA, so the camera is `Msaa::Off`.
                texture_depth_2d(),
                uniform_buffer::<DepthCue>(true),
            ),
        ),
    );

    let mut desc = RenderPipelineDescriptor {
        label: Some("depth_cue_pipeline".into()),
        layout: vec![layout.clone()],
        vertex: fullscreen_shader.to_vertex_state(),
        fragment: Some(FragmentState {
            shader: DEPTH_CUE_SHADER_HANDLE,
            targets: vec![Some(ColorTargetState {
                format: TextureFormat::bevy_default(),
                blend: None,
                write_mask: ColorWrites::ALL,
            })],
            ..default()
        }),
        ..default()
    };
    let pipeline_id = pipeline_cache.queue_render_pipeline(desc.clone());

    // The camera renders HDR; the LDR pipeline only keeps turning HDR off a one-line change.
    desc.fragment.as_mut().unwrap().targets[0]
        .as_mut()
        .unwrap()
        .format = ViewTarget::TEXTURE_FORMAT_HDR;
    let pipeline_id_hdr = pipeline_cache.queue_render_pipeline(desc);

    commands.insert_resource(DepthCuePipeline {
        layout,
        sampler: render_device.create_sampler(&SamplerDescriptor::default()),
        pipeline_id,
        pipeline_id_hdr,
    });
}

#[derive(Default)]
struct DepthCueNode;

impl ViewNode for DepthCueNode {
    type ViewQuery = (
        &'static ViewTarget,
        &'static ViewDepthTexture,
        &'static DynamicUniformIndex<DepthCue>,
    );

    fn run<'w>(
        &self,
        _graph: &mut RenderGraphContext,
        render_context: &mut RenderContext<'w>,
        (view_target, view_depth, cue_index): QueryItem<'w, '_, Self::ViewQuery>,
        world: &'w World,
    ) -> Result<(), NodeRunError> {
        let cue_pipeline = world.resource::<DepthCuePipeline>();
        let pipeline_cache = world.resource::<PipelineCache>();

        let pipeline_id = if view_target.is_hdr() {
            cue_pipeline.pipeline_id_hdr
        } else {
            cue_pipeline.pipeline_id
        };
        let Some(pipeline) = pipeline_cache.get_render_pipeline(pipeline_id) else {
            return Ok(());
        };

        let Some(cue_binding) = world
            .resource::<ComponentUniforms<DepthCue>>()
            .uniforms()
            .binding()
        else {
            return Ok(());
        };

        let post_process = view_target.post_process_write();

        let bind_group = render_context.render_device().create_bind_group(
            "depth_cue_bind_group",
            &pipeline_cache.get_bind_group_layout(&cue_pipeline.layout),
            &BindGroupEntries::sequential((
                post_process.source,
                &cue_pipeline.sampler,
                view_depth.view(),
                cue_binding.clone(),
            )),
        );

        let mut render_pass = render_context.begin_tracked_render_pass(RenderPassDescriptor {
            label: Some("depth_cue_pass"),
            color_attachments: &[Some(RenderPassColorAttachment {
                view: post_process.destination,
                depth_slice: None,
                resolve_target: None,
                ops: Operations::default(),
            })],
            // The depth texture is bound for reading, so it cannot also be the attachment.
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });

        render_pass.set_render_pipeline(pipeline);
        render_pass.set_bind_group(0, &bind_group, &[cue_index.index()]);
        render_pass.draw(0..3, 0..1);

        Ok(())
    }
}
