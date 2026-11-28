//! A full-screen pass that reads the scene's depth buffer.
//!
//! The scene is drawn unlit on purpose — colour carries the type, and lighting
//! would make one type read differently depending on which way a face happens
//! to point. The cost of that choice is that the picture holds no shading
//! gradient at all. The default projection does converge, but only slightly
//! and on purpose (`SEMI_ORTHO_DEPTH_RATIO` in `camera.rs`): it orders a long
//! run of edges, but it does not separate two surfaces that overlap at one
//! point on screen — and in the orthographic option there is no convergence
//! at all. What is left to recover that from is the depth buffer itself, in
//! image space, where it touches neither the materials nor the colours. The
//! pass is added on top of the convergence, not in its place.
//!
//! What the shader makes of it is depth darkening (Luft/Colditz/Deussen,
//! SIGGRAPH 2006) at two scales: a broad reach for the shadow a nearer thing
//! casts across whatever lies behind it, and a tight one for the dark rim at
//! its edge, which is what gives an unlit box a readable outline. One mask,
//! two radii — so both fall away outward on their own and both land outside
//! the silhouette rather than on the nearer thing.
//!
//! Both of those are deliberately blind to a slope, and that leaves one kind
//! of edge they cannot see: the crease where two faces of the *same* body
//! meet. Depth runs on across it without a step — only its slope turns — so a
//! cube read as one flat patch of colour bounded by its outline. A third term
//! picks those up: it recovers each pixel's surface orientation from the depth
//! it already reads and draws a faint line where the orientation turns. Where
//! the depth actually steps it stands aside, because that edge is the rim's.
//!
//! All three come out as a multiplier on the painted colour, so a type's
//! colour still means exactly what it meant.
//!
//! Two things about the depth it reads are worth keeping in mind:
//!
//! - It is the **main** depth texture, not a prepass copy. Order-independent
//!   transparency already asks for `TEXTURE_BINDING` on it, so no depth prepass
//!   is needed and the geometry is not walked a second time.
//! - Only opaque geometry writes depth, so the cue reaches the node bodies and
//!   the strands — the bands and lines that carry a type, whether they run
//!   between two anchors or sit inside one. The strands were blended at first
//!   and so invisible here, which had it exactly backwards: how high a strand
//!   floats above the plane is the hardest thing in the picture to judge.
//!   What still blends and stays out of it is the caret, the grid and the
//!   Z-level planes, none of which are part of the scene the cue is about.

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

/// The key to reading the depth buffer back, carried on the camera.
///
/// It rides on the camera rather than sitting in a resource because that is
/// what puts it in front of the render world: `ExtractComponent` copies it to
/// the view entity, where the node can reach it as a dynamic uniform.
#[derive(Component, Clone, Copy, ExtractComponent, ShaderType)]
pub struct DepthCue {
    /// The four entries of `clip_from_view` that carry depth, which is all it
    /// takes to turn a stored depth back into a distance.
    ///
    /// A projection matrix sends a view-space `z` to `clip.z = a·z + b` and
    /// `clip.w = c·z + d`, and the buffer holds `clip.z / clip.w`. Those four
    /// numbers therefore invert it exactly, and — this is the point — they do
    /// so for *any* projection: parallel, converging, or the blend between
    /// them that the semi-orthographic camera actually hands over. The depth
    /// shear does not disturb them either; it mixes X and Y out of Z and
    /// leaves the Z and W rows alone.
    ///
    /// This used to be a near/far pair with a straight lerp between them. That
    /// is right only while the projection is parallel. Under the converging
    /// one the stored depth crowds into a thin band near zero, so a lerp read
    /// a whole cell of separation as about four hundredths of one, and the cue
    /// all but vanished exactly where the perspective had started to help.
    pub clip_z_scale: f32,
    pub clip_z_offset: f32,
    pub clip_w_scale: f32,
    pub clip_w_offset: f32,
    /// Pixels one cell covers at the caret plane — the bridge between the
    /// lengths below, which are all in cells, and the pixels a pass works in.
    pub cell_pixels: f32,
    /// Reach of the halo, in cells.
    pub halo_radius: f32,
    /// How dark the halo goes at full separation, `0.0..=1.0`.
    pub halo_strength: f32,
    /// Separation, in cells, at which a single neighbour counts as fully nearer.
    /// Caps what any one of them can contribute, so the background — which sits
    /// effectively at infinity — cannot saturate the whole kernel by itself.
    pub halo_depth: f32,
    /// Reach of the dark edge, in cells — the rim rather than the shadow.
    pub edge_radius: f32,
    /// How dark the edge goes at full separation, `0.0..=1.0`.
    pub edge_strength: f32,
    /// Separation, in cells, at which a single neighbour counts as fully nearer.
    pub edge_depth: f32,
    /// Width of the crease line, in cells — the fold between two faces of one
    /// body, which the halo and the rim cannot see because the depth does not
    /// step there.
    pub crease_width: f32,
    /// How dark the crease goes at a full bend, `0.0..=1.0`.
    pub crease_strength: f32,
    /// Bend, in radians, at which a crease reaches `crease_strength`. It starts
    /// at half of this, so the slight drift of a plane's orientation under the
    /// converging projection never draws a line of its own.
    pub crease_angle: f32,
    /// Which of [`MODE_CREASE`], [`MODE_DARKENING`] the pass draws.
    pub mode: u32,
}

