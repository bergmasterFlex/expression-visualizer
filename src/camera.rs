//! Orbit camera: bound mode (follows the caret, fixed orientation) or free mode
//! (orbit, pan and zoom by hand), each drawn in one of three projections.

use bevy::input::mouse::{MouseMotion, MouseScrollUnit, MouseWheel};
use bevy::prelude::*;

/// Who steers the camera; the picture is chosen by [`ViewProjection`].
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum CameraMode {
    /// Follows the caret; the mouse cannot move it.
    #[default]
    Bound,
    /// Orbit, pan and zoom by hand; the graph is read-only.
    Free,
}

/// Which picture is drawn. `Perspective` also turns the camera, to `oblique_view_angles`.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum ViewProjection {
    /// Oblique, with a little convergence eased in.
    #[default]
    Default,
    /// Oblique and parallel.
    Orthographic,
    /// Real perspective, unsheared, from the angle the shear implies.
    Perspective,
}

#[derive(Resource)]
pub struct OrbitCamera {
    /// Horizontal angle (radians).
    pub theta: f32,
    /// Vertical angle (radians, 0 = top, PI = bottom).
    pub phi: f32,
    /// Distance from target. In the bound mode the scale zooms, not this.
    pub radius: f32,
    pub target: Vec3,
    pub mode: CameraMode,
    /// The user's scale setting: resizing the window changes how much is visible, never how large.
    pub cell_pixels: f32,
    /// Projection blend: 0 is the oblique picture, 1 the `Perspective` one.
    pub blend: f32,
    pub view: ViewProjection,
    /// Bound picture between parallel (0) and converging (1).
    pub semi_blend: f32,
    /// Free camera's field of view, fixed at handover so the caret's plane keeps its size.
    pub free_fov: f32,
    /// Framing between bound (0) and free (1); also fades out the oblique shear.
    pub free_blend: f32,
}

impl Default for OrbitCamera {
    fn default() -> Self {
        Self {
            theta: RESET_THETA,
            phi: RESET_PHI,
            radius: RESET_RADIUS,
            target: Vec3::new(0.0, 0.0, 0.0),
            mode: CameraMode::Bound,
            cell_pixels: DEFAULT_CELL_PIXELS,
            blend: 0.0,
            view: ViewProjection::Default,
            semi_blend: 1.0,
            free_fov: FREE_FOV,
            free_blend: 0.0,
        }
    }
}

#[derive(Component)]
pub struct OrbitCameraTag;

/// Duration of a camera transition, in seconds.
pub const CAMERA_TWEEN_DURATION: f32 = 0.4;

/// Bound orientation: layout +Z runs exactly left to right, +Y exactly downward.
/// The oblique look comes from the projection's shear, not from turning the camera.
pub const RESET_THETA: f32 = std::f32::consts::FRAC_PI_2;
pub const RESET_PHI: f32 = std::f32::consts::FRAC_PI_2;
pub const RESET_RADIUS: f32 = 20.0;

/// Default and range of the scale setting, in pixels per cell.
pub const DEFAULT_CELL_PIXELS: f32 = 40.0;
/// Below this the grid's fade edge (34 cells out) would show as a hard disc.
const MIN_CELL_PIXELS: f32 = 20.0;
const MAX_CELL_PIXELS: f32 = 160.0;

/// Reach of the view box either side of the caret's plane; the near side may go negative.
const VIEW_HALF_DEPTH: f32 = 200.0;

/// Placeholder field of view; every user derives the real one within a frame.
const FREE_FOV: f32 = std::f32::consts::FRAC_PI_4;

/// Bound standoff as a multiple of the visible world height (~13° FOV); sets the convergence.
const SEMI_ORTHO_DEPTH_RATIO: f32 = 4.5;

#[derive(Clone, Copy, Default)]
struct OrbitState {
    theta: f32,
    phi: f32,
    radius: f32,
    target: Vec3,
}

impl OrbitState {
    fn snapshot(orbit: &OrbitCamera) -> Self {
        Self {
            theta: orbit.theta,
            phi: orbit.phi,
            radius: orbit.radius,
            target: orbit.target,
        }
    }
}

