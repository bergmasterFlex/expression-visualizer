//! Level of detail by opacity, anchored at the scope the caret stands in.
//!
//! A scope is graded by `(out, into)`: walls climbed out of the caret's volume to the common
//! ancestor, and walls descended from there. A Match's volume counts as a wall around its arms.

use bevy::prelude::*;

/// Whether the grading is in force (the `Clipping` checkbox).
#[derive(Resource)]
pub struct Clipping(pub bool);

impl Default for Clipping {
    fn default() -> Self {
        Self(true)
    }
}

/// Content opacity by `out + into`; past the end nothing is spawned.
pub const CONTENT_RAMP: [f32; 5] = [1.0, 1.0, 0.75, 0.5, 0.25];

/// Opacity of a volume's own surfaces, indexed like `CONTENT_RAMP` (must have the same length).
pub const SURFACE_RAMP: [f32; 5] = [1.0, 1.0, 0.5, 0.25, 0.1];

/// Highest opacity behind a shell; kept below 1 so the body stays blended and writes no depth.
pub const BEHIND_SHELL: f32 = 0.99;

/// `out + into` at which a volume entered from outside is only its closed box.
pub const SOLID_DEPTH: usize = CONTENT_RAMP.len();

/// Shell grey by `out + into`, up to `SOLID_DEPTH`; neutral so it does not read as a type.
pub const SHELL_GREY: [f32; 6] = [0.30, 0.30, 0.30, 0.45, 0.60, 0.78];

/// Brightness of a volume's surfaces by `out`; holds at the last entry past the end.
pub const OUTER_TONE: [f32; 5] = [1.0, 0.6, 0.4, 0.25, 0.15];

/// Grading context for one rebuild pass.
pub struct Lod {
    /// Owner path of the caret's volume (may end in a Match id); `None` outside every volume.
    caret: Option<Vec<crate::model::node::Id>>,
    enabled: bool,
    /// Each arm's Match, keyed by the arm's Pattern id.
    arms: std::collections::HashMap<crate::model::node::Id, crate::model::node::Id>,
}

impl Lod {
    /// `arms` is `LayoutGraph::arm_matches` of the root graph.
    pub fn new(
        caret: Option<Vec<crate::model::node::Id>>,
        enabled: bool,
        arms: std::collections::HashMap<crate::model::node::Id, crate::model::node::Id>,
    ) -> Self {
        Self {
            caret,
            enabled,
            arms,
        }
    }