/// The crease line alone, without the darkening.
///
/// The crease is not part of what the switch controls: it is the shape of a
/// body, not a hint about depth, and with it gone a box falls back to a flat
/// patch of colour. So there is no mode that passes the frame through
/// untouched any more — both travel the same ping-pong path and both draw the
/// folds, and what changes between them is the halo and the rim and nothing
/// else.
pub const MODE_CREASE: u32 = 0;
/// Depth darkening at both scales on top of the crease line — the cue proper.
pub const MODE_DARKENING: u32 = 1;
// A third mode drew the linearised depth itself, as one contour band per cell
// — not a cue but a way to see what the cue was reading. It was scaffolding
// for building this pass and had no reader left once the pass was right, so it
// is gone from here and from the shader together.

// Defaults, gathered here because they are the knobs worth turning and nothing
// else in the module is.
//
// **Every length is in cells, none in pixels.** The shader multiplies by
// `cell_pixels` to get there. A cue measured in pixels holds its size while the
// picture shrinks under it, so zooming out makes the same outline read as ever
// heavier furniture around ever smaller nodes — which is exactly how it went
// wrong the first time round. In cells it keeps its proportion, and when the
// zoom drives it under a pixel the shader fades it instead of letting it sit
// there at a stubborn pixel wide.
//
// `camera::DEFAULT_CELL_PIXELS` is 40, so the radius below is the sixteen
// pixels it used to be at the default zoom, and the line a little over one.
const HALO_RADIUS: f32 = 0.4;
const HALO_STRENGTH: f32 = 0.55;
const HALO_DEPTH: f32 = 2.0;
/// Two pixels at the default zoom — about the width of a strand, so the rim
/// reads as the edge of a thing rather than as a second thing beside it.
const EDGE_RADIUS: f32 = 0.05;
const EDGE_STRENGTH: f32 = 0.45;
/// Half a cell, so a rim is at full strength long before the separation the
/// halo needs. The rim says *there is an edge here*; how deep the step goes is
/// the halo's job to say.
const EDGE_DEPTH: f32 = 0.5;
/// Two pixels at the default zoom, which is what the shader draws a crease at:
/// one pixel on either face. Any wider is not possible without blurring, so
/// this sets where it starts to fade as the camera pulls back.
const CREASE_WIDTH: f32 = 0.05;
/// Lighter than the rim on purpose. The rim separates two things; a crease
/// only says where one thing turns a corner, and it lands on the node's own
/// colour rather than beside it.
const CREASE_STRENGTH: f32 = 0.22;
/// About twenty degrees. A box's corners are ninety and read at full strength;
/// a frustum's gentler fold still reads, while anything under ten degrees —
/// which a flat face never comes near — draws nothing.
const CREASE_ANGLE: f32 = 0.35;

impl Default for DepthCue {
    /// On, and with a projection that will be overwritten on the first update.
    ///
    /// The cue is what the scene is meant to look like: it is drawn unlit and
    /// often parallel, and without the darkening there is no geometric cue
    /// left to say which of two touching faces is in front. It stood off by
    /// default only for as long as a key was the only way to reach it.
    ///
    /// `sync_depth_cue` owns those four projection numbers; standing values
    /// here would only be a second answer to the same question. The
    /// identity-ish pair below is merely something finite to divide by until
    /// it arrives.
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

/// Keep the cue's picture of the camera in step with the camera.
///
/// Read off the projection matrix itself rather than rebuilt from the numbers
/// that went into it. The bound projection is one of three things depending on
/// how far the semi-orthographic blend has been pushed, and the only way to be
/// right about all three — including the blend, which is neither of the other
/// two — is to ask the matrix they all end up as.
fn sync_depth_cue(
    orbit: Res<super::camera::OrbitCamera>,
    mut cues: Query<(&Projection, &mut DepthCue)>,
) {
    for (projection, mut cue) in &mut cues {
        let clip_from_view = projection.get_clip_from_view();
        // Column-major: the Z column scales view Z into clip, the W column is
        // the constant added to it. `z_axis.w`/`w_axis.w` are what make the
        // difference between a parallel projection and a converging one.
        let z = clip_from_view.z_axis;
        let w = clip_from_view.w_axis;
        // Written through `Mut` only where something actually differs, so the
        // change detection that drives extraction stays meaningful.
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
            // After `EndMainPass`, so the OIT resolve — which sits between the
            // transparent pass and that label — has already composited, and
            // before tonemapping, so the work happens in linear HDR. A cue that
            // darkens belongs on the linear side of the curve; past the
            // tonemapper the same factor would bend with the curve's slope and
            // read differently in the bright parts of the frame than in the
            // dark ones.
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
                // The frame as the main pass left it.
                texture_2d(TextureSampleType::Float { filterable: true }),
                sampler(SamplerBindingType::Filtering),
                // The scene's depth. Plain rather than multisampled: OIT
                // refuses to run with MSAA on — it panics outright — so the
                // camera is `Msaa::Off` and this texture has a single sample.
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

    // The camera renders HDR, so this is the one that actually runs. The
    // other is kept so that turning HDR off stays a one-line change rather
    // than a format mismatch at pipeline creation.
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

        // Claims the other half of the view's ping-pong: `source` is what the
        // scene was drawn into, `destination` is what the rest of the pipeline
        // will read. Both are held at once, which is why the pass cannot simply
        // read and write one texture.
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
            // No depth attachment: the depth texture is bound for reading here,
            // and a texture cannot be an attachment and a binding in the same
            // pass.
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