/// Sigmoidal transition for the orbit camera; active while `from` is `Some`.
#[derive(Resource, Default)]
pub struct CameraTween {
    from: Option<OrbitState>,
    to: OrbitState,
    elapsed: f32,
}

impl CameraTween {
    /// Follow the caret to `world_target`, keeping orientation and scale.
    pub fn focus_on(&mut self, orbit: &OrbitCamera, world_target: Vec3) {
        self.from = Some(OrbitState::snapshot(orbit));
        self.to = OrbitState {
            theta: orbit.theta,
            phi: orbit.phi,
            radius: orbit.radius,
            target: world_target,
        };
        self.elapsed = 0.0;
    }

    pub fn turn_to(
        &mut self,
        orbit: &OrbitCamera,
        theta: f32,
        phi: f32,
        radius: f32,
        target: Vec3,
    ) {
        self.from = Some(OrbitState::snapshot(orbit));
        self.to = OrbitState {
            theta,
            phi,
            radius,
            target,
        };
        self.elapsed = 0.0;
    }

    pub fn cancel(&mut self) {
        self.from = None;
    }
}

pub struct OrbitCameraPlugin;

impl Plugin for OrbitCameraPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<OrbitCamera>()
            .init_resource::<CameraTween>()
            .add_systems(
                Update,
                (
                    orbit_input,
                    camera_tween_apply,
                    sync_bound_radius,
                    orbit_apply,
                    apply_projection,
                )
                    .chain(),
            );
    }
}

/// Mouse camera control: always in the free mode; in the bound mode only Ctrl + scroll zooms.
#[allow(clippy::too_many_arguments)]
fn orbit_input(
    mouse_buttons: Res<ButtonInput<MouseButton>>,
    keys: Res<ButtonInput<KeyCode>>,
    mut motion_events: MessageReader<MouseMotion>,
    mut scroll_events: MessageReader<MouseWheel>,
    mut orbit: ResMut<OrbitCamera>,
    mut tween: ResMut<CameraTween>,
    draft: Res<crate::DraftState>,
    windows: Query<&Window>,
) {
    let ctrl = keys.pressed(KeyCode::ControlLeft) || keys.pressed(KeyCode::ControlRight);

    // Always drain the queues so stale deltas don't accumulate.
    let mut total_motion = Vec2::ZERO;
    for ev in motion_events.read() {
        total_motion += ev.delta;
    }

    let mut scroll_delta = 0.0;
    for ev in scroll_events.read() {
        scroll_delta += match ev.unit {
            MouseScrollUnit::Line => ev.y * 1.2,
            MouseScrollUnit::Pixel => ev.y * 0.01,
        };
    }

    let free = orbit.mode == CameraMode::Free;
    if !free && !ctrl {
        return;
    }

    // Dragging cancels a running transition; zooming does not.
    let has_drag =
        mouse_buttons.pressed(MouseButton::Left) || mouse_buttons.pressed(MouseButton::Right);
    if free && has_drag && total_motion != Vec2::ZERO {
        tween.cancel();
    }

    // Left drag → orbit
    if free
        && mouse_buttons.pressed(MouseButton::Left)
        && total_motion != Vec2::ZERO
        && !draft.pointer_active()
    {
        orbit.theta -= total_motion.x * 0.007;
        orbit.phi = (orbit.phi - total_motion.y * 0.007).clamp(0.15, std::f32::consts::PI - 0.15);
    }

    // Right drag → pan
    if free && mouse_buttons.pressed(MouseButton::Right) && total_motion != Vec2::ZERO {
        let theta = orbit.theta;
        let right = Vec3::new(theta.cos(), 0.0, -theta.sin());
        let up = Vec3::Y;
        orbit.target -= right * total_motion.x * 0.01;
        orbit.target += up * total_motion.y * 0.01;
    }

    // Scroll → zoom: the scale setting when bound, the distance when free.
    if scroll_delta != 0.0 {
        if free {
            orbit.radius = (orbit.radius * 1.1_f32.powf(-scroll_delta))
                .clamp(crate::render::CELL * 0.7, 10_000.0);
        } else {
            // Multiplicative, so a step feels the same at every zoom.
            orbit.cell_pixels = (orbit.cell_pixels * 1.1_f32.powf(scroll_delta))
                .clamp(MIN_CELL_PIXELS, MAX_CELL_PIXELS);
            // The bound perspective is sized by `free_fov`, so carry the scale into it.
            if orbit.view == ViewProjection::Perspective {
                if let Ok(window) = windows.single() {
                    orbit.free_fov = matched_fov(orbit.cell_pixels, orbit.radius, window.height());
                }
            }
        }
    }
}

