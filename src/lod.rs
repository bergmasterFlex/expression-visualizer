//! Level of detail by opacity, anchored at the scope the caret stands in.
//!
//! A program nested more than two or three deep shows everything at once and
//! at full strength, which is exactly when it stops saying where the work is
//! happening. This grades it: outward, a volume's contents fade off in steps
//! until they are gone; inward, a volume's walls fill in until the sub-graph is
//! a grey box that cannot be looked into.
//!
//! Two numbers describe where a scope stands relative to the caret's, and the
//! whole module is built on them. `out + into` is the number of walls standing
//! between the two scopes; `into` alone is how deep inside the caret's line of
//! sight the scope sits.
//!
//! A Match's own volume is one of those walls. It is no scope — nothing is
//! addressed in it, and an owner path names only the arms — but it is drawn as
//! a volume around them, and a wall on screen that the grading did not count
//! would be a boundary the reader crosses for free. So a path is read with its
//! Matches put back in: every arm stands behind the Match that holds it (see
//! `Lod::walls`), and the Match's volume itself is graded under the path of
//! the scope it stands in with its own id appended.
//!
//! Everything here is read at rebuild time and baked into the materials. A
//! caret move already rebuilds the scene, so there is nothing to follow per
//! frame.

use bevy::prelude::*;

/// Whether the grading is in force. Off means every volume is drawn whole, with
/// no fade of any kind — which is what the `Clipping` checkbox turns back on.
#[derive(Resource)]
pub struct Clipping(pub bool);

impl Default for Clipping {
    fn default() -> Self {
        Self(true)
    }
}

/// What survives of a volume's contents, by the number of walls between it and
/// the volume the caret is in.
///
/// The first two steps are both whole: the caret's own volume and the one just
/// outside it are where the work is, and grading the immediate neighbourhood
/// would only make the thing being edited harder to read. Past the end of the
/// table nothing is left — and nothing left means nothing spawned, labels
/// included.
pub const CONTENT_RAMP: [f32; 5] = [1.0, 1.0, 0.75, 0.5, 0.25];

/// What survives of a volume's own surfaces — floor, back wall, the two Z
/// faces — indexed like `CONTENT_RAMP`.
///
/// Its own table because the same number does not read the same on both. A
/// node is one body; a volume is four blended planes, and from any side the
/// eye looks through two or three of them at once, plus every surface of the
/// volumes around it. Stacked, a step of `0.25` per plane still covers some
/// `1 - (1 - 0.55·0.25)³ ≈ 0.36` of what lies behind — so with the content's
/// ramp, a volume stood out clearly right up to the step it vanished at, while
/// what stood in it was already faint. Steeper here, so the two fade alike.
///
/// The same length as `CONTENT_RAMP`, and that is load-bearing: the step where
/// this reaches nothing is the step where the contents do, and
/// `spawn_volume_surfaces` decides from it whether the volume can still be
/// pointed into.
pub const SURFACE_RAMP: [f32; 5] = [1.0, 1.0, 0.5, 0.25, 0.1];

/// The most a scope standing behind a shell is painted with: whole to the eye,
/// but still blended. An opaque body writes depth, and the depth cue would draw
/// its rim and crease straight through the shell in front of it — crisp lines
/// in a volume the picture is saying cannot quite be seen into.
pub const BEHIND_SHELL: f32 = 0.99;

/// The number of walls at which a volume entered from outside is nothing but
/// its box: the first step past the end of `CONTENT_RAMP`. Counted as
/// `out + into`, the same count the ramp is read at, so the box closes on
/// exactly the step its contents reach nothing — wherever the caret stands,
/// not only on a straight descent from it. Past it there is no point building
/// anything at all, box included — it would stand inside a closed one.
pub const SOLID_DEPTH: usize = CONTENT_RAMP.len();

/// The grey a volume's shell is drawn in, by the number of walls between it
/// and the caret's volume — `out + into`, up to `SOLID_DEPTH` — and neutral on
/// purpose: a tint would read as a type.
///
/// It climbs as the shell does. With one grey for every depth, the shells of a
/// straight descent stacked into one undifferentiated haze, and nothing said
/// where one sub-volume ended and the next began. Lighter the deeper it goes,
/// each level stands off the one around it, and the sealed box at the bottom
/// is the lightest of all — a body that plainly is something, saying only that
/// something is there.
pub const SHELL_GREY: [f32; 6] = [0.30, 0.30, 0.30, 0.45, 0.60, 0.78];