    /// An owner path with every arm preceded by the Match that holds it.
    fn walls<'a>(
        &'a self,
        context: &'a [crate::model::node::Id],
    ) -> Vec<&'a crate::model::node::Id> {
        context
            .iter()
            .flat_map(|id| self.arms.get(id).into_iter().chain(std::iter::once(id)))
            .collect()
    }

    /// The arm's path with the arm swapped for its Match; `None` if the path does not end in an
    /// arm. Used to grade a Tunnel input, which hangs in the envelope rather than the arm.
    pub fn envelope_of(
        &self,
        context: &[crate::model::node::Id],
    ) -> Option<Vec<crate::model::node::Id>> {
        let (arm, rest) = context.split_last()?;
        let match_id = self.arms.get(arm)?;
        Some(
            rest.iter()
                .cloned()
                .chain(std::iter::once(match_id.clone()))
                .collect(),
        )
    }

    /// `(out, into)` for a scope; `None` when grading is off or there is no caret volume.
    fn split(&self, context: &[crate::model::node::Id]) -> Option<(usize, usize)> {
        if !self.enabled {
            return None;
        }
        let caret = self.walls(self.caret.as_ref()?);
        let context = self.walls(context);
        let common = context
            .iter()
            .zip(&caret)
            .take_while(|(x, y)| x == y)
            .count();
        Some((caret.len() - common, context.len() - common))
    }

    /// Opacity for every mesh, ribbon and label of this scope.
    ///
    /// Contents carry only their ring's fade (`out`); the `into` part is covered by `shell`.
    pub fn content(&self, context: &[crate::model::node::Id]) -> f32 {
        match self.split(context) {
            Some((out, into)) => {
                let ring = shown(out);
                let here = shown(out + into);
                if here <= 0.0 {
                    0.0
                } else if here < ring {
                    ring.min(BEHIND_SHELL)
                } else {
                    ring
                }
            }
            None => 1.0,
        }
    }

    /// Opacity of this scope's floor and walls, from `SURFACE_RAMP`.
    pub fn surface(&self, context: &[crate::model::node::Id]) -> f32 {
        match self.split(context) {
            Some((out, into)) => SURFACE_RAMP.get(out + into).copied().unwrap_or(0.0),
            None => 1.0,
        }
    }

    /// Alpha of the box around this scope: `1 - R[n] / R[n-1]` at `n = out + into`, times the
    /// ring's fade.
    pub fn shell(&self, context: &[crate::model::node::Id]) -> f32 {
        self.split(context)
            .map_or(0.0, |(out, into)| shell_step(out, into) * shown(out))
    }

    /// Shell colour from `SHELL_GREY`, alpha from `shell`.
    pub fn shell_color(&self, context: &[crate::model::node::Id]) -> Srgba {
        let grey = match self.split(context) {
            Some((out, into)) => SHELL_GREY
                .get(out + into)
                .copied()
                .unwrap_or(SHELL_GREY[SOLID_DEPTH]),
            None => SHELL_GREY[0],
        };
        Srgba::new(grey, grey, grey, self.shell(context))
    }

    /// Darkening of floor and walls from `OUTER_TONE`; `1.0` when grading is off.
    pub fn tone(&self, context: &[crate::model::node::Id]) -> f32 {
        match self.split(context) {
            Some((out, _)) => OUTER_TONE
                .get(out)
                .copied()
                .unwrap_or(OUTER_TONE[OUTER_TONE.len() - 1]),
            None => 1.0,
        }
    }

    /// True when the box around this scope is closed; nothing inside it is built.
    pub fn sealed(&self, context: &[crate::model::node::Id]) -> bool {
        self.split(context)
            .is_some_and(|(out, into)| into > 0 && out + into == SOLID_DEPTH)
    }

    /// True when neither the scope nor its box is built; the caret's ancestors are never dropped.
    pub fn dropped(&self, context: &[crate::model::node::Id]) -> bool {
        self.split(context)
            .is_some_and(|(out, into)| into > 0 && out + into > SOLID_DEPTH)
    }

    /// True when this scope's contents are not drawn at all.
    pub fn hidden(&self, context: &[crate::model::node::Id]) -> bool {
        self.dropped(context) || self.sealed(context) || self.content(context) <= 0.0
    }
}

fn shown(walls: usize) -> f32 {
    CONTENT_RAMP.get(walls).copied().unwrap_or(0.0)
}

/// Share of what still shows that one box covers; 0 on the caret's own line.
fn shell_step(out: usize, into: usize) -> f32 {
    if into == 0 {
        return 0.0;
    }
    let walls = out + into;
    let before = shown(walls - 1);
    if before <= 0.0 {
        1.0
    } else {
        1.0 - shown(walls) / before
    }
}

/// `material` at `opacity`; blended and back-face culled only when actually graded.
pub fn faded(material: StandardMaterial, opacity: f32) -> StandardMaterial {
    if opacity >= 1.0 {
        return material;
    }
    let mut material = material;
    let alpha = material.base_color.alpha() * opacity;
    material.base_color = material.base_color.with_alpha(alpha);
    material.alpha_mode = AlphaMode::Blend;
    material.cull_mode = Some(bevy::render::render_resource::Face::Back);
    material
}

pub fn faded_color(color: Color, opacity: f32) -> Color {
    color.with_alpha(color.alpha() * opacity)
}