fn smoothstep(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn camera_tween_apply(
    time: Res<Time>,
    mut tween: ResMut<CameraTween>,
    mut orbit: ResMut<OrbitCamera>,
) {
    // Projection blends follow the view on the same clock as the framing.
    let blend_target = match orbit.view {
        ViewProjection::Perspective => 1.0,
        ViewProjection::Default | ViewProjection::Orthographic => 0.0,
    };
    let step = time.delta_secs() / CAMERA_TWEEN_DURATION;
    if orbit.blend != blend_target {
        orbit.blend = if blend_target > orbit.blend {
            (orbit.blend + step).min(blend_target)
        } else {
            (orbit.blend - step).max(blend_target)
        };
    }
    let semi_target = match orbit.view {
        ViewProjection::Default => 1.0,
        ViewProjection::Orthographic => 0.0,
        // Held still so the way back fades out of what was on screen.
        ViewProjection::Perspective => orbit.semi_blend,
    };
    if orbit.semi_blend != semi_target {
        orbit.semi_blend = if semi_target > orbit.semi_blend {
            (orbit.semi_blend + step).min(semi_target)
        } else {
            (orbit.semi_blend - step).max(semi_target)
        };
    }
    // The framing follows who steers; the shear fades as the tween turns the camera.
    let free_target = match orbit.mode {
        CameraMode::Free => 1.0,
        CameraMode::Bound => 0.0,
    };
    if orbit.free_blend != free_target {
        orbit.free_blend = if free_target > orbit.free_blend {
            (orbit.free_blend + step).min(free_target)
        } else {
            (orbit.free_blend - step).max(free_target)
        };
    }

    let Some(from) = tween.from else {
        return;
    };
    tween.elapsed += time.delta_secs();
    let t = (tween.elapsed / CAMERA_TWEEN_DURATION).clamp(0.0, 1.0);
    let e = smoothstep(t);

    orbit.theta = lerp(from.theta, tween.to.theta, e);
    orbit.phi = lerp(from.phi, tween.to.phi, e);
    orbit.radius = lerp(from.radius, tween.to.radius, e);
    orbit.target = from.target.lerp(tween.to.target, e);

    if t >= 1.0 {
        tween.from = None;
    }
}

fn orbit_apply(orbit: Res<OrbitCamera>, mut query: Query<&mut Transform, With<OrbitCameraTag>>) {
    for mut transform in query.iter_mut() {
        let x = orbit.target.x + orbit.radius * orbit.phi.sin() * orbit.theta.sin();
        let y = orbit.target.y + orbit.radius * orbit.phi.cos();
        let z = orbit.target.z + orbit.radius * orbit.phi.sin() * orbit.theta.cos();

        transform.translation = Vec3::new(x, y, z);
        transform.look_at(orbit.target, Vec3::Y);
    }
}

/// Screen direction (+y up) and length per world unit of the depth axis.
/// Down-left, so the view reads as from above and from the Input side.
const DEPTH_ANGLE: f32 = std::f32::consts::PI * 295.0 / 180.0;
const DEPTH_FORESHORTENING: f32 = 0.7;

fn depth_shear() -> Vec2 {
    Vec2::new(
        DEPTH_FORESHORTENING * DEPTH_ANGLE.cos(),
        DEPTH_FORESHORTENING * DEPTH_ANGLE.sin(),
    )
}

/// Shear depth slices relative to the caret's plane, `v'x = vx + dx·(vz + d)`, keeping the caret centred.
fn shear_matrix(depth: Vec2, focal_distance: f32) -> Mat4 {
    Mat4::from_cols(
        Vec4::X,
        Vec4::Y,
        Vec4::new(depth.x, depth.y, 1.0, 0.0),
        Vec4::new(depth.x * focal_distance, depth.y * focal_distance, 0.0, 1.0),
    )
}

/// The visible volume is the projection box pulled back through the shear.
fn unshear_corners(
    corners: [bevy::math::Vec3A; 8],
    depth: Vec2,
    focal_distance: f32,
) -> [bevy::math::Vec3A; 8] {
    corners.map(|corner| {
        let along = corner.z + focal_distance;
        bevy::math::Vec3A::new(
            corner.x - depth.x * along,
            corner.y - depth.y * along,
            corner.z,
        )
    })
}

/// Bound parallel projection: orthographic plus a depth shear, so Y stays vertical,
/// Z horizontal, and X is drawn at an angle.
#[derive(Debug, Clone)]
pub struct ObliqueOrthographic {
    pub ortho: OrthographicProjection,
    pub framing: Framing,
    /// Distance to the plane the caret is on.
    pub focal_distance: f32,
}

impl bevy::camera::CameraProjection for ObliqueOrthographic {
    fn get_clip_from_view(&self) -> Mat4 {
        self.ortho.get_clip_from_view() * shear_matrix(self.framing.depth(), self.focal_distance)
    }

    fn get_clip_from_view_for_sub(&self, sub_view: &bevy::camera::SubCameraView) -> Mat4 {
        self.ortho.get_clip_from_view_for_sub(sub_view)
            * shear_matrix(self.framing.depth(), self.focal_distance)
    }

    fn update(&mut self, width: f32, height: f32) {
        // World units per pixel; under the bound framing exactly `1 / cell_pixels`.
        self.ortho.scale = self.framing.world_height(height, self.focal_distance) / height;
        self.ortho.update(width, height);
    }

    fn far(&self) -> f32 {
        self.ortho.far()
    }

    fn get_frustum_corners(&self, z_near: f32, z_far: f32) -> [bevy::math::Vec3A; 8] {
        unshear_corners(
            self.ortho.get_frustum_corners(z_near, z_far),
            self.framing.depth(),
            self.focal_distance,
        )
    }
}

/// The same sheared picture over a shallow perspective. The FOV is derived from the
/// framing, so cells on the caret's plane keep their size.
#[derive(Debug, Clone)]
pub struct ObliquePerspective {
    pub perspective: PerspectiveProjection,
    pub framing: Framing,
    pub focal_distance: f32,
}

impl bevy::camera::CameraProjection for ObliquePerspective {
    fn get_clip_from_view(&self) -> Mat4 {
        self.perspective.get_clip_from_view()
            * shear_matrix(self.framing.depth(), self.focal_distance)
    }

    fn get_clip_from_view_for_sub(&self, sub_view: &bevy::camera::SubCameraView) -> Mat4 {
        self.perspective.get_clip_from_view_for_sub(sub_view)
            * shear_matrix(self.framing.depth(), self.focal_distance)
    }

    fn update(&mut self, width: f32, height: f32) {
        self.perspective.aspect_ratio = width / height;
        let visible_world_height = self.framing.world_height(height, self.focal_distance);
        self.perspective.fov = 2.0 * (visible_world_height * 0.5 / self.focal_distance).atan();
    }

    fn far(&self) -> f32 {
        self.perspective.far()
    }

    fn get_frustum_corners(&self, z_near: f32, z_far: f32) -> [bevy::math::Vec3A; 8] {
        unshear_corners(
            self.perspective.get_frustum_corners(z_near, z_far),
            self.framing.depth(),
            self.focal_distance,
        )
    }
}

/// Size of the caret's plane and amount of shear, between bound (`free = 0`) and free (`free = 1`).
#[derive(Debug, Clone, Copy)]
pub struct Framing {
    /// Pixels per cell (bound).
    pub cell_pixels: f32,
    /// Field of view, fixed at handover (free).
    pub free_fov: f32,
    pub free: f32,
}

impl Framing {
    pub fn bound(cell_pixels: f32) -> Self {
        Self {
            cell_pixels,
            free_fov: FREE_FOV,
            free: 0.0,
        }
    }

    /// World height shown at the caret's plane; mixed as heights so both projections agree.
    fn world_height(&self, viewport_height: f32, focal_distance: f32) -> f32 {
        let bound = viewport_height / self.cell_pixels;
        let free = 2.0 * focal_distance * (self.free_fov * 0.5).tan();
        lerp(bound, free, self.free)
    }

    /// The shear actually drawn: full when bound, none when free.
    fn depth(&self) -> Vec2 {
        depth_shear() * (1.0 - self.free)
    }
}

/// FOV that shows `cell_pixels`-sized cells at the caret's plane from `focal_distance` away.
pub fn matched_fov(cell_pixels: f32, focal_distance: f32, viewport_height: f32) -> f32 {
    let visible_world = viewport_height / cell_pixels;
    2.0 * (visible_world * 0.5 / focal_distance).atan()
}

/// Transition between two projections by mixing their clip matrices; only used for `0 < t < 1`.
#[derive(Debug, Clone)]
pub struct BlendedProjection {
    pub from: Projection,
    pub to: Projection,
    pub t: f32,
    /// Distance to the caret's plane, used by `matched_scale`.
    pub focal_distance: f32,
}

fn lerp_mat4(a: Mat4, b: Mat4, t: f32) -> Mat4 {
    Mat4::from_cols(
        a.x_axis.lerp(b.x_axis, t),
        a.y_axis.lerp(b.y_axis, t),
        a.z_axis.lerp(b.z_axis, t),
        a.w_axis.lerp(b.w_axis, t),
    )
}

/// Rescale a parallel clip matrix so its `w` matches the perspective one's, making the
/// entry-wise mix progress evenly; the picture itself is unchanged.
fn matched_scale(matrix: Mat4, focal_distance: f32) -> Mat4 {
    if matrix.w_axis.w == 0.0 {
        matrix
    } else {
        matrix * (focal_distance / matrix.w_axis.w)
    }
}

impl bevy::camera::CameraProjection for BlendedProjection {
    fn get_clip_from_view(&self) -> Mat4 {
        lerp_mat4(
            matched_scale(self.from.get_clip_from_view(), self.focal_distance),
            matched_scale(self.to.get_clip_from_view(), self.focal_distance),
            self.t,
        )
    }

    fn get_clip_from_view_for_sub(&self, sub_view: &bevy::camera::SubCameraView) -> Mat4 {
        lerp_mat4(
            matched_scale(
                self.from.get_clip_from_view_for_sub(sub_view),
                self.focal_distance,
            ),
            matched_scale(
                self.to.get_clip_from_view_for_sub(sub_view),
                self.focal_distance,
            ),
            self.t,
        )
    }

    fn update(&mut self, width: f32, height: f32) {
        self.from.update(width, height);
        self.to.update(width, height);
    }

    fn far(&self) -> f32 {
        self.from.far().max(self.to.far())
    }

    fn get_frustum_corners(&self, z_near: f32, z_far: f32) -> [bevy::math::Vec3A; 8] {
        // Culling only needs to be generous: take the further-reaching end per corner.
        let from = self.from.get_frustum_corners(z_near, z_far);
        let to = self.to.get_frustum_corners(z_near, z_far);
        std::array::from_fn(|i| from[i].abs().max(to[i].abs()) * from[i].signum())
    }
}

/// Projection of the oblique views; `semi` blends parallel (0) to shallow perspective (1).
pub fn oblique_projection(framing: Framing, focal_distance: f32, semi: f32) -> Projection {
    let parallel = || {
        Projection::custom(ObliqueOrthographic {
            ortho: OrthographicProjection {
                // Placeholder; `update` derives the real scale from the framing.
                scale: 1.0 / framing.cell_pixels,
                near: focal_distance - VIEW_HALF_DEPTH,
                far: focal_distance + VIEW_HALF_DEPTH,
                ..OrthographicProjection::default_3d()
            },
            framing,
            focal_distance,
        })
    };
    let converging = || {
        Projection::custom(ObliquePerspective {
            perspective: PerspectiveProjection {
                // Placeholder; `update` derives the FOV from the viewport.
                fov: FREE_FOV,
                near: (focal_distance - VIEW_HALF_DEPTH).max(focal_distance * 0.01),
                far: focal_distance + VIEW_HALF_DEPTH,
                ..default()
            },
            framing,
            focal_distance,
        })
    };
    if semi <= 0.0 {
        parallel()
    } else if semi >= 1.0 {
        converging()
    } else {
        Projection::custom(BlendedProjection {
            from: parallel(),
            to: converging(),
            t: semi,
            focal_distance,
        })
    }
}

/// The `Perspective` view's projection; the far plane follows the standoff.
pub fn free_projection(fov: f32, focal_distance: f32) -> Projection {
    Projection::Perspective(PerspectiveProjection {
        fov,
        far: focal_distance + VIEW_HALF_DEPTH,
        ..default()
    })
}

/// Bound-camera orbit angles for a view; `Perspective` stands where the shear implies.
pub fn view_angles(view: ViewProjection) -> (f32, f32) {
    match view {
        ViewProjection::Default | ViewProjection::Orthographic => (RESET_THETA, RESET_PHI),
        ViewProjection::Perspective => oblique_view_angles(),
    }
}

/// Orbit angles along which the oblique projection's rays travel.
/// View basis: right = world −Z, up = world +Y, back = world +X.
pub fn oblique_view_angles() -> (f32, f32) {
    let depth = depth_shear();
    let toward_camera = Vec3::new(1.0, -depth.y, depth.x).normalize();
    let phi = toward_camera.y.acos();
    let theta = toward_camera.x.atan2(toward_camera.z);
    (theta, phi)
}

/// Bound standoff; the same for parallel and converging, so blending is a pure fade.
pub fn bound_radius(orbit: &OrbitCamera, window_height: f32) -> f32 {
    SEMI_ORTHO_DEPTH_RATIO * window_height / orbit.cell_pixels
}

/// Set the bound standoff directly, untweened: it never changes the caret plane's size.
fn sync_bound_radius(mut orbit: ResMut<OrbitCamera>, windows: Query<&Window>) {
    // Wait until mode transitions finish; until then the tween owns the distance.
    if orbit.mode != CameraMode::Bound || orbit.blend > 0.0 || orbit.free_blend > 0.0 {
        return;
    }
    let Ok(window) = windows.single() else {
        return;
    };
    let wanted = bound_radius(&orbit, window.height());
    if orbit.radius != wanted {
        orbit.radius = wanted;
    }
}

fn apply_projection(
    orbit: Res<OrbitCamera>,
    mut query: Query<&mut Projection, With<OrbitCameraTag>>,
) {
    // Only rebuild on change; a projection marked changed every frame is rebuilt every frame.
    if !orbit.is_changed() {
        return;
    }
    let blend = smoothstep(orbit.blend);
    let semi = smoothstep(orbit.semi_blend);
    let framing = Framing {
        cell_pixels: orbit.cell_pixels,
        free_fov: orbit.free_fov,
        free: smoothstep(orbit.free_blend),
    };
    for mut projection in query.iter_mut() {
        *projection = if blend <= 0.0 {
            oblique_projection(framing, orbit.radius, semi)
        } else if blend >= 1.0 {
            free_projection(orbit.free_fov, orbit.radius)
        } else {
            Projection::custom(BlendedProjection {
                from: oblique_projection(framing, orbit.radius, semi),
                to: free_projection(orbit.free_fov, orbit.radius),
                t: blend,
                focal_distance: orbit.radius,
            })
        };
    }
}