/// How bright a volume's own surfaces stay, by how many walls the caret climbed
/// out to reach it.
///
/// The outward mirror of `SHELL_GREY`: where the volumes inside the caret's
/// lighten, the ones around it darken, so the caret's own volume is always the
/// brightest room in sight. Unlike `CONTENT_RAMP` this starts on the first step
/// out — the contents of the volume just outside are still the work and stay
/// whole, but its floor and walls are only the frame, and a darker frame is
/// what makes the inner room stand off it. Past the end it holds at the last
/// entry; by then the contents are gone anyway.
pub const OUTER_TONE: [f32; 5] = [1.0, 0.6, 0.4, 0.25, 0.15];

/// What a rebuild pass reads to grade one scope against another. Fixed for the
/// whole pass: the caret cannot move inside one.
pub struct Lod {
    /// Owner path of the volume the caret stands in — its scope, ending in a
    /// Match's id where the caret stands in that Match's envelope but in none
    /// of its arms. `None` when the caret is outside every volume — there is
    /// then nothing to measure a distance from, and measuring anyway would be a
    /// fiction.
    caret: Option<Vec<crate::model::node::Id>>,
    enabled: bool,
    /// Every arm's Match, by the arm's Pattern id: the wall a path does not
    /// name but has to cross. See the module docs.
    arms: std::collections::HashMap<crate::model::node::Id, crate::model::node::Id>,
}

impl Lod {
    /// `caret` is `graded_caret_path` in `main`; `enabled` the checkbox;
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

    /// An owner path as the walls it crosses: every arm preceded by the Match
    /// whose volume holds it. A Match's own id, which ends the path of its
    /// volume, is no arm and stays as it is.
    fn walls<'a>(
        &'a self,
        context: &'a [crate::model::node::Id],
    ) -> Vec<&'a crate::model::node::Id> {
        context
            .iter()
            .flat_map(|id| self.arms.get(id).into_iter().chain(std::iter::once(id)))
            .collect()
    }

    /// The Match volume an arm stands in: the arm's path with its last step,
    /// the arm, swapped for the Match that holds it. `None` where the path does
    /// not end in an arm.
    ///
    /// Where a Tunnel's input is graded. That anchor hangs in front of its
    /// branch rather than in it — inside the Match's envelope, one wall short
    /// of the arm — so grading it with the arm would fade an edge from outside
    /// as if it had already crossed both walls.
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

    /// `(out, into)` for a scope: the walls climbed out of the caret's volume to
    /// reach the nearest common ancestor, and the walls descended from there.
    /// `None` when there is nothing to measure against.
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

    /// The factor every mesh, ribbon and label belonging to this scope is
    /// painted with.
    ///
    /// What shows of a scope is `CONTENT_RAMP` at `out + into`, and the two
    /// halves of that count are paid differently. The `out` part is the fade
    /// of the whole ring the scope stands in — the common ancestor's own
    /// grading — and the contents carry it themselves. The `into` part is paid
    /// by the shells in front of them (`shell`), which cover exactly what the
    /// ramp takes off between the ancestor and here. So the contents never
    /// fade further than their ring: they stay at it behind the boxes until
    /// the last box closes, which is the step the ramp reaches nothing.
    ///
    /// Before, the contents took the whole ramp on their own *and* stood
    /// behind the shells, so inward they were gone a step or more before the
    /// box that was meant to replace them had closed.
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

    /// The factor this scope's own floor and walls are painted with — the
    /// volume's counterpart of `content`, from `SURFACE_RAMP`.
    pub fn surface(&self, context: &[crate::model::node::Id]) -> f32 {
        match self.split(context) {
            Some((out, into)) => SURFACE_RAMP.get(out + into).copied().unwrap_or(0.0),
            None => 1.0,
        }
    }

    /// The alpha of the box drawn around this scope. `0.0` for the caret's own
    /// volume and the one just inside it, `1.0` where the box is all that is
    /// left of it.
    ///
    /// Each box covers only its own share of the ramp. The boxes around it
    /// already took the ramp from the ring down to the step before, so this
    /// one takes what is lost between that step and its own, of what they let
    /// through: `1 - R[n] / R[n-1]` at `n = out + into`. With
    /// `[1, 1, .75, .5, .25]` that is `0`, `.25`, `.33`, `.5`, and `1` once the
    /// ramp runs out — the step the contents reach nothing. Stacked, the boxes
    /// in front of a scope cover exactly `1 - R[n] / R[out]`, which is all the
    /// contents (`content`) leave to them.
    ///
    /// And the box belongs to its ring like everything else there, so it fades
    /// with it: a closed box in a ring that is three-quarters gone is a
    /// quarter-strength box, not an opaque one standing in a haze.
    pub fn shell(&self, context: &[crate::model::node::Id]) -> f32 {
        self.split(context)
            .map_or(0.0, |(out, into)| shell_step(out, into) * shown(out))
    }

    /// The colour of the box drawn around this scope, alpha included.
    /// `SHELL_GREY` at its depth; off the grading the shell is not drawn at
    /// all, and the shallowest grey stands in.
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

    /// The factor a scope's floor and walls are darkened by, from `OUTER_TONE`
    /// at the walls climbed out to reach it. `1.0` off the grading.
    pub fn tone(&self, context: &[crate::model::node::Id]) -> f32 {
        match self.split(context) {
            Some((out, _)) => OUTER_TONE
                .get(out)
                .copied()
                .unwrap_or(OUTER_TONE[OUTER_TONE.len() - 1]),
            None => 1.0,
        }
    }

    /// True when the box around this scope is closed. Nothing inside it is
    /// built — not because it would be invisible, but because a closed box is
    /// the statement, and a label floating over it would contradict it.
    ///
    /// Asked of the walls, not of the alpha: in a ring that has faded, a
    /// closed box is a faint one (`shell`), and still closed.
    pub fn sealed(&self, context: &[crate::model::node::Id]) -> bool {
        self.split(context)
            .is_some_and(|(out, into)| into > 0 && out + into == SOLID_DEPTH)
    }

    /// True when the scope is not reached at all: neither its contents nor its
    /// own box are built, and neither is anything below it.
    ///
    /// That is everything inside a box that is already closed — there is
    /// nothing to see and nothing to draw, and it is the bound on how deep the
    /// walk goes at all. A scope entered from outside always gets its box on
    /// the step its contents reach nothing (`sealed`), so nothing inward is
    /// ever simply gone without one standing in for it.
    ///
    /// The caret's own ancestors are exempt — `into == 0` is the line the caret
    /// hangs from, and dropping one would drop the caret with it. Their contents
    /// still go by `content`, which may well be nothing.
    pub fn dropped(&self, context: &[crate::model::node::Id]) -> bool {
        self.split(context)
            .is_some_and(|(out, into)| into > 0 && out + into > SOLID_DEPTH)
    }

    /// True when nothing of this scope's own contents is drawn — dropped,
    /// sealed, or faded to nothing.
    pub fn hidden(&self, context: &[crate::model::node::Id]) -> bool {
        self.dropped(context) || self.sealed(context) || self.content(context) <= 0.0
    }
}

/// `CONTENT_RAMP` at `walls`, and nothing past its end.
fn shown(walls: usize) -> f32 {
    CONTENT_RAMP.get(walls).copied().unwrap_or(0.0)
}

/// The share of what still shows that one box covers — see `Lod::shell`.
/// Nothing for the caret's own line (`into == 0`), which no box stands on;
/// everything inside a box already closed.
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

/// The same material seen through `opacity` more of the picture.
///
/// Opaque up to the moment it is not: a body at full strength keeps the alpha
/// mode it was built with, so it still writes depth and the depth cue still
/// sees it. Only a graded one is pushed into the blended path, and only those
/// spend an OIT slot.
///
/// Back faces are culled once it blends, whatever the material asked for. An
/// anchor's segment is a cuboid flat in X drawn double-sided, so it is two
/// faces lying exactly on top of each other: opaque, the second is simply
/// hidden by the first, but blended, both reach the OIT buffer and the segment
/// is laid over itself — `0.5` reads as `0.75`, and the anchor stands out
/// brighter than the single-surfaced ribbons running into it at the very same
/// grading. Culled, one face survives from either side, and a closed body
/// shows its near side only, the way it does when it is opaque.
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

/// The same colour at `opacity` of its own alpha — what a label's text colour
/// is faded through.
pub fn faded_color(color: Color, opacity: f32) -> Color {
    color.with_alpha(color.alpha() * opacity)
}
