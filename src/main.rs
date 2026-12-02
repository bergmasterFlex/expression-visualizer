mod camera;
mod common;
mod depth_cue;
mod edge;
mod eval;
mod example;
mod grid;
mod guide;
mod infer;
mod keymap;
mod layout;
mod lint;
mod lod;
mod mesh;
mod model;
mod render;

use bevy::core_pipeline::oit::OrderIndependentTransparencySettings;
use bevy::diagnostic::{DiagnosticsStore, FrameTimeDiagnosticsPlugin};
use bevy::{
    input::keyboard::KeyboardInput,
    input::mouse::{MouseMotion, MouseWheel},
    prelude::*,
};

// ── Resources ───────────────────────────────────────────────

#[derive(Resource)]
struct GraphState {
    /// Root LayoutGraph. Contains exactly one Root node; the user-visible
    /// scene lives in `layout_graph.sub_layouts[root_id]`. Reads/writes go
    /// through `root_graph()` / `root_graph_mut()`.
    layout_graph: layout::LayoutGraph,
    root_id: model::node::Id,
    /// Shared id domains for the whole LayoutGraph tree. Threaded through every
    /// `plus_*` builder so node and anchor ids stay globally unique across the
    /// root, the program sub-layout, and all pattern sub-layouts.
    node_id_domain: common::IdDomain<model::node::Id>,
    anchor_id_domain: common::IdDomain<model::anchor::Id>,
    function_declarations: std::collections::HashMap<
        model::function_declaration::FunctionDeclarationId,
        model::function_declaration::FunctionDeclaration,
    >,
}

impl GraphState {
    fn root_graph(&self) -> &layout::LayoutGraph {
        self.layout_graph.sub_layouts.get(&self.root_id).unwrap()
    }

    fn root_graph_mut(&mut self) -> &mut layout::LayoutGraph {
        self.layout_graph
            .sub_layouts
            .get_mut(&self.root_id)
            .unwrap()
    }

    /// Recompute every node's cell shape from the current types and wiring,
    /// then re-settle the layout.
    ///
    /// Shapes decide footprints and footprints decide displacement, so the two
    /// always run in this order. Anchor heights depend on edges as well as on
    /// declared types — a constraint-less input takes the height of whatever is
    /// wired into it — which is why connecting, disconnecting and deleting all
    /// have to come through here, not just moving and adding.
    ///
    /// `widening` says what the settle may do at the volume's far face, and
    /// every caller has to answer it. See `layout::Widening`; the two wrappers
    /// below are the two answers.
    ///
    /// `keep_flow` says whether the settle pushes consumers back behind what
    /// they read (`layout::Flow`). The edge table it needs is the root's, the
    /// one graph that records edges.
    fn settle(&mut self, widening: layout::Widening, keep_flow: bool) {
        let flat = self.root_graph().flattened_graph();
        let edges = self.root_graph().graph.incoming_edge.clone();
        let flow = if keep_flow {
            layout::Flow::Kept(&edges)
        } else {
            layout::Flow::Unkept
        };
        self.layout_graph = self
            .layout_graph
            .with_shapes(&flat, &self.function_declarations)
            .settle_footprints(widening, flow);
    }

    /// Settle for an edit that asked for room, and let the volume grow to hold
    /// what came of it.
    ///
    /// Which is nearly every edit: building a node, opening a cell, a column, a
    /// row or an arm row, declaring a type or typing a name that makes a node
    /// bigger, wiring an edge that makes an anchor taller — and removing, which
    /// asks for nothing but has to settle all the same, because a removal can
    /// shrink an input that fed off what is gone.
    ///
    /// **The volume grows only here**, and only because one of those asked. A
    /// node is as big as its type and its name make it, and the room it stands
    /// in, along with the room whatever it displaced stands in, is part of
    /// granting the request rather than a side effect of it. What is ruled out
    /// is growth nobody asked for — which is the other wrapper's business.
    ///
    /// And it keeps the flow (`layout::Flow::Kept`): what the edit displaced
    /// past a consumer takes the consumer back with it, rather than the edit
    /// leaving an edge running backwards or being refused for a side effect.
    fn resettle(&mut self) {
        self.settle(layout::Widening::Allowed, true);
        self.layout_graph = self.layout_graph.claiming_extent();
    }

    /// Settle for an edit that may **not** widen the volume, keeping the result
    /// only if it did not. `before` is the layout as it stood before the edit,
    /// and it is what a refusal restores. Returns whether the edit survived.
    ///
    /// The shove is the only edit here, and the rule is the one
    /// `clamp_to_volume` already stated for the caret: widening is an explicit
    /// action, never a side effect of moving. `move_node_delta` holds that line
    /// for the move itself, and this catches the two ways a move can still reach
    /// the far face without ever stepping there — an arm stack that repacks
    /// wider (a vertical shove of an arm is a change to the space above it), and
    /// an intruder the cascade had nowhere to push. Either way the edit is a
    /// plan that cannot be placed, so it is dropped whole and silently, exactly
    /// as a plan reaching back through the origin already was.
    ///
    /// The third reason to drop it is the Z order. Kap. 3.2.1 has a consumer
    /// stand behind every producer it reads, and the shove is the one edit
    /// that could bring it in front: the move itself, the cascade it sets off,
    /// or the settle after both. So the result may not hold an edge running
    /// backwards that the layout before it did not (`backward_edges`) —
    /// *no worse*, rather than *clean*, for the reason given there.
    ///
    /// Unless `force`d. A forced shove settles with `Flow::Kept`, so a consumer
    /// the shove overtook goes back behind it rather than the shove being
    /// refused — and it is still held to *no worse*, which it fails only where
    /// the volume has no room left for the consumers. The other two reasons
    /// hold for it as they do for any shove.
    ///
    /// The reason is returned so the caller can tell the one refusal a second
    /// press gets past (`Refusal::Flow`) from the ones it does not, and so a
    /// notice can name the others (`layout::Blocked`, `Notices`).
    fn resettle_bounded(
        &mut self,
        before: layout::LayoutGraph,
        force: bool,
    ) -> Result<(), Refusal> {
        let backward_before = before
            .sub_layouts
            .get(&self.root_id)
            .map(|root| root.backward_edges())
            .unwrap_or_default();
        self.settle(layout::Widening::Refused, force);
        let blocked = self.layout_graph.blocked();
        let forward = self
            .root_graph()
            .backward_edges()
            .is_subset(&backward_before);
        if blocked.is_none() && forward {
            return Ok(());
        }
        // The screen says why — a notice by name, or for the Z order the key
        // bar offering the press that forces it — and the log keeps the line
        // it always had. On screen a refusal and a bug used to read exactly
        // alike, nothing happened, and this was the one place that told them
        // apart; it still is for whoever reads the log rather than the screen.
        debug!("shove refused: blocked={blocked:?}, edges_forward={forward}, forced={force}");
        self.layout_graph = before;
        Err(match blocked {
            Some(reason) => Refusal::Blocked(reason),
            None => Refusal::Flow,
        })
    }
}

impl Default for GraphState {
    fn default() -> Self {
        let (layout_graph, root_id, node_id_domain, anchor_id_domain) =
            layout::LayoutGraph::empty_with_root();
        let mut state = Self {
            layout_graph,
            root_id,
            node_id_domain,
            anchor_id_domain,
            function_declarations: model::function_declaration::catalogue(),
        };
        // The initial scene already has an Output; give it a real shape rather
        // than the placeholder, so the first grid and caret resolve correctly.
        state.resettle();
        state
    }
}

#[derive(Component)]
pub struct AnchorHovered;

#[derive(Component)]
pub enum EAnchor {
    Input { id: model::anchor::Id },
    Output { id: model::anchor::Id },
}

impl EAnchor {
    pub fn id(&self) -> model::anchor::Id {
        match self {
            EAnchor::Input { id } | EAnchor::Output { id } => id.clone(),
        }
    }
}

#[derive(Component)]
pub struct Edge {
    pub from_anchor: Entity,
    pub to_anchor: Entity,
    pub source_anchor_id: model::anchor::Id,
    /// The anchor the edge arrives at. Its twin above named only where the
    /// edge begins, which was enough while nothing asked *which* edge an
    /// entity was — an edge is named by both of its ends, and a producer
    /// feeding three consumers is three edges sharing a source.
    pub target_anchor_id: model::anchor::Id,
}

/// One strand of an edge: the run of a single type from one anchor's row to
/// the row that accepts it at the other.
///
/// A strand is what a hop follows, so it has to be findable by the two things
/// a hop names — which row it leaves and which row it lands on. Both are
/// recorded here rather than re-derived, because the row a strand lands on is
/// the answer to a subsumption question (see `spawn_edge_strands`), and asking
/// it twice in two places is asking for the two answers to drift.
#[derive(Component)]
pub struct EdgeStrand {
    /// Row of the edge's source anchor this strand leaves from.
    pub source_row: usize,
    /// Row of the target anchor it lands on — `None` for a strand no row there
    /// accepts, which stops short of the anchor and lands on nothing, so no
    /// hop from the target's side can be reaching along it.
    pub target_row: Option<usize>,
    /// The colour it wears when nothing is reaching for it.
    ///
    /// Kept rather than looked up again: the hop paints over it and has to put
    /// it back, and by then the inferer may be answering something else about
    /// a graph that has moved on. What is restored is what was drawn.
    pub color: LinearRgba,
}

/// The root of the edge the editor is proposing, as against the ones the graph
/// holds.
///
/// A kind of its own rather than an `Edge`, because what the entity says is
/// different: `Edge` names the two anchor entities it joins and means "the
/// graph has this". A draft has no place in the graph yet, and the whole point
/// of drawing it is that it can still be walked away from.
#[derive(Component)]
pub struct DraftEdge;

/// What is aiming a draft edge.
///
/// The two ways differ in exactly one thing — what moves the target — so
/// everything else about a draft is shared between them, down to the rule that
/// says which anchors it may reach and the one door it is committed through.
#[derive(Clone, Copy)]
pub enum DraftAim {
    /// The pointer aims it, by snapping to the nearest candidate on screen.
    Pointer,
    /// The caret aims it, by stepping from one candidate to the next — and by
    /// standing on it, because the caret *is* the far end while one is being
    /// aimed. `caret_before` is the cell it left to go there, which a cancel
    /// puts it back on: an aim that was thought better of should leave no
    /// trace, and where the caret was standing is part of that.
    ///
    /// A commit does not use it. The anchor the edge began at may have been
    /// pushed along by the re-settle the new edge causes, and the caret goes
    /// back to the *anchor*, not to the cell the anchor used to be on.
    Caret { caret_before: IVec3 },
}

/// An edge that is being drawn and has not been made.
///
/// Deliberately holds no `Entity`: `clear_scene` despawns and respawns every
/// `SceneEntity` on each rebuild, so an entity captured when the draft began is
/// stale the moment anything sets `NeedsRebuild`. Anchor identity is tracked by
/// `model::anchor::Id`, which survives rebuilds — and so is the target, for the
/// same reason. Neither end holds a world position either: those go stale
/// across a rebuild too, and the draw pass has them to hand anyway.
pub struct EdgeDraft {
    pub source_anchor_id: model::anchor::Id,
    /// `true` if the draft began at an `EAnchor::Output`. Lets the candidate
    /// rule refuse same-kind pairs and lets the commit store the edge in the
    /// canonical output → input direction without a graph lookup.
    pub source_is_output: bool,
    /// Every global cell the source anchor stands on.
    ///
    /// The pointer has to leave them before anything is proposed, and a release
    /// back inside them is what cancels — one rule stated once, since a draft
    /// aimed at nothing is a draft with nothing to commit. All of them and not
    /// just the first: an anchor is as tall as its type has rows, and letting
    /// go on its second row is letting go on the anchor.
    pub source_cells: Vec<IVec3>,
    pub target_anchor_id: Option<model::anchor::Id>,
    pub aim: DraftAim,
}

#[derive(Resource, Default)]
pub struct DraftState {
    pub active: Option<EdgeDraft>,
}

impl DraftState {
    /// Whether the pointer is the one aiming. The camera asks, because a drag
    /// with the mouse is what must not also orbit — a draft the keyboard is
    /// aiming leaves the mouse free.
    pub fn pointer_active(&self) -> bool {
        matches!(
            self.active,
            Some(EdgeDraft {
                aim: DraftAim::Pointer,
                ..
            })
        )
    }

    /// The cell a cancelled caret draft puts the caret back on, if it is a
    /// caret draft that is standing.
    pub fn caret_before(&self) -> Option<IVec3> {
        match self.active.as_ref()?.aim {
            DraftAim::Caret { caret_before } => Some(caret_before),
            DraftAim::Pointer => None,
        }
    }

    /// The edge the draft stands for, in the direction edges are stored.
    /// `None` while it is aimed at nothing.
    pub fn wiring(&self) -> Option<(model::anchor::Id, model::anchor::Id)> {
        let draft = self.active.as_ref()?;
        let target = draft.target_anchor_id.clone()?;
        Some(if draft.source_is_output {
            (draft.source_anchor_id.clone(), target)
        } else {
            (target, draft.source_anchor_id.clone())
        })
    }
}

/// The edge the caret is reaching along, while `Alt` is held.
///
/// A draft aims at an edge that is not there; this aims at one that is. The
/// two are separate for that reason alone — nothing here is ever committed,
/// and nothing here touches the graph. `Alt` is a way of *reading* the
/// wiring: what it draws is a promise about where the next keystroke would
/// land, and letting go of the key takes the promise back without having
/// changed anything.
///
/// Anchor ids and no entity and no world position, for the reason `EdgeDraft`
/// gives: `clear_scene` makes every entity stale on the next rebuild, while an
/// anchor id survives one.
///
/// It is cleared whenever `Alt` lifts or the caret comes to rest somewhere
/// else, so the grip is always on what the caret is standing on *now*.
#[derive(Resource, Default)]
struct EdgeHop {
    /// The anchor the caret stands on — where the reach begins.
    from: Option<model::anchor::Id>,
    /// The row of `from` the caret stands on, and with it the type the reach
    /// follows: a hop lands on the row at the far end that admits this one.
    row: usize,
    /// The far end of the edge currently picked out of however many leave
    /// `from`. `None` where `from` carries no edge at all.
    to: Option<model::anchor::Id>,
}

impl EdgeHop {
    /// The grip, if one is held.
    fn held(&self) -> Option<(&model::anchor::Id, &model::anchor::Id)> {
        Some((self.from.as_ref()?, self.to.as_ref()?))
    }

    /// Let go. Not `Default::default()` spelled out: a release has to leave
    /// `row` at rest too, and a field added later should be caught by the
    /// compiler here rather than quietly keep its value across a release.
    fn release(&mut self) {
        *self = Self {
            from: None,
            row: 0,
            to: None,
        };
    }
}

/// Marker for graph node mesh entities (so we can despawn them on rebuild).
#[derive(Component)]
struct NodeEntity {
    node_id: model::node::Id,
}

/// Marker for the grid surfaces of one scope's volume — all four of them: the
/// floor, the back wall and the two Z faces.
///
/// It used to carry the offset and bounds a raycast hit was mapped back
/// through. Picking reads `PickIndex` now, which is written where the mesh is,
/// so the only thing left to say is *which* scope a surface belongs to — and
/// the one reader of that is `update_grid_material`, dressing the caret's own
/// volume differently from every other (`SurfaceFocus`).
#[derive(Component, Clone)]
struct ScopeGridEntity {
    /// Owner path from the root graph down to this graph's LayoutGraph.
    /// Empty = the root graph itself; each further element names a Pattern.
    context: Vec<model::node::Id>,
}

/// Flag resource that signals the scene needs rebuilding.
#[derive(Resource, Default)]
struct NeedsRebuild(bool);

/// Editor mode, vim style. NORMAL navigates the caret through the volume the
/// graph already occupies; INSERT freezes the caret and turns `Space`,
/// `Return` and `Shift+Return` into the inserts that make room inside it,
/// while every other key writes a node kind's name into `InsertPrompt`.
/// EVALUATE is NORMAL with the edits taken away and a run put in their place:
/// the caret walks as it does in NORMAL, and `Ctrl`, which shoves a node there,
/// moves the run along here.
///
/// **The resource never holds `Evaluate`.** A run is `EvalPhase::Running`, and
/// that phase is entered and left in a dozen places — the values modal, a
/// failed step, the `■`, a run to the end. A second copy of the same fact kept
/// beside it would have to be written at every one of them, and would drift
/// at the first one forgotten. So EVALUATE is derived, the way `exploring` is:
/// `mode_now` reads the phase and answers with it, and every reader that is
/// about the *keys* or the *control* — the table's context, the bar, the
/// control on the bottom edge — asks `mode_now` rather than the resource.
/// What the resource keeps during a run is NORMAL, which is the mode a run
/// ends in: `yield_insert_to_run` sees to it that a run started from INSERT
/// leaves INSERT first.
#[derive(Resource, Default, Clone, Copy, PartialEq, Eq)]
enum EditorMode {
    #[default]
    Normal,
    Insert,
    Evaluate,
}

/// The mode the keyboard and the mode control answer to: EVALUATE while a run
/// is on screen, the stored editing mode otherwise. See `EditorMode`.
///
/// Only `Running`, not every phase that is not `Idle`. The values modal and
/// the error modal are on the way into a run or out of one, and while either
/// stands it owns the keyboard outright (`keyboard_captured`) — there is no
/// mode to be in until it is answered.
fn mode_now(mode: EditorMode, eval: &EvalState) -> EditorMode {
    if matches!(eval.phase, EvalPhase::Running { .. }) {
        EditorMode::Evaluate
    } else {
        mode
    }
}

/// Everything the editor draws about itself is off, and what is left standing
/// is the program. It takes no picture of its own — the screen is simply clear
/// for whatever does.
///
/// It ends at the first sign of life, and the input that ends it also does
/// whatever it normally would: leaving is not an act of its own, it is what
/// *using the editor again* means.
#[derive(Resource, Default)]
struct ScreenshotMode {
    /// `None` while it is off; otherwise when it was entered.
    ///
    /// The time is kept rather than a bare flag because of how it is entered:
    /// with the mouse, on a button. Without a moment's grace the very movement
    /// that carries the hand off that button would end it again, and the mode
    /// would be unreachable by the one gesture that reaches it.
    entered_at: Option<f32>,
}

impl ScreenshotMode {
    fn active(&self) -> bool {
        self.entered_at.is_some()
    }

    /// Whether input should be listened to yet.
    fn listening(&self, now: f32) -> bool {
        self.entered_at
            .is_some_and(|entered| now - entered >= SCREENSHOT_GRACE_SECONDS)
    }
}

/// How long the screenshot mode ignores input after being entered. Long enough
/// for a hand to leave the mouse, short enough that nobody waits for it.
const SCREENSHOT_GRACE_SECONDS: f32 = 0.5;

/// What has been typed in INSERT so far, and which suggestion it stands on.
/// One resource for every prompt — the one that creates and the one that edits
/// whichever property the caret's cell names — because the caret decides which
/// of them is live, so no two can be live at once and a second resource would
/// only add the question of which one to believe.
///
/// Deliberately **not** a `TextInput`: a focused text field makes
/// `keyboard_captured` true, and that is what gives `Space`, `Return` and
/// `Escape` their INSERT meanings. A field here would turn `Space` into a
/// blank and `Escape` into a mere unfocus — the three behaviours that have to
/// survive. So it grows the parts of a text field that are worth having
/// instead: `cursor` is a byte offset into `text`, and `Left`/`Right`/`Home`/
/// `End`/`Delete` move and edit at it. They are affordable because the list
/// only ever claimed `Up`/`Down`, and they are *needed* because the prompt now
/// opens on the value that is already there — without a cursor, correcting one
/// character of `charAt` would mean deleting back to it.
///
/// `selected` indexes the *candidate* list — not the window of it that fits on
/// screen, which is derived from `selected` rather than the other way round —
/// and is re-clamped on every rebuild rather than trusted.
///
/// It is an `Option` because "no row is the answer yet" is a state the prompt
/// really has, and one the list has to show: while nothing is typed on a
/// *create* prompt, `Return` still means the editor's newline, so a highlight
/// standing there would promise a commit the key does not perform.
#[derive(Resource, Default)]
struct InsertPrompt {
    text: String,
    /// Byte offset into `text`, always on a character boundary.
    cursor: usize,
    selected: Option<usize>,
}

impl InsertPrompt {
    fn clear(&mut self) {
        self.text.clear();
        self.cursor = 0;
        self.selected = None;
    }

    /// Replace the text wholesale and put the cursor behind it — what opening
    /// the prompt on an existing value does. The caller sets `selected`, which
    /// depends on candidates this type knows nothing about.
    fn set_text(&mut self, text: String) {
        self.cursor = text.len();
        self.text = text;
    }

    fn insert_str(&mut self, s: &str) {
        self.text.insert_str(self.cursor, s);
        self.cursor += s.len();
    }

    /// Byte offset of the character boundary one step before the cursor, and
    /// one step after it. `None` at the respective end.
    fn prev_boundary(&self) -> Option<usize> {
        self.text[..self.cursor]
            .char_indices()
            .next_back()
            .map(|(index, _)| index)
    }

    fn next_boundary(&self) -> Option<usize> {
        self.text[self.cursor..]
            .chars()
            .next()
            .map(|c| self.cursor + c.len_utf8())
    }
}

/// The node kinds a user action can create. `ENode` has more variants, but
/// `Root`, `Output` and `BranchInput` only ever come into being as part of
/// something else, so they are not offered.
///
/// Two of them carry what makes them themselves, because the prompt offers one
/// row per possible answer rather than one row per kind: a `FunctionCall`
/// names the function it will call, a `Constant` the value it will hold.
///
/// The constant carries a `TypeChoice` and the raw literal rather than a
/// finished `model::r#type::EType` for two reasons. That type has no
/// `PartialEq`, which `Suggestion`'s fingerprint needs — and deriving one
/// would be worse than the missing derive: an `EType` is a type *plus* an
/// optional literal, so `==` on it answers neither "same type"
/// (`Int{Some("1")} != Int{Some("01")}`) nor "same value" (`Int{None}` twice).
/// The pair is also what `PromptAction::SetType` carries, for the same reason
/// and into the same `make_etype`.
///
/// All of that costs `Copy` — neither `FunctionDeclarationId` nor `String`
/// derives it — so the kind travels by reference from here on.
#[derive(Clone, PartialEq, Eq)]
enum AddKind {
    Constant(TypeChoice, Option<String>),
    Input,
    FunctionCall(model::function_declaration::FunctionDeclarationId),
    Match,
    Pattern,
    TypeCast,
    Tunnel,
}

/// The kinds that name themselves, in list order, each under its `ENode`
/// variant's name — the vocabulary the thesis uses, not a UI phrase like
/// "Add Match".
///
/// Two are missing because they have no name of their own. A function call is
/// listed once per declared function, under that function's name; a constant
/// is whatever literal was typed. A constant with no value would in any case
/// be a node that cannot be evaluated — `eval_value_for_type` refuses it — and
/// that the editor cannot empty again, so the prompt no longer offers one.
///
/// The kinds stand ahead of the functions, and that is what keeps one
/// keystroke enough for them: the letters are not unique — `m` also reaches
/// `mod`, `max` and `min` — but a typed letter puts the highlight on the first
/// committable row, so `m` still settles on `Match`. (The *empty* prompt
/// highlights nothing at all; the letter is what starts the list answering.)
const NODE_KINDS: [(AddKind, &str); 5] = [
    (AddKind::Input, "Input"),
    (AddKind::Match, "Match"),
    (AddKind::Pattern, "Pattern"),
    (AddKind::TypeCast, "TypeCast"),
    (AddKind::Tunnel, "Tunnel"),
];

/// The three values that are written as a word instead of as a shape. They are
/// ordinary prefix-filtered rows, not literals read off the text: `true` is
/// typed letter by letter the way `TypeCast` is, and nothing about `t`, `r`,
/// `u`, `e` announces a value the way a digit or a quote does.
///
/// `none` carries no value because it *has* none — `EType::None` has no
/// payload, and `make_etype` would drop one anyway.
const LITERAL_KEYWORDS: [(&str, TypeChoice, Option<&str>); 3] = [
    ("true", TypeChoice::Bool, Some("true")),
    ("false", TypeChoice::Bool, Some("false")),
    (model::r#type::NONE_LITERAL, TypeChoice::None, None),
];

/// What committing a prompt row does. The prompt is one widget with as many
/// jobs as there are editable cells, because INSERT means whatever the caret's
/// cell is: on a free cell it builds a node, on a property cell it changes that
/// property.
///
/// One type rather than one prompt per job is what keeps the rest small — the
/// typing, the highlight, the window and the click path never learn which job
/// is on. Which node each setter acts on comes from the caret, not from the
/// row, for the same reason `Create` does: a row can never point at something
/// that has moved on since it was drawn.
#[derive(Clone, PartialEq, Eq)]
enum PromptAction {
    Create(AddKind),
    SetName(String),
    /// A type and, where it is a literal, that literal's text. One action for
    /// four properties — an Input's declared type (never a literal), a
    /// Constant's value (always one, bar `none`), a TypeCast's target and a
    /// Pattern's arm — because all four are the same question asked of
    /// different cells.
    SetType(TypeChoice, Option<String>),
}

/// A node the prompt has built whose one mandatory property has not been given
/// yet.
///
/// It stands in the graph while it is being answered, so what is being built
/// can be seen — but it is not finished, and Escape unmakes it rather than
/// leaving behind a placeholder nobody chose. Five kinds need this: a
/// `TypeCast`, a `Pattern`, a `Match`, an `Input` and a `Tunnel`, whose
/// property is not part of the name that was typed to create it. A `Constant`
/// carries its literal and a `FunctionCall` its function already, so both
/// arrive finished.
///
/// An Input's *name* is not that property — it may be empty, and an Input is
/// told apart by its index. Its declared type is, and a Tunnel's is for the
/// same reason: every value that arrives at one from outside has to be a value
/// of something, so neither may stand there declaring nothing.
#[derive(Clone, PartialEq, Eq)]
struct PendingEdit {
    /// Removed whole on Escape. For a Match this is its one `Pattern`, not the
    /// Match: `minus_node` takes a parent Match with its last Pattern, so
    /// naming the Pattern removes both — and the Pattern is what the caret
    /// stands on anyway.
    node: model::node::Id,
    /// Where the caret goes back to, so a cancelled insert leaves no trace.
    caret_before: IVec3,
}

#[derive(Resource, Default)]
struct PendingNode(Option<PendingEdit>);

/// What building a node left behind.
enum Inserted {
    /// The node is finished; nothing is owed.
    Done,
    /// The caret has been moved onto the cell that names the missing property,
    /// and INSERT stays on to collect it.
    Pending(PendingEdit),
}

/// One row of the INSERT prompt: what it would do, what it is called, and the
/// muted right column that tells `charAt` from `concat` before the node
/// exists.
///
/// It owns its strings instead of borrowing the catalogue on purpose: the list
/// is built from a `&GraphState` and the picked row then goes to
/// `apply_prompt_action(&mut state, …)`, which a borrowed declaration in here
/// would keep from compiling.
#[derive(Clone, PartialEq, Eq)]
struct Suggestion {
    action: PromptAction,
    /// Typed to reach the row, and shown in its left column.
    label: String,
    /// The parameter types, empty for a kind that takes none.
    detail: String,
    allowed: bool,
}

/// Marker for any spawned scene entity (cleaned on rebuild).
#[derive(Component)]
struct SceneEntity;

/// Asset ids `clear_scene` must leave where they are.
///
/// The rebuild wipes `Assets<Mesh>` and `Assets<StandardMaterial>` whole rather
/// than tracking what the scene put in them. That is what makes it cheap, and
/// it is also what makes it total: `Assets::remove` does not care that a live
/// handle still points at the asset, so anything drawn from outside the
/// rebuild's reach simply stops being drawn on the first keystroke, silently.
///
/// Anything that has to survive *between* rebuilds says so here. The pointer's
/// caret is the first thing that does; there is no reason it should be the
/// last, which is why this names ids rather than naming the caret.
#[derive(Resource, Default)]
struct PersistentAssets {
    meshes: std::collections::HashSet<AssetId<Mesh>>,
    materials: std::collections::HashSet<AssetId<StandardMaterial>>,
}

/// The outline standing on the cell the pointer is on, as against the one
/// standing on the cell the caret is on.
///
/// A single entity with the twelve edges as children, spawned once and moved,
/// rather than rebuilt the way every other scene entity is. Hover follows the
/// mouse, and a rebuild per cell crossed would be a full teardown of the scene
/// several times a second.
#[derive(Component)]
struct HoverCaret;

//Buttons
/// Asks for a fresh graph. What it opens is the confirmation, not the reset —
/// the reset itself is the only editor action that cannot be undone, so it is
/// never one click away.
#[derive(Component)]
struct NewButton;

/// Opens the list of examples. Like New, what it opens is a modal and not the
/// replacement: loading an example discards the graph on screen just as a New
/// does, so it is never one click away either.
#[derive(Component)]
struct ExamplesButton;

/// A row of the Examples list, by its index into `example::CATALOGUE`.
#[derive(Component)]
struct ExampleOption(usize);

/// A clickable suggestion row, so the mouse path into INSERT does not dead-end
/// at a keyboard-only list.
#[derive(Component)]
struct InsertPromptOption(PromptAction);

/// Marker for everything the editor draws about *itself* — buttons, panels, the
/// HUD readouts — as opposed to what it draws about the program.
///
/// Carrying it is a standing offer to be taken off screen whenever the editor
/// has nothing to say: while a modal owns the screen, and in screenshot mode,
/// where the point is that only the program is left. One system writes their
/// `display`, and a widget that manages its own must not also wear this — two
/// writers flicker on the transition frame. For the same reason it goes on the
/// container of a group rather than on each member.
#[derive(Component)]
struct EditorChrome;

/// Stores the currently selected grid position and hover state.
///
/// Selection is a **global** grid address (always some), not a node. A node is
/// considered selected iff its layout position, lifted into global
/// coordinates, rounds to `selected_pos`.
///
/// There is deliberately no editing-context field. The caret address alone
/// decides what editing acts on: `GraphState::scope_of_caret` resolves it to the
/// innermost scope whose volume contains it. A caret inside a Match branch
/// volume therefore always refers to that branch, never to the enclosing
/// parent.
#[derive(Resource)]
struct PickState {
    /// Currently selected grid cell, as a global address. Never negative,
    /// and never outside the graph volume — see `LayoutGraph::clamp_to_volume`.
    selected_pos: IVec3,
    /// Every cell the pointer's ray crosses inside a drawn volume, front to
    /// back, the empty ones included. Rebuilt each frame, and empty while the
    /// pointer is over UI, under a modal, or off the graph altogether.
    candidates: Vec<PickCandidate>,
    /// The frontmost candidate something was actually drawn on — what the
    /// pointer means before the wheel has been asked anything.
    ///
    /// `None` where the ray crosses nothing but empty cells, and then the
    /// pointer means nothing: an empty cell stays reachable, but only by asking
    /// for it.
    default_index: Option<usize>,
    /// How far the wheel has stepped back from the default.
    ///
    /// Any movement of the cursor puts it back to zero. A step is an answer to
    /// the picture that was standing when it was made, and moving the mouse
    /// makes a different picture.
    wheel_offset: i32,
    /// Cursor position at the last left-mouse press. Used to distinguish
    /// click vs drag — a release within `CLICK_MOVE_THRESHOLD` of this
    /// counts as a click and updates the selection; further movement is
    /// treated as a drag and leaves selection untouched.
    press_cursor: Option<Vec2>,
    /// True if the last left-mouse press landed on a `Button` UI element.
    /// The release-time grid selection is suppressed in that case so
    /// clicking a dropdown/text-input/checkbox doesn't move the selection
    /// to whatever grid cell the ray passes through behind the panel.
    press_over_ui: bool,
    /// A shove that was put back for the Z order alone, waiting for the same
    /// key once more to go through by force. See `ArmedShove`.
    ///
    /// Here rather than a resource of its own because it is the caret's: a
    /// pending act on the node the caret stands on, which `keymap::context`
    /// has to see to offer the second press, and which every system that
    /// builds a context already reads this resource for.
    armed_shove: Option<ArmedShove>,
}

/// A shove refused only because it would have turned an edge backwards in Z
/// (`Refusal::Flow`), and the one key that forces it through.
///
/// It stands for the next key and nothing later: the same shove — the same
/// node, the same direction — forces it, anything else lets go of it
/// (`handle_arrow_keys` for the six directions, `disarm_shove` for every other
/// key). A refusal the user had to remember across other keystrokes would be a
/// mode nobody sees.
#[derive(Clone, PartialEq, Eq)]
struct ArmedShove {
    node_id: model::node::Id,
    delta: IVec3,
}

/// Why `GraphState::resettle_bounded` put a shove back.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Refusal {
    /// It needed room the volume does not have: its settle reached the far
    /// face, or left an intruder with nowhere to go. No press gets past this,
    /// and a notice says which of the two it was (`Notices`).
    Blocked(layout::Blocked),
    /// It would have turned an edge backwards in Z. A forced shove pushes the
    /// consumers back instead.
    Flow,
}

/// One cell on the pointer's ray, and what stands on it.
#[derive(Clone)]
struct PickCandidate {
    cell: IVec3,
    kind: PickKind,
}

impl Default for PickState {
    fn default() -> Self {
        Self {
            selected_pos: IVec3::ZERO,
            candidates: Vec::new(),
            default_index: None,
            wheel_offset: 0,
            press_cursor: None,
            press_over_ui: false,
            armed_shove: None,
        }
    }
}

impl PickState {
    /// Forget what the pointer was on. Not the same as pointing at nothing —
    /// the wheel's step goes too, because the list it was counting into is
    /// gone.
    fn forget_candidates(&mut self) {
        self.candidates.clear();
        self.default_index = None;
        self.wheel_offset = 0;
    }

    /// Hold the wheel's step inside the list it is counting into.
    ///
    /// Without this the offset runs on past the end while `active` quietly
    /// clamps the index it derives — so five steps past the back face cost five
    /// dead steps coming back, and the wheel reads as broken for exactly as
    /// long as it took to overshoot.
    fn clamp_wheel(&mut self) {
        if self.candidates.is_empty() {
            self.wheel_offset = 0;
            return;
        }
        let last = self.candidates.len() as i32 - 1;
        self.wheel_offset = match self.default_index {
            Some(default) => self
                .wheel_offset
                .clamp(-(default as i32), last - default as i32),
            // With no default, offset 0 means pointing at nothing and 1..=len
            // steps in from the front — so one further than the list is long.
            None => self.wheel_offset.clamp(0, last + 1),
        };
    }

    /// The candidate the pointer is on: the default, stepped by the wheel.
    ///
    /// Clamped and never wrapped. The wheel is a linear gesture, and running
    /// off the back face to reappear at the front reads as a fault rather than
    /// as an answer.
    ///
    /// With no default — a ray crossing nothing but empty cells — the wheel
    /// still steps in, from the front. Not asking then means not pointing at
    /// anything, which is the honest reading of a ray through empty space.
    fn active(&self) -> Option<&PickCandidate> {
        if self.candidates.is_empty() {
            return None;
        }
        let last = self.candidates.len() as i32 - 1;
        let index = match self.default_index {
            Some(default) => (default as i32 + self.wheel_offset).clamp(0, last),
            None if self.wheel_offset > 0 => (self.wheel_offset - 1).min(last),
            None => return None,
        };
        self.candidates.get(index as usize)
    }
}

/// What the pointer finds standing on a cell.
///
/// Anchors are held apart from bodies rather than folded into the node they
/// belong to. A press on an anchor cell opens an edge draft and a press on a
/// body cell does not, so the two cannot be one answer.
///
/// `Empty` is a cell of a drawn volume that nothing claims. It is not a hit —
/// nothing points at it by default — but the wheel reaches it, which is the
/// whole reason it is in the list at all.
#[derive(Clone, PartialEq)]
enum PickKind {
    Node(model::node::Id),
    Anchor(model::anchor::Id),
    /// A cell addressed by a bounding-plane tile that was drawn.
    Surface,
    Empty,
}

impl PickKind {
    /// Whether something was drawn here. The default hover lands on the
    /// frontmost of these, and the pointer icon follows the same line.
    fn is_hit(&self) -> bool {
        !matches!(self, PickKind::Empty)
    }
}

/// A scope volume, in global cell addresses, both corners inclusive.
#[derive(Clone)]
struct PickVolume {
    min: IVec3,
    max: IVec3,
}

impl PickVolume {
    fn contains(&self, cell: IVec3) -> bool {
        cell.cmpge(self.min).all() && cell.cmple(self.max).all()
    }
}

/// What the last spawn pass actually put on screen, addressed by cell.
///
/// Built inside `spawn_graph_nodes` and nowhere else, out of the same
/// `lod::Lod` and behind the same skips the spawning itself takes. That is the
/// whole point: "drawn" and "addressable" stay one statement instead of two
/// that have to be kept in step. The same reading the floor's Y already takes
/// — derived where the mesh is built rather than carried beside it and left to
/// drift.
///
/// Ids and never `Entity`s. A rebuild hands out fresh entities (see the note on
/// `EdgeDraft`), and this index does not outlive a rebuild either: it is
/// replaced by one, wholesale.
#[derive(Resource, Default)]
struct PickIndex {
    /// Global cell -> what stands on it. Anchors are written after nodes, so an
    /// anchor cell of a node reads as the anchor — the reading
    /// `anchor_at_caret` takes. That collision is a decision, not an accident
    /// of `HashMap::insert`.
    occupants: std::collections::HashMap<IVec3, PickKind>,
    /// One per volume whose four surfaces were built. Presence *is* the whole
    /// of "this volume can be pointed at" — no flag, because a flag would be a
    /// second copy of `spawn_volume_surfaces`'s own condition, free to drift.
    volumes: Vec<PickVolume>,
    /// Volumes the grading left nothing of, or nothing but a closed box.
    ///
    /// Needed because they are *nested*: a sealed branch's cells still lie
    /// inside its parent's bounds, and the parent is drawn. Without saying so
    /// outright, the ray would report the inside of an opaque box as ordinary
    /// empty cells of the scope around it.
    blocked: Vec<PickVolume>,
}

impl PickIndex {
    /// Hull over every drawn volume: where a ray walk starts and stops.
    fn bounds(&self) -> Option<PickVolume> {
        self.volumes.iter().cloned().reduce(|a, b| PickVolume {
            min: a.min.min(b.min),
            max: a.max.max(b.max),
        })
    }

    /// The innermost drawn volume holding `cell`, if one does.
    ///
    /// Innermost is smallest: scopes nest, so a volume standing inside another
    /// is wholly contained by it, and the one with the fewest cells is the one
    /// the address belongs to. The same answer `LayoutGraph::scope_at` reaches
    /// by counting path depth, asked of what was drawn rather than of the graph.
    fn volume_at(&self, cell: IVec3) -> Option<&PickVolume> {
        self.volumes
            .iter()
            .filter(|volume| volume.contains(cell))
            .min_by_key(|volume| {
                let span = volume.max - volume.min + IVec3::ONE;
                (span.x as i64) * (span.y as i64) * (span.z as i64)
            })
    }

    /// True where `cell` lies in some volume that was drawn.
    fn is_drawn(&self, cell: IVec3) -> bool {
        self.volumes.iter().any(|v| v.contains(cell))
    }

    /// True where `cell` is inside something opaque or absent. Suppresses tiles
    /// as well as occupants: a floor tile coincident with the inside of a
    /// closed box is behind that box from every direction there is.
    fn is_blocked(&self, cell: IVec3) -> bool {
        self.blocked.iter().any(|v| v.contains(cell))
    }
}

/// Scope the caret currently addresses: the owner path of the innermost scope
/// containing it, plus the caret expressed in that scope's local coordinates.
struct CaretScope {
    path: Vec<model::node::Id>,
    local: IVec3,
}

/// The scope a walked node stands in, written the way every scope path is:
/// relative to the root graph, empty at the program's own scope.
///
/// `LayoutGraph::walk_all` is started one level further out than that — at the
/// shell holding the Root node — so its contexts carry the root id in front.
/// Scope paths from `scope_at` do not, and the two have to be comparable or the
/// level of detail would grade every volume against the wrong one.
fn scope_of_walk<'a>(state: &GraphState, context: &'a [model::node::Id]) -> &'a [model::node::Id] {
    match context.split_first() {
        Some((first, rest)) if *first == state.root_id => rest,
        _ => &[],
    }
}

impl GraphState {
    /// Resolve the caret to its owning scope. `None` when the caret sits
    /// outside every scope volume — editing is then simply unavailable.
    fn scope_of_caret(&self, pick: &PickState) -> Option<CaretScope> {
        self.root_graph()
            .scope_at(pick.selected_pos)
            .map(|(path, local)| CaretScope { path, local })
    }

    /// The LayoutGraph the caret addresses.
    fn caret_graph(&self, pick: &PickState) -> Option<(&layout::LayoutGraph, IVec3)> {
        let scope = self.scope_of_caret(pick)?;
        Some((self.root_graph().resolve_context(&scope.path), scope.local))
    }
}

/// The node the caret addresses and which of its cells. Purely mechanical —
/// whether that cell *names* anything is `insert_target`'s question, and asking
/// it in one place is what keeps the panel and INSERT mode from disagreeing
/// about which cell edits what.
fn addressed_cell(
    state: &GraphState,
    pick: &PickState,
) -> Option<(model::node::Id, layout::CellRole)> {
    let (layout, local) = state.caret_graph(pick)?;
    let id = layout.node_at(local)?;
    let ln = layout.layout_nodes.get(&id)?;
    let role = ln.shape.role_at(local - ln.pos)?.clone();
    Some((id, role))
}

/// Which property of a node one of its cells stands for: one variant per
/// (kind, cell) pair, and none for a cell that names nothing.
///
/// This is the whole editing model. A cell names at most one property, so
/// standing on it and choosing what to change are one act. The panel does show
/// a node's other properties beside the addressed one, but only to read: which
/// one an edit acts on is still the caret's answer and nothing else's.
#[derive(Clone, PartialEq, Eq)]
enum EditTarget {
    /// Printed along the body, so the body is where it is typed.
    InputName,
    /// Declared on the Input's first cell, in front of the name — the cell of
    /// its own that every declared type gets, a TypeCast's and a Pattern's
    /// included. It used to hang off the output anchor; an anchor is where an
    /// edge begins and has no room for a second job.
    InputType,
    /// A Constant's body cell. The value *is* the node, so the type is not
    /// carried separately — it is whatever the literal spells.
    ///
    /// Its output anchor used to answer for the literal too, saying the same
    /// thing twice. Only the body says it now, and the anchor is free for the
    /// edge that starts there.
    ConstantValue,
    /// The cell between a TypeCast's two anchors: a base type to cast to, or a
    /// literal to produce. Its anchors name nothing.
    CastType,
    /// The type a Pattern's arm matches, on the Pattern's one cell.
    PatternType,
    /// The type a Tunnel lets through, on the cell between its two anchors —
    /// the only one of the three that is a cell of the branch at all, its
    /// input being outside the volume and its output an anchor like any other.
    TunnelType,
    // A FunctionCall is deliberately absent. Which function a call calls is
    // fixed when it is built: a different function has a different arity, so
    // re-pointing a call is re-wiring it, and every edge into it would have to
    // go somewhere. Rather than answer that, the question is not asked — the
    // call is deleted and another built. Its body cells therefore name nothing.
}

/// What INSERT mode does at the caret. The mode is one key, but it means
/// whatever the addressed cell is.
///
/// `Create` is what a cell that names nothing falls back to — an empty cell, a
/// hole in a multi-column node. On an occupied cell that is already inert,
/// because `kind_allowed` greys every row there; what it keeps alive is the
/// room-makers, which are the reason to stand on such a cell.
#[derive(Clone, PartialEq, Eq)]
enum InsertTarget {
    /// Build something: the prompt offers node kinds, functions and literals.
    Create,
    /// Wire something: the caret stands on an anchor, and the one thing to do
    /// there is to draw an edge from it.
    ///
    /// This is what `EditTarget`'s rule is the other half of. An anchor is
    /// where an edge begins, so it cannot also be where a property is answered
    /// — and having said that, it has to be where an edge *can* be begun, or
    /// the rule would only have taken something away. The prompt offers no rows
    /// here and the room-makers go dark: opening a cell behind an anchor is not
    /// an answer to the question an anchor asks, and `Return` is needed for the
    /// answer that is.
    Connect(model::anchor::Id),
    /// Change something that already stands there.
    Edit(model::node::Id, EditTarget),
}

/// Which property one cell of a node stands for.
///
/// Every row here names a `Body` or a `Name` cell, and none of them an anchor.
/// That is the rule rather than how it happens to have come out: an anchor is
/// where an edge begins, so it cannot also be where a property is answered, and
/// a cell that names one property is what makes standing on it and choosing
/// what to change the same act.
///
/// Out here rather than inside `insert_target` because the panel asks it of
/// every cell a node has, not only of the one the caret stands on.
fn edit_target_of(node: &model::node::ENode, role: &layout::CellRole) -> Option<EditTarget> {
    match (node, role) {
        (model::node::ENode::Input { .. }, layout::CellRole::Body) => Some(EditTarget::InputType),
        (model::node::ENode::Input { .. }, layout::CellRole::Name) => Some(EditTarget::InputName),
        (model::node::ENode::Constant { .. }, layout::CellRole::Body) => {
            Some(EditTarget::ConstantValue)
        }
        (model::node::ENode::TypeCast { .. }, layout::CellRole::Body) => Some(EditTarget::CastType),
        (model::node::ENode::Pattern { .. }, layout::CellRole::Body) => {
            Some(EditTarget::PatternType)
        }
        (model::node::ENode::Tunnel { .. }, layout::CellRole::Body) => Some(EditTarget::TunnelType),
        // A FunctionCall's body cells fall through with everything else: the
        // function is not changeable, so they name nothing. See `EditTarget`.
        _ => None,
    }
}

/// Which anchor an anchor cell belongs to.
///
/// The mirror of `edit_target_of`, and between them they account for every cell
/// a node has: one says which property a cell answers, the other which anchor a
/// cell is part of, and a cell that neither claims is room the node holds open.
///
/// No per-kind table here, unlike its twin. The shape numbered the anchors when
/// it laid them out — `CellRole::InputAnchor`'s `index` is the anchor's place in
/// `input_anchors` — so the role already names the anchor and only has to be
/// resolved.
fn anchor_of_role(node: &model::node::ENode, role: &layout::CellRole) -> Option<model::anchor::Id> {
    match role {
        layout::CellRole::OutputAnchor { .. } => node
            .anchors()
            .into_iter()
            .find(|(_, anchor)| matches!(anchor, model::anchor::EAnchor::Output))
            .map(|(id, _)| id),
        layout::CellRole::InputAnchor { index, .. } => node
            .input_anchors()
            .into_iter()
            .find(|(_, input)| input.order_num == *index)
            .map(|(id, _)| id),
        layout::CellRole::Body | layout::CellRole::Name | layout::CellRole::Gap => None,
    }
}

/// The anchor the caret stands on, if it stands on one.
///
/// Three questions and not one, because two anchors stand where the plain one
/// does not reach.
///
/// `addressed_cell` answers for every node but one. `LayoutGraph::node_at`
/// passes a Match over, so that standing inside one addresses the arm rather
/// than the envelope around it — but a Match's own two anchors stand outside
/// every arm, on cells nothing else claims, and `node_at` answers nothing
/// there. An anchor the keyboard could not reach would be a hole in the rule
/// that standing on one means drawing an edge, so where nothing else answers
/// the Match whose footprint the cell falls in is asked directly.
///
/// Narrow by construction: a Match's shape holds its two anchor cells and
/// nothing else, so `role_at` answers for those two and refuses every other
/// cell of the envelope — the arms and their volumes included.
///
/// The other is a Tunnel's input, and there no shape answers at all: it hangs
/// on a cell of the scope *outside* the one the Tunnel is in, so the caret
/// standing on it stands in a graph that holds no such node, while the graph
/// that holds the node has no such cell. `tunnel_input_at` asks both at once.
/// It is the last question and not the first, so a cell that a node does claim
/// keeps answering for that node — which is the rule everywhere else, and a
/// Tunnel's input is drawn on nobody else's cell anyway.
fn anchor_at_caret(state: &GraphState, pick: &PickState) -> Option<model::anchor::Id> {
    let (layout, local) = state.caret_graph(pick)?;
    let anchor_of = |id: &model::node::Id| -> Option<model::anchor::Id> {
        let layout_node = layout.layout_nodes.get(id)?;
        let role = layout_node.shape.role_at(local - layout_node.pos)?;
        anchor_of_role(layout.graph.nodes.get(id)?, role)
    };
    layout
        .node_at(local)
        .and_then(|id| anchor_of(&id))
        .or_else(|| layout.match_containing(local).and_then(|id| anchor_of(&id)))
        .or_else(|| state.root_graph().tunnel_input_at(pick.selected_pos))
}

fn insert_target(state: &GraphState, pick: &PickState) -> InsertTarget {
    if let Some(((id, role), (layout, _))) =
        addressed_cell(state, pick).zip(state.caret_graph(pick))
    {
        if let Some(property) = layout
            .graph
            .nodes
            .get(&id)
            .and_then(|node| edit_target_of(node, &role))
        {
            return InsertTarget::Edit(id, property);
        }
    }
    match anchor_at_caret(state, pick) {
        Some(anchor) => InsertTarget::Connect(anchor),
        None => InsertTarget::Create,
    }
}

/// The property the target names, spelled the way it would be typed — which is
/// what the prompt opens on, so that changing a value starts from the value.
///
/// `EType`'s own `Display` is exactly that spelling already: `Integer` for a
/// bare type, `42`, `'a'`, `"word"` for a literal.
fn property_text(state: &GraphState, node_id: &model::node::Id, target: &EditTarget) -> String {
    let Some(node) = state
        .layout_graph
        .find_node_graph(node_id)
        .and_then(|graph| graph.graph.nodes.get(node_id))
    else {
        return String::new();
    };
    match (target, node) {
        (EditTarget::InputName, model::node::ENode::Input { name, .. }) => name.clone(),
        // The type's name and never a literal's spelling: what an Input and a
        // Tunnel declare is a base type, so that is what the prompt opens on.
        // Nothing declared yet is nothing to open on, the same as below.
        (EditTarget::InputType, model::node::ENode::Input { r#type, .. })
        | (EditTarget::TunnelType, model::node::ENode::Tunnel { r#type, .. }) => r#type
            .as_ref()
            .map(|t| type_choice_label(type_choice_of(t)).to_string())
            .unwrap_or_default(),
        (EditTarget::ConstantValue, model::node::ENode::Constant { r#type, .. }) => {
            r#type.to_string()
        }
        (EditTarget::CastType, model::node::ENode::TypeCast { r#type, .. })
        | (EditTarget::PatternType, model::node::ENode::Pattern { r#type, .. }) => r#type
            .as_ref()
            .map(ToString::to_string)
            // Nothing chosen yet is nothing to open on, so the prompt starts
            // empty and the first keystroke is the whole answer.
            .unwrap_or_default(),
        _ => String::new(),
    }
}

/// What a row of the panel addresses — and what the caret is turned into, so
/// that finding the row it stands on is a comparison and not a second decision.
#[derive(Clone, PartialEq, Eq)]
enum RowAddress {
    /// A property of a node: the pair `insert_target` answers with.
    Property(model::node::Id, EditTarget),
    /// The cell a new arm would be built at — the gap cell of the arm it would
    /// go below. Named by its cell, because there is no node there yet.
    ArmGap(IVec3),
    /// An anchor cell. No row of the panel stands for one — an anchor answers
    /// no property, so there is nothing for a row to say about it — and that is
    /// why it needs a name of its own here rather than falling in with
    /// `ArmGap`: a gap is where the prompt opens on its own at the foot of the
    /// panel, and an anchor is where it does not open at all.
    Connect(model::anchor::Id),
}

/// One row of the panel: what it says, and the cell the caret stands on to
/// address it. The two are the same address seen from two sides, which is what
/// lets `TAB` walk the rows by moving the caret.
#[derive(Clone, PartialEq, Eq)]
struct PanelRow {
    address: RowAddress,
    /// Global. This is where `TAB` puts the caret.
    cell: IVec3,
    /// Left column. A gap row has none — it is a line, not a property.
    label: String,
    /// Right column. A gap row has none.
    value: String,
}

/// What the panel is about: one node, and everything about it that can be
/// answered.
#[derive(Clone, PartialEq, Eq)]
struct PanelSubject {
    heading: String,
    rows: Vec<PanelRow>,
}

/// What the panel calls the node it is about.
///
/// The kind and not the node: what an Input is called is its `Name` row's
/// business, and saying it twice would make the heading jump while the row is
/// being typed into. A call is the exception that proves it — which function it
/// calls is the one thing about a call that cannot be changed, so its name is a
/// fact about the kind rather than a property.
fn panel_heading(state: &GraphState, node: &model::node::ENode) -> String {
    match node {
        model::node::ENode::Input { .. } => "Input".to_string(),
        model::node::ENode::Constant { .. } => "Constant".to_string(),
        model::node::ENode::TypeCast { .. } => "TypeCast".to_string(),
        model::node::ENode::Tunnel { .. } => "Tunnel".to_string(),
        model::node::ENode::Match { .. } => "Match".to_string(),
        model::node::ENode::Pattern { .. } => "Pattern".to_string(),
        model::node::ENode::Output { .. } => "Output".to_string(),
        model::node::ENode::BranchInput { .. } => "Branch input".to_string(),
        model::node::ENode::Root {} => "Root".to_string(),
        model::node::ENode::FunctionCall {
            function_declaration_id,
            ..
        } => state
            .function_declarations
            .get(function_declaration_id)
            .map(|declaration| declaration.name.clone())
            .unwrap_or_else(|| "Call".to_string()),
    }
}

/// What the panel calls a property. One word, because the node's own name is
/// already the heading above it.
fn property_label(target: &EditTarget) -> &'static str {
    match target {
        EditTarget::InputName => "Name",
        EditTarget::InputType
        | EditTarget::CastType
        | EditTarget::PatternType
        | EditTarget::TunnelType => "Type",
        EditTarget::ConstantValue => "Value",
    }
}

/// The caret, said the way a row says it.
fn caret_row_address(state: &GraphState, pick: &PickState) -> RowAddress {
    match insert_target(state, pick) {
        InsertTarget::Edit(id, target) => RowAddress::Property(id, target),
        InsertTarget::Connect(anchor) => RowAddress::Connect(anchor),
        InsertTarget::Create => RowAddress::ArmGap(pick.selected_pos),
    }
}

/// What the caret's cell makes the panel about: the node it stands on and all
/// of that node's properties — or, where it stands on an arm of a Match, the
/// Match and all of its arms, because a Match declares nothing of its own and
/// its arms are the whole of what there is to say about it.
///
/// `None` where the caret stands on no node at all. There is nothing to show
/// there but the create prompt, and the create prompt is about no node.
///
/// One function and two readers: the panel draws these rows and `TAB` walks
/// them. Were there two lists, `TAB` would land where no row stands.
fn panel_subject(state: &GraphState, pick: &PickState) -> Option<PanelSubject> {
    let scope = state.scope_of_caret(pick)?;
    let root = state.root_graph();
    let graph = root.resolve_context(&scope.path);
    let origin = root.scope_offset(&scope.path);
    // A Pattern's gap cell belongs to the Pattern, so the caret in the space
    // between two arms lands here too — and is answered with its Match.
    let id = match graph.node_at(scope.local) {
        Some(id) => id,
        // A Match's own two anchors stand on cells no arm claims, and `node_at`
        // passes a Match over precisely so that standing *inside* one addresses
        // the arm. On those two cells there is no arm to address, and the panel
        // answers with the Match — standing on its input is standing on it.
        // Only on those two: a Match's shape holds its anchors and nothing
        // else, so `role_at` refuses every other cell of the envelope and the
        // space between arms goes on answering with nothing.
        None => {
            let match_id = graph.match_containing(scope.local)?;
            let layout_node = graph.layout_nodes.get(&match_id)?;
            layout_node.shape.role_at(scope.local - layout_node.pos)?;
            return match_subject(state, graph, origin, &match_id);
        }
    };
    let node = graph.graph.nodes.get(&id)?;
    match node {
        model::node::ENode::Pattern { parent_match, .. } => {
            match_subject(state, graph, origin, parent_match)
        }
        _ => node_subject(state, graph, origin, &id, node),
    }
}

/// A node and its properties, in the order its cells run — the order the caret
/// walks them in with `l`, so that `TAB` and the arrow keys agree about what
/// comes next.
fn node_subject(
    state: &GraphState,
    graph: &layout::LayoutGraph,
    origin: IVec3,
    id: &model::node::Id,
    node: &model::node::ENode,
) -> Option<PanelSubject> {
    let ln = graph.layout_nodes.get(id)?;
    let node_origin = ln.pos + origin;
    let mut rows: Vec<PanelRow> = Vec::new();
    let mut seen: Vec<EditTarget> = Vec::new();
    for (local, role) in ln.shape.cells() {
        let Some(target) = edit_target_of(node, role) else {
            continue;
        };
        // An Input's name runs across as many cells as it needs, every one of
        // them a `Name`. They answer one question between them, so the first is
        // the row and the rest are that same row.
        if seen.contains(&target) {
            continue;
        }
        seen.push(target.clone());
        rows.push(PanelRow {
            label: property_label(&target).to_string(),
            value: property_text(state, id, &target),
            address: RowAddress::Property(id.clone(), target),
            cell: *local + node_origin,
        });
    }
    Some(PanelSubject {
        heading: panel_heading(state, node),
        rows,
    })
}

/// A Match and its arms, each followed by the place the next one would go.
///
/// The order is `ENode::Match.patterns` and nothing else — the layout hands out
/// the rows from that list, so what stands higher on screen is what is asked
/// first, and the panel says the same.
///
/// That the gap cell of arm `i` is the place between `i` and `i + 1` is not an
/// arrangement of the panel's own: `kind_allowed` admits a Pattern only on a
/// cell belonging to a Pattern, and `plus_pattern_below` puts what is built
/// there directly below that arm. Which is also why there is no place above the
/// first arm — there is no arm to be below.
fn match_subject(
    state: &GraphState,
    graph: &layout::LayoutGraph,
    origin: IVec3,
    match_id: &model::node::Id,
) -> Option<PanelSubject> {
    let model::node::ENode::Match { patterns, .. } = graph.graph.nodes.get(match_id)? else {
        return None;
    };
    let mut rows: Vec<PanelRow> = Vec::new();
    for (index, pattern_id) in patterns.iter().enumerate() {
        let Some(ln) = graph.layout_nodes.get(pattern_id) else {
            continue;
        };
        let pattern_origin = ln.pos + origin;
        let cell_of = |wanted: layout::CellRole| {
            ln.shape
                .cells()
                .iter()
                .find(|(_, role)| *role == wanted)
                .map(|(local, _)| *local + pattern_origin)
        };
        if let Some(cell) = cell_of(layout::CellRole::Body) {
            rows.push(PanelRow {
                address: RowAddress::Property(pattern_id.clone(), EditTarget::PatternType),
                cell,
                label: format!("Pattern {}", index + 1),
                value: property_text(state, pattern_id, &EditTarget::PatternType),
            });
        }
        if let Some(cell) = cell_of(layout::CellRole::Gap) {
            rows.push(PanelRow {
                address: RowAddress::ArmGap(cell),
                cell,
                label: String::new(),
                value: String::new(),
            });
        }
    }
    Some(PanelSubject {
        heading: "Match".to_string(),
        rows,
    })
}

/// The cell of the row `TAB` moves to, wrapping at both ends. Standing on no
/// row at all, the first one is next — that is the way into a panel the caret
/// is beside rather than on.
fn tab_step(subject: &PanelSubject, here: &RowAddress, back: bool) -> Option<IVec3> {
    let len = subject.rows.len();
    if len == 0 {
        return None;
    }
    let next = match subject.rows.iter().position(|row| &row.address == here) {
        Some(index) if back => (index + len - 1) % len,
        Some(index) => (index + 1) % len,
        None => 0,
    };
    Some(subject.rows[next].cell)
}

/// Marker for the FPS counter text in the top-right corner.
#[derive(Component)]
struct FpsDisplay;

/// Which of the two lines above the panel a text node is.
///
/// One component with two values rather than two markers, because one system
/// writes both: the relative line and the absolute one are the same walk of
/// the caret's scope path, read twice.
#[derive(Component, Clone, Copy, PartialEq, Eq)]
enum AddressLine {
    /// The way to the caret as a chain of offsets, each measured in the frame
    /// its segment names. The chain sums to `Absolute` — that is what makes it
    /// readable as a path rather than as a list of numbers.
    Relative,
    /// Where the caret stands, full stop.
    Absolute,
}

/// One segment of the mode control on the bottom edge: the mode a click on it
/// asks for. Which segment is on is `mode_now`'s answer, never the button's.
#[derive(Component)]
struct ModeToggle(EditorMode);

/// What stands in the mode control's place while the camera explores, when
/// there is no mode to be in: the graph may only be read.
///
/// It used to stand there during a run as well, saying EVALUATE. A run is a
/// mode of its own now and has its segment in the control, so this is left
/// with the one case that really takes the control away.
#[derive(Component)]
struct ExploreModeLabel;

/// Marker for the INSERT-mode caret faces, which blink instead of standing
/// still like the NORMAL-mode outline.
#[derive(Component)]
struct CaretBlink;

/// Half-period of the caret blink. 530 ms is what text carets have used
/// forever: calm enough not to nag, quick enough to read as "here".
const CARET_BLINK_SECONDS: f32 = 0.53;

#[derive(Component)]
struct TextInput {
    value: String,
    focused: bool,
    cursor: usize,
}

#[derive(Component)]
struct TextInputDisplay;

#[derive(Component)]
struct TextInputBox;

// ── Stepwise evaluation ─────────────────────────────────────

#[derive(Clone, Default)]
enum EvalPhase {
    #[default]
    Idle,
    ErrorModal(String),
    /// The question before a New. It carries nothing: the reset reads the
    /// graph state when it runs, and the only thing this phase remembers is
    /// that the question is on screen.
    ConfirmNew,
    /// The list of examples on screen. The list itself is not carried — it is
    /// `example::CATALOGUE`, and a row that is clicked says which entry it
    /// was — but the keyboard needs a row to stand on, and that is `lit`: the
    /// index into the catalogue that `Return` loads and `j`/`k` move. It opens
    /// on the first, the way the values modal opens on its first field.
    ExamplesPrompt {
        lit: usize,
    },
    InputPrompt {
        /// Stable node_id order; values mirror what the user has typed so far.
        inputs: Vec<(model::node::Id, String)>,
    },
    Running {
        /// Full step history; `current` indexes the snapshot on screen. Each
        /// `Next` computes one more `eval_next_step`, `Prev` rewinds.
        states: Vec<eval::State>,
        current: usize,
        /// Input values from the prompt modal, needed to keep stepping.
        user_input_values: std::collections::HashMap<model::node::Id, eval::EValue>,
    },
}

#[derive(Resource)]
struct EvalState {
    phase: EvalPhase,
    /// A standing wish to reach the end of the run, rather than a phase of it.
    ///
    /// Its own field because the wish has to survive the way a run *starts*: a
    /// graph with Inputs goes through the values modal first, and the run only
    /// begins when that is answered. Asking for the end is therefore said at one
    /// moment and carried out at another, and between the two there is nothing
    /// in `phase` that could remember it.
    ///
    /// Cleared by `apply_run_to_end` — on carrying it out, and on any phase that
    /// is neither running nor on its way to running, so a cancelled modal leaves
    /// no wish lying in wait for the next run.
    run_to_end: bool,
}

impl Default for EvalState {
    fn default() -> Self {
        Self {
            phase: EvalPhase::Idle,
            run_to_end: false,
        }
    }
}

fn is_evaluating(eval: &EvalState) -> bool {
    !matches!(eval.phase, EvalPhase::Idle)
}

fn modal_is_open(eval: &EvalState) -> bool {
    matches!(
        eval.phase,
        EvalPhase::ErrorModal(_)
            | EvalPhase::ConfirmNew
            | EvalPhase::ExamplesPrompt { .. }
            | EvalPhase::InputPrompt { .. }
    )
}

/// Whether the graph may only be read.
///
/// The camera's `Explore` mode is for looking: the mouse steers, and a graph
/// that changed under a freely flying camera would be a change nobody saw
/// happen. So the mode that hands over the camera takes the editing away, and
/// that is not a second setting — it is the same answer read twice.
///
/// Derived rather than stored, for the reason `view_entry` is: two truths
/// about one state drift apart, and this one would drift into a graph that
/// could be edited in a mode that promised it could not.
fn exploring(orbit: &camera::OrbitCamera) -> bool {
    orbit.mode == camera::CameraMode::Free
}

#[derive(Component)]
struct EvaluateButton;

/// The standing container the evaluation controls live in, centred on the
/// bottom edge. It never despawns, so exactly one system writes its `display`
/// and its contents can be rebuilt underneath without that question arising.
#[derive(Component)]
struct PlayerControls;

/// Tags the buttons and the counter inside `PlayerControls`, which are
/// respawned whenever the phase changes.
#[derive(Component)]
struct PlayerControlsEntity;

/// Tags any entity that belongs to the currently-displayed modal so we can
/// nuke the whole subtree on phase transition.
#[derive(Component)]
struct ModalEntity;

#[derive(Component)]
struct ModalOkButton;
#[derive(Component)]
struct ModalCancelButton;
#[derive(Component)]
struct ModalEvaluateButton;

/// The affirmative half of the New question. Its own marker because it is the
/// only modal button that does something: `ModalCancelButton` beside it, and
/// `ModalOkButton` everywhere else, do no more than close what they are on.
#[derive(Component)]
struct ConfirmNewButton;

/// Marker on a TextInputBox inside the Input modal so we can collect
/// typed values per Input when the user confirms.
#[derive(Component)]
struct ModalInputValue {
    node_id: model::node::Id,
    /// Where the field stands in the modal, top to bottom. `Tab` walks this
    /// order; a query hands its entities back in an order of its own.
    order: usize,
}

#[derive(Component)]
struct PrevStepButton;
#[derive(Component)]
struct NextStepButton;
#[derive(Component)]
struct ExitEvaluationButton;

/// Takes the run to its end in one press — the same steps `NextStepButton`
/// takes, taken until there are none left.
#[derive(Component)]
struct FullRunButton;

/// The step the bar is standing on, written out beside the buttons that move
/// it. A snapshot carries no number of its own — `current` indexes the history
/// — so this is the one place the run says where in itself it is.
#[derive(Component)]
struct StepCounterText;

/// World-space text node showing a node's current evaluated value.
#[derive(Component)]
struct ValueLabel {
    node_id: model::node::Id,
}

// ── Editor panel ────────────────────────────────────────────

/// The left column: where the caret stands, and then the panel about what it
/// stands on.
///
/// A column and not three absolutely-placed nodes, because the relative line
/// grows with the caret's depth and will fold once it runs out of screen — and
/// a panel at a fixed `top` cannot answer that. Here it simply flows under
/// however many lines there turned out to be, and takes no space at all on the
/// frames it is not shown.
///
/// The column wears `EditorChrome` and the panel inside it must not: the panel
/// writes its own `display`, and being a child is enough to disappear with the
/// rest of the chrome.
#[derive(Component)]
struct EditorColumn;

/// The one panel on the left edge: the node the caret stands on, and what can
/// be answered about it. It never despawns — `sync_editor_panel` rebuilds its
/// contents and writes its `display`.
#[derive(Component)]
struct EditorPanel;

/// Tag on each row the panel respawns — the heading, a property's row, an
/// arm's gap, a loose prompt. Only those carry it, never anything inside one:
/// `despawn` takes a row's children with it, and an entity despawned twice
/// warns.
#[derive(Component, Clone)]
struct EditorPanelEntity;

#[derive(Clone, Copy, PartialEq, Eq)]
enum TypeChoice {
    String,
    Char,
    Bool,
    Int,
    None,
}

const TYPE_CHOICES: [TypeChoice; 5] = [
    TypeChoice::String,
    TypeChoice::Char,
    TypeChoice::Bool,
    TypeChoice::Int,
    TypeChoice::None,
];

fn type_choice_of(t: &model::r#type::EType) -> TypeChoice {
    match t {
        model::r#type::EType::Bool { .. } => TypeChoice::Bool,
        model::r#type::EType::Int { .. } => TypeChoice::Int,
        model::r#type::EType::String { .. } => TypeChoice::String,
        model::r#type::EType::Char { .. } => TypeChoice::Char,
        model::r#type::EType::None { .. } => TypeChoice::None,
    }
}

fn type_choice_label(t: TypeChoice) -> &'static str {
    match t {
        TypeChoice::String => "String",
        TypeChoice::Char => "Char",
        TypeChoice::Bool => "Bool",
        TypeChoice::Int => "Integer",
        TypeChoice::None => "None",
    }
}

fn make_etype(choice: TypeChoice, value: Option<String>) -> model::r#type::EType {
    match choice {
        TypeChoice::Bool => model::r#type::EType::Bool { value },
        TypeChoice::Int => model::r#type::EType::Int { value },
        TypeChoice::String => model::r#type::EType::String { value },
        TypeChoice::Char => model::r#type::EType::Char { value },
        TypeChoice::None => model::r#type::EType::None {},
    }
}

// ── Colors ──────────────────────────────────────────────────

// ── Fonts ───────────────────────────────────────────────────

#[derive(Resource, Clone)]
struct UiFont(Handle<Font>);

fn load_ui_font(mut commands: Commands, asset_server: Res<AssetServer>) {
    commands.insert_resource(UiFont(asset_server.load("fonts/JetBrainsMono-Regular.ttf")));
}

fn text_font(font: &Handle<Font>, size: f32) -> TextFont {
    TextFont {
        font: font.clone(),
        font_size: size,
        ..default()
    }
}

// ── Systems ─────────────────────────────────────────────────

/// What the OIT layer budget actually is on this machine, said once at startup.
///
/// The layer count is not a free choice: the layers buffer is one `vec2<u32>`
/// per pixel per layer over the whole viewport, bound whole, so it is measured
/// against `max_storage_buffer_binding_size` — and that number is the adapter's,
/// not wgpu's 128 MiB default. Bevy's default priority is `Functionality`, and
/// `initialize_renderer` throws the requested limits away and asks the adapter
/// for its own, so what is in force here is whatever this GPU reports. Which is
/// exactly why it is worth printing rather than reasoning about: raising
/// `layer_count` is a one-line change, and this is the line that says whether
/// there is room for it.
///
/// The ceiling it prints is the binding limit alone. It is not advice — the
/// resolve pass keeps `array<OitFragment, LAYER_COUNT>` in private memory and
/// bubble-sorts it, so the practical ceiling is well under the one the buffer
/// allows.
fn log_oit_budget(
    device: Option<Res<bevy::render::renderer::RenderDevice>>,
    adapter: Option<Res<bevy::render::renderer::RenderAdapterInfo>>,
    windows: Query<&Window>,
    settings: Query<&OrderIndependentTransparencySettings>,
) {
    /// One layer entry: the `vec2<u32>` `oit_draw` packs colour and depth into.
    const ENTRY_BYTES: u64 = 8;

    // A diagnostic must not be the thing that takes the app down, so every one
    // of these is a question rather than an assertion.
    let (Some(device), Some(adapter), Ok(window)) = (device, adapter, windows.single()) else {
        return;
    };
    let size = window.physical_size();
    let pixels = u64::from(size.x) * u64::from(size.y);
    if pixels == 0 {
        return;
    }

    let limit = device.limits().max_storage_buffer_binding_size as u64;
    let per_layer = pixels * ENTRY_BYTES;
    let layers = settings.iter().next().map(|s| s.layer_count.max(0) as u64);
    let mib = |bytes: u64| bytes as f64 / (1024.0 * 1024.0);

    info!(
        "oit: {}x{} px costs {:.1} MiB per layer, limit {:.0} MiB -> room for {} layers; \
         in use: {}. adapter: {:?} / {}",
        size.x,
        size.y,
        mib(per_layer),
        mib(limit),
        limit / per_layer,
        match layers {
            Some(n) => format!(
                "{} layers, {:.0} MiB ({:.0}%)",
                n,
                mib(per_layer * n),
                100.0 * (per_layer * n) as f64 / limit as f64,
            ),
            None => "no OIT camera".to_string(),
        },
        adapter.backend,
        adapter.name,
    );
}

/// Initial scene setup: camera, lights, ambient.
fn setup_scene(
    mut commands: Commands,
    pick: Res<PickState>,
    mut orbit: ResMut<camera::OrbitCamera>,
) {
    // Where the camera looks before anything has asked it to move: the centre
    // of the caret's cell, which is what every focus after this one aims at.
    //
    // `OrbitCamera::default` can only answer `Vec3::ZERO`, and zero is a
    // cell's *corner* — a cell is anchored at its address by the face turned
    // toward the origin, which is what `layout_to_world` says and
    // `cell_center_world` exists to correct. Left at the default the view
    // opened half a cell off on every axis and came right only once the caret
    // had moved and `trigger_camera_focus_on_selection_change` had had its
    // say: the first framing was the one framing not expressed in the same
    // terms as the rest.
    orbit.target = render::cell_center_world(pick.selected_pos);

    // Camera with order-independent transparency for correct intersection
    // of the two walls and the grid. OIT requires MSAA off.
    // The grid shader calls `oit_draw()` under #ifdef OIT_ENABLED to
    // participate in the OIT layer buffer (see assets/shaders/grid.wgsl).
    commands.spawn((
        Camera3d::default(),
        Camera {
            clear_color: ClearColorConfig::Custom(Color::srgb(0.05, 0.05, 0.05)),
            ..default()
        },
        // Render through an HDR texture so colours brighter than white survive
        // the main pass instead of clamping at 1.0. The INSERT caret is painted
        // past white on purpose, to land on #FFFFFF once the tonemapper has had
        // its say.
        bevy::render::view::Hdr,
        // The bound mode is the default, so the camera starts orthographic. The
        // mode switch replaces this component; nothing else touches it.
        camera::oblique_projection(
            camera::Framing::bound(camera::DEFAULT_CELL_PIXELS),
            camera::RESET_RADIUS,
            0.0,
        ),
        Transform::from_xyz(0.0, 5.0, 12.0).looking_at(Vec3::ZERO, Vec3::Y),
        // `layer_count` is twelve, half again Bevy's eight — on trial: at
        // eight, a ray four walls in already crossed more blended surfaces
        // than there were slots, and the strands were what fell out; sixteen
        // cured that but cost too much frame time. Neither end is a
        // comfortable number. The layer buffer is one `vec2<u32>` per pixel per layer
        // across the whole viewport, bound whole, so it is spent against
        // `max_storage_buffer_binding_size` — 127 MiB of it at 1920x1080.
        //
        // What that budget *is* is not wgpu's 128 MiB default: Bevy's default
        // priority is `Functionality`, and `initialize_renderer` discards the
        // requested limits and takes the adapter's own, so the ceiling is
        // whatever this GPU reports. `log_oit_budget` prints it at startup
        // rather than leaving it to be assumed.
        //
        // The buffer is not the binding constraint either way. The resolve pass
        // holds `array<OitFragment, LAYER_COUNT>` in private memory — 32 bytes
        // an entry — and bubble-sorts it, so doubling the layers quadruples the
        // sort and doubles a spill that is already costly. Bevy warns past 32;
        // the useful ceiling is well under it.
        //
        // `alpha_threshold` does not stay. Bevy's default is `0.0`, and
        // `oit_draw` tests `color.a < alpha_threshold` — a test `0.0` can never
        // pass. Every blended fragment therefore claims a slot, including the
        // ones a scope surface has already faded to nothing at its outer edge,
        // and slots are the scarce thing here: a ray through a nested program
        // crosses four surfaces per volume before it reaches the caret, and
        // what does not fit is dropped by draw order rather than by depth. One
        // step of the eight-bit alpha a layer entry stores is 1/255, and
        // anything under it packs to zero regardless — so this drops exactly
        // the fragments that could not have shown up, and nothing else.
        OrderIndependentTransparencySettings {
            alpha_threshold: 1.0 / 255.0,
            layer_count: 12,
            ..default()
        },
        Msaa::Off,
        // Reads the depth buffer back in a full-screen pass. OIT is what makes
        // that possible without a depth prepass: it already marks the depth
        // texture as bindable, so the cue samples the one the main pass wrote.
        // On from the start; the `Depth` checkbox turns the darkening off,
        // while the crease line stays.
        depth_cue::DepthCue::default(),
        camera::OrbitCameraTag,
        AmbientLight {
            color: Color::srgb(0.25, 0.25, 0.38),
            brightness: 200.0,
            ..default()
        },
    ));

    // Directional light
    commands.spawn((
        DirectionalLight {
            illuminance: 8000.0,
            shadows_enabled: false,
            ..default()
        },
        Transform::from_xyz(5.0, 10.0, 7.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));

    // Two colored point lights
    commands.spawn((
        PointLight {
            color: Color::srgb(0.133, 0.827, 0.933),
            intensity: 50_000.0,
            range: 30.0,
            ..default()
        },
        Transform::from_xyz(0.0, 5.0, 8.0),
    ));
    commands.spawn((
        PointLight {
            color: Color::srgb(1.0, 0.42, 0.42),
            intensity: 30_000.0,
            range: 30.0,
            ..default()
        },
        Transform::from_xyz(0.0, 5.0, -8.0),
    ));
}

/// What one printed body face is cached under within a spawn pass: the word on
/// it, how many cells it fills, and the sampled patch of body colour baked in
/// behind it — the grid it was taken on and its samples as bytes, because bytes
/// are what a colour becomes in the texture and two colours a byte apart make
/// one face, not two. See `render::FaceBackground::key`.
type FaceTextureKey = (String, u32, usize, usize, Vec<[u8; 4]>);

/// Spawn the graph node meshes.
/// Every cell a node claims, lifted to global addresses.
///
/// The shape and not `node_footprint`, which is the bounding box around it. Two
/// reasons, and the second is the one that matters: a shape names exactly the
/// cells `NodeShape::role_at` will answer for, so what the pointer offers and
/// what an edit can do stay the same set. And a Match's footprint is an
/// *envelope* — `match_footprint` reaches over every arm and every branch
/// volume inside it — so indexing footprints would have the Match swallow every
/// cell of every branch it holds. Its own cells it keeps, because those are in
/// its shape.
///
/// Anchor cells are in here too, as the node. They are overwritten by the
/// anchor pass, which asks `anchor_cells_of` — and that is also where the
/// Tunnel's input arrives, the one anchor cell no shape contains.
fn node_cells_global(shape: &layout::NodeShape, origin: IVec3) -> Vec<IVec3> {
    shape
        .cells()
        .iter()
        .map(|(local, _)| origin + *local)
        .collect()
}

fn spawn_graph_nodes(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut materials_grid: ResMut<Assets<grid::GridMaterial>>,
    mut materials_edge: ResMut<Assets<edge::EdgeMaterial>>,
    mut images: ResMut<Assets<Image>>,
    state: Res<GraphState>,
    eval: Res<EvalState>,
    ui_font: Res<UiFont>,
    pick: Res<PickState>,
    editor_mode: Res<EditorMode>,
    screenshot: Res<ScreenshotMode>,
    toggles: SceneToggles,
    draft: Res<DraftState>,
    mut pick_index: ResMut<PickIndex>,
) {
    // The pointer's reading of the scene is written here, beside the scene
    // itself, and replaced whole every time it is. Everything below that skips
    // a node or a volume skips it here too, by standing in the same branch —
    // which is the only way "drawn" and "addressable" stay one statement.
    *pick_index = PickIndex::default();
    // Which volume the caret is in — which is to say which scope, the two being
    // the same question. Fixed for the whole pass: every volume below is graded
    // by how far it sits from this one, outward to nothing and inward to a
    // closed box.
    //
    // Baked in at spawn rather than followed per frame, because a caret move
    // already rebuilds the scene — the caret's own mesh is built from
    // `pick.selected_pos` further down, and would not move otherwise.
    let grading = caret_grading(&state, &pick, &toggles.clipping);
    // Where the grid surfaces' distance fade hangs from — the same reading as
    // above, one step finer. `grading` asks which volume the caret is in and
    // grades a whole scope by the answer; this asks which cell, so the fade can
    // fall off smoothly around it instead of in steps. Baked in for the same
    // reason, and it is the caret's point for every volume alike: a fade that
    // re-centred per volume would say nothing about where the work is.
    let fog_origin = render::cell_center_world(pick.selected_pos);
    let mut node_entites = std::collections::HashMap::<model::node::Id, Entity>::new();
    let mut anchor_entities = std::collections::HashMap::<model::anchor::Id, Entity>::new();
    let mut anchor_world_positions = std::collections::HashMap::<model::anchor::Id, Vec3>::new();
    // What the level of detail leaves of each anchor's own scope. The edge pass
    // below reads it at both ends of a ribbon: an edge into a Tunnel crosses one
    // wall, so the two ends may be graded a step apart and the strand has to
    // pick one.
    let mut anchor_opacity = std::collections::HashMap::<model::anchor::Id, f32>::new();
    // A Pattern and a TypeCast both hang their declared type on a cell of their
    // own rather than on an anchor, so those cells are recorded here — the link
    // pass has to meet them and would otherwise have no way to ask where they
    // are. One table for both: node ids are unique across kinds, and every
    // lookup site already knows which kind it is holding.
    let mut declared_band_positions = std::collections::HashMap::<model::node::Id, Vec3>::new();
    // Type inference resolves edges, and every edge (pattern branches included)
    // lives in the program-level edge table — so flatten once here instead of
    // per anchor, and hand the same view to the renderer and the edge pass.
    let flat_graph = state.root_graph().flattened_graph();
    // What the run standing on screen has narrowed, and nothing while none is.
    // Asked once here and handed down, for the same reason the flattened graph
    // is: every anchor and every ribbon has to read the same answer or the two
    // ends of a strand disagree about their shape.
    let known = match &eval.phase {
        EvalPhase::Running {
            states,
            current,
            user_input_values,
        } => states[*current]
            .known()
            .offering(eval::literal_types(user_input_values)),
        _ => infer::Known::nothing(),
    };
    // Rasterising the names printed on body faces needs a font synchronously —
    // see `edge::FONT_BYTES` for why that one bypasses the asset server.
    let glyph_font =
        ab_glyph::FontRef::try_from_slice(edge::FONT_BYTES).expect("bundled font is valid");
    // Cache body-face textures per (text, cells, colours) within this spawn
    // pass. Local rather than a resource on purpose: a resource would hold
    // strong handles past the rebuild, so renaming an Input would leave one
    // dead texture behind per keystroke. Here the only handle lives in the
    // material, which `clear_scene` drops, and the image goes with it.
    //
    // Both ends of the background ramp are in the key, not just the one the
    // face used to carry: two calls of the same name over different types
    // print the same letters on different bodies.
    let mut face_tex_cache: std::collections::HashMap<FaceTextureKey, Handle<Image>> =
        std::collections::HashMap::new();
    for walked in state.layout_graph.walk_all() {
        // Nothing of a scope the grading has closed over or taken to nothing —
        // not the node, not its anchors, not its labels. Its anchors therefore
        // never reach `anchor_world_positions`; an edge or a branch's link that
        // would have met one fades out toward it instead (`strand_end`), and
        // nothing else reaches across a wall to look.
        let scope = scope_of_walk(&state, &walked.context);
        if grading.hidden(scope) {
            continue;
        }
        let opacity = grading.content(scope);
        let layout_node = walked.layout_node;
        let node_id = &layout_node.node_id;
        let node = walked.layout_graph.graph.nodes.get(node_id).unwrap();

        // Past the `hidden` check above and nowhere else, so a node the grading
        // dropped is as unreachable to the pointer as it is invisible.
        let node_origin = walked.extra_offset + layout_node.pos;
        for cell in node_cells_global(&layout_node.shape, node_origin) {
            pick_index
                .occupants
                .insert(cell, PickKind::Node(node_id.clone()));
        }

        match node {
            model::node::ENode::Pattern { .. } => {
                declared_band_positions.insert(
                    node_id.clone(),
                    render::pattern_band_world(layout_node, walked.extra_offset),
                );
            }
            model::node::ENode::TypeCast { .. } => {
                declared_band_positions.insert(
                    node_id.clone(),
                    render::cast_band_world(layout_node, walked.extra_offset),
                );
            }
            _ => {}
        }
        let render_node = render::layoutnode_to_rendernode(
            layout_node,
            walked.layout_graph,
            &flat_graph,
            &state.function_declarations,
            &known,
            walked.extra_offset,
        );
        // A node drawn only as strands or loose objects has no mesh of its own;
        // the entity is still spawned so picking and selection keep working.
        let node_entity = match render_node.node {
            Some(obj) => commands
                .spawn((
                    Mesh3d(meshes.add(obj.mesh)),
                    MeshMaterial3d(materials.add(lod::faded(obj.material, opacity))),
                    obj.transform,
                    NodeEntity {
                        node_id: node_id.clone(),
                    },
                    SceneEntity,
                ))
                .id(),
            None => commands
                .spawn((
                    Transform::from_translation(render::cell_center_world(
                        layout_node.pos + walked.extra_offset,
                    )),
                    NodeEntity {
                        node_id: node_id.clone(),
                    },
                    SceneEntity,
                ))
                .id(),
        };

        // Meshes a node owns without their being its body or one of its
        // anchors: the line and the point a Constant is drawn as. They carry no
        // `NodeEntity`, so nothing picks them and nothing hovers them — the
        // node's own entity, spawned above, answers for all of that.
        for object in render_node.objects {
            commands.spawn((
                Mesh3d(meshes.add(object.mesh)),
                MeshMaterial3d(materials.add(lod::faded(object.material, opacity))),
                object.transform,
                SceneEntity,
            ));
        }

        // Text printed onto a body face: the name an Input carries on its top
        // face rather than beside itself.
        for face in render_node.text_faces {
            let (bg_along, bg_across, bg_samples) = face.background.key();
            let key = (
                face.text.clone(),
                face.cells,
                bg_along,
                bg_across,
                bg_samples,
            );
            let texture = face_tex_cache
                .entry(key)
                .or_insert_with(|| {
                    edge::rasterize_face_text(
                        &glyph_font,
                        &face.text,
                        face.cells,
                        &face.background,
                        &mut images,
                    )
                })
                .clone();
            commands.spawn((
                Mesh3d(meshes.add(face.mesh)),
                MeshMaterial3d(materials.add(lod::faded(
                    StandardMaterial {
                        base_color_texture: Some(texture),
                        ..face.material
                    },
                    opacity,
                ))),
                face.transform,
                SceneEntity,
            ));
        }

        // Markers the node owns directly rather than through an anchor: a
        // Pattern is drawn as the band of the type its arm matches.
        spawn_anchor_strands(
            &mut commands,
            &mut meshes,
            &mut materials,
            &ui_font.0,
            render_node.strands,
            opacity,
        );

        // A Tunnel's input hangs in front of its branch, in the Match's volume
        // and not the arm's, so it is graded there (`lod::Lod::envelope_of`).
        // An edge into it then dims no further than that one wall in, until
        // the caret has gone in after it.
        let tunnel_input = match node {
            model::node::ENode::Tunnel { input_anchor, .. } => grading
                .envelope_of(scope)
                .map(|envelope| (input_anchor.clone(), grading.content(&envelope))),
            _ => None,
        };

        render_node
            .anchors
            .into_iter()
            .for_each(|(anchor_id, render_anchor)| {
                let opacity = match &tunnel_input {
                    Some((input, envelope_opacity)) if *input == anchor_id => *envelope_opacity,
                    _ => opacity,
                };
                let render::RenderAnchor {
                    pick_center,
                    strands,
                    plain_body,
                } = render_anchor;

                spawn_anchor_strands(
                    &mut commands,
                    &mut meshes,
                    &mut materials,
                    &ui_font.0,
                    strands,
                    opacity,
                );

                // Neutral cuboid for anchors without strands.
                if let Some(body) = plain_body {
                    commands.spawn((
                        Mesh3d(meshes.add(body.mesh)),
                        MeshMaterial3d(materials.add(lod::faded(body.material, opacity))),
                        body.transform,
                        SceneEntity,
                    ));
                }

                // The cells this anchor answers for, over the node's own.
                //
                // Asked of the root, which answers in the root's coordinates —
                // already the frame this index is in. It is also where the
                // Tunnel input's exception lives: its one cell belongs to the
                // scope *outside* its own and stands in no shape, so asking
                // here is the whole of folding that case in. Without it the one
                // way into a branch would be the one cell the pointer cannot
                // reach.
                if let Some(cells) = state.root_graph().anchor_cells_of(&anchor_id) {
                    for cell in cells {
                        pick_index
                            .occupants
                            .insert(cell, PickKind::Anchor(anchor_id.clone()));
                    }
                }

                // The anchor itself is now mesh-less: screen-space hover picking
                // only needs its GlobalTransform, positioned at the cuboid centre.
                let layout_anchor = walked.layout_graph.layout_anchor(anchor_id.clone());
                let spawned = commands
                    .spawn((
                        Transform::from_translation(pick_center),
                        match layout_anchor.anchor {
                            model::anchor::EAnchor::Input { .. } => EAnchor::Input {
                                id: anchor_id.clone(),
                            },
                            model::anchor::EAnchor::Output => EAnchor::Output {
                                id: anchor_id.clone(),
                            },
                        },
                        SceneEntity,
                    ))
                    .id();
                anchor_entities.insert(anchor_id.clone(), spawned);
                anchor_opacity.insert(anchor_id.clone(), opacity);
                anchor_world_positions.insert(anchor_id, pick_center);
            });

        node_entites.insert(node_id.clone(), node_entity.clone());

        // A node's own labels are its input anchors' captions — the `[i]` on
        // an Input, the `[i]:name` on a FunctionCall's parameters — and
        // nothing else, so the checkbox can leave them out wholesale.
        if toggles.input_captions.0 {
            render_node.labels.into_iter().for_each(|l| {
                spawn_world_label(&mut commands, &ui_font.0, l, SceneEntity, opacity);
            });
        }
    }

    // The wiring the editor is proposing, if it is proposing one. Read once
    // and used twice: the edge it stands for is drawn below, and the edge it
    // *duplicates* — an input opened on the edge it already carries — is left
    // out of the loop just here, so the picture holds one ribbon rather than
    // two in the same place. Which one is left out is the settled one: what
    // blinks is what is being proposed, and the proposal happens to be what is
    // already there.
    let drafted = draft.wiring();

    for e in state.root_graph().edges() {
        let src_id = &e.from_anchor.anchor_id;
        let tgt_id = &e.to_anchor.anchor_id;

        if drafted
            .as_ref()
            .is_some_and(|(from, to)| from == src_id && to == tgt_id)
        {
            continue;
        }

        // Each end at its own anchor's grading, faded between them along the
        // ribbon. An edge reaching out of a scope goes into a Tunnel one wall
        // away, so the two may stand a step apart — and a single value for the
        // whole strand would have left it a step off the anchor at one end or
        // the other, whichever it picked.
        //
        // An end the grading did not place is still an end (`strand_end`): the
        // strand fades out toward it rather than vanishing whole while the
        // anchor at its other end stands in plain sight.
        let Some((from_world, start)) =
            strand_end(&state, &anchor_world_positions, &anchor_opacity, src_id)
        else {
            continue;
        };
        let Some((to_world, end)) =
            strand_end(&state, &anchor_world_positions, &anchor_opacity, tgt_id)
        else {
            continue;
        };
        let opacity = edge::StrandOpacity { start, end };
        if opacity.invisible() {
            continue;
        }

        // Spawned before the strands and whatever the inferer has to say: an
        // edge the user wired exists either way, and the entity that stands for
        // it should not depend on that.
        //
        // Only an edge whose two anchors both stand carries `Edge`. One fading
        // out into a scope that is not drawn is something to see and not to
        // take hold of — the anchor it would be gripped by is not there — so
        // it hangs off a bare root instead.
        let edge_root = match (anchor_entities.get(src_id), anchor_entities.get(tgt_id)) {
            (Some(&from_anchor), Some(&to_anchor)) => commands.spawn((
                Edge {
                    from_anchor,
                    to_anchor,
                    source_anchor_id: src_id.clone(),
                    target_anchor_id: tgt_id.clone(),
                },
                Transform::IDENTITY,
                Visibility::Inherited,
                SceneEntity,
            )),
            _ => commands.spawn((Transform::IDENTITY, Visibility::Inherited, SceneEntity)),
        }
        .id();
        spawn_edge_strands(
            &mut commands,
            &mut meshes,
            &mut materials_edge,
            &flat_graph,
            &state.function_declarations,
            &known,
            src_id,
            tgt_id,
            from_world,
            to_world,
            edge_root,
            opacity,
        );
    }

    // The edge the editor is proposing, drawn through the call the wired ones
    // go through and typed from its source the same way — because what is being
    // promised is the edge itself. The graph is not touched to draw it, so
    // nothing re-settles and nothing moves while the far end is walked from
    // anchor to anchor; only agreeing to it moves the picture.
    //
    // It blinks on the caret's own clock, through the `CaretBlink` the caret
    // faces wear. That rhythm is taken from absolute elapsed time, so the
    // rebuild each step of the draft costs does not restart it — the draft goes
    // on blinking evenly while it is being aimed.
    if let Some((from, to)) = drafted {
        // An end with no world position is an end inside a volume the grading
        // has closed over, and a ribbon into a closed box would say something
        // that cannot be looked at. The same `continue` the wired edges take,
        // for the same reason — and the case a draft aimed at nothing falls
        // into as well, which is the Output asked to reach a program that holds
        // nothing else.
        if let (Some(&from_world), Some(&to_world)) = (
            anchor_world_positions.get(&from),
            anchor_world_positions.get(&to),
        ) {
            let opacity = edge::StrandOpacity {
                start: anchor_opacity.get(&from).copied().unwrap_or(1.0),
                end: anchor_opacity.get(&to).copied().unwrap_or(1.0),
            };
            let draft_root = commands
                .spawn((
                    DraftEdge,
                    Transform::IDENTITY,
                    Visibility::Inherited,
                    CaretBlink,
                    SceneEntity,
                ))
                .id();
            spawn_edge_strands(
                &mut commands,
                &mut meshes,
                &mut materials_edge,
                &flat_graph,
                &state.function_declarations,
                &known,
                &from,
                &to,
                from_world,
                to_world,
                draft_root,
                opacity,
            );
        }
    }

    // A link is the same substance as an edge — same ribbon, same taper between
    // band and line — so these passes share everything but the table they read
    // from.
    spawn_match_links(
        &mut commands,
        &mut meshes,
        &mut materials_edge,
        &state,
        &flat_graph,
        &known,
        &anchor_world_positions,
        &anchor_opacity,
        &declared_band_positions,
        &grading,
    );
    spawn_cast_links(
        &mut commands,
        &mut meshes,
        &mut materials_edge,
        &state,
        &flat_graph,
        &known,
        &anchor_world_positions,
        &declared_band_positions,
        &grading,
    );

    // Which volume gets its grid lines and the white outline. Baked in at spawn
    // so a rebuild never shows a frame without them; `update_grid_material`
    // keeps it in step between rebuilds, through the same `SurfaceFocus::of`.
    // Two paths, because lines and outline may part inside a Match's envelope.
    let caret_path = state.scope_of_caret(&pick).map(|scope| scope.path);
    let standing_in = graded_caret_path(&state, &pick);
    let marking = !screenshot.active();
    for walked_graph in state.root_graph().walk_all_graphs() {
        let Some(bounds) = walked_graph.layout_graph.grid_bounds() else {
            continue;
        };
        // A volume inside one already drawn as a solid body is not reached at
        // all, its own box included. A sealed volume itself still is — the box
        // is the whole of what is left of it, and `spawn_volume_surfaces` leaves
        // out the four surfaces once nothing of the volume survives.
        if grading.dropped(&walked_graph.context) {
            // Blocked, for the reason `spawn_volume_surfaces` gives at its own
            // guard. Reachable outside a sealed ancestor too: the second arm of
            // `Lod::dropped` fires one level inside a scope that is still
            // drawn, so this leaves a hole in a floor the pointer can otherwise
            // reach straight through.
            let dropped_offset = walked_graph.extra_offset;
            pick_index.blocked.push(PickVolume {
                min: bounds.min + dropped_offset,
                max: bounds.max + dropped_offset,
            });
            continue;
        }
        let offset = walked_graph.extra_offset;
        // Collect multi-cell node footprints in this LayoutGraph and convert
        // to world-space XZ rects. Fed to the grid shader to suppress
        // interior grid lines inside merged fields.
        //
        // A Match is one of those too, through its envelope: `node_footprint`
        // answers with `match_footprint`, which reaches over every arm. The
        // envelope stands on this floor as a volume of its own — its own four
        // surfaces, its arms' volumes inside — so the floor under it merges into
        // one field the way it does under a node, rather than drawing a lattice
        // underneath a volume that frames itself. Every nested volume is an arm
        // of some Match, so the envelopes are the whole of what stands here.
        let mut footprints = [Vec4::ZERO; grid::MAX_FOOTPRINTS];
        let mut footprint_count: u32 = 0;
        for id in walked_graph.layout_graph.layout_nodes.keys() {
            let Some(fp) = walked_graph.layout_graph.node_footprint(id) else {
                continue;
            };
            if (fp.max.x - fp.min.x) == 0 && (fp.max.z - fp.min.z) == 0 {
                continue;
            }
            if (footprint_count as usize) >= grid::MAX_FOOTPRINTS {
                warn!(
                    "grid: more than {} footprints in one graph; truncating",
                    grid::MAX_FOOTPRINTS
                );
                break;
            }
            let (fp_lo, fp_hi) = render::layout_range_to_world(
                (fp.min + offset).as_vec3(),
                (fp.max + offset).as_vec3(),
                0.0,
            );
            footprints[footprint_count as usize] = Vec4::new(fp_lo.x, fp_lo.z, fp_hi.x, fp_hi.z);
            footprint_count += 1;
        }

        spawn_volume_surfaces(
            &mut commands,
            &mut meshes,
            &mut materials_grid,
            &mut materials,
            bounds.min,
            bounds.max,
            offset,
            grading.surface(&walked_graph.context),
            grading.tone(&walked_graph.context),
            grading.shell_color(&walked_graph.context),
            fog_origin,
            VolumeKind::Scope(ScopeSurfaces {
                scope: ScopeGridEntity {
                    context: walked_graph.context.clone(),
                },
                focus: SurfaceFocus::of(
                    &walked_graph.context,
                    caret_path.as_deref(),
                    standing_in.as_deref(),
                    marking,
                ),
                footprints,
                footprint_count,
            }),
            &mut pick_index,
        );

        // Every Match standing in this scope, as the volume its arms nest in.
        // Graded one wall further in than the scope, under the scope's path
        // with the Match's id appended — the same path `lod::Lod` reads an arm
        // behind, so the Match's walls fall between the scope's and the arms'.
        for id in walked_graph.layout_graph.layout_nodes.keys() {
            if !matches!(
                walked_graph.layout_graph.graph.nodes.get(id),
                Some(model::node::ENode::Match { .. })
            ) {
                continue;
            }
            let Some(envelope) = walked_graph.layout_graph.match_footprint(id) else {
                continue;
            };
            let context: Vec<model::node::Id> = walked_graph
                .context
                .iter()
                .cloned()
                .chain(std::iter::once(id.clone()))
                .collect();
            if grading.dropped(&context) {
                continue;
            }
            spawn_volume_surfaces(
                &mut commands,
                &mut meshes,
                &mut materials_grid,
                &mut materials,
                envelope.min,
                envelope.max,
                offset,
                grading.surface(&context),
                grading.tone(&context),
                grading.shell_color(&context),
                fog_origin,
                VolumeKind::Match(SurfaceFocus::of(
                    &context,
                    caret_path.as_deref(),
                    standing_in.as_deref(),
                    marking,
                )),
                &mut pick_index,
            );
        }
    }

    // Selection caret, enclosing the addressed cell volume from the caret
    // address to address + (1,1,1). Rebuild-driven, like every other scene
    // entity — caret moves and mode switches already flag a rebuild.
    //
    // It shows which mode it is in: NORMAL outlines the cell, INSERT fills the
    // two faces the next insert would open along and blinks like a text caret.
    //
    // In screenshot mode there is none. It is the editor pointing at the
    // program, and pointing is the one thing that mode is for leaving out — so
    // it is not spawned rather than hidden, the way every other scene entity
    // that is not wanted simply is not built.
    match *editor_mode {
        _ if screenshot.active() => {}
        // `Evaluate` for the match's sake only: the resource never holds it
        // (`mode_now`), and a run draws the caret NORMAL draws.
        EditorMode::Normal | EditorMode::Evaluate => {
            for edge in render::cell_caret_edges(pick.selected_pos.as_vec3()) {
                commands.spawn((
                    Mesh3d(meshes.add(edge.mesh)),
                    MeshMaterial3d(materials.add(edge.material)),
                    edge.transform,
                    SceneEntity,
                ));
            }
        }
        EditorMode::Insert => {
            for face in render::cell_caret_faces(pick.selected_pos.as_vec3()) {
                commands.spawn((
                    Mesh3d(meshes.add(face.mesh)),
                    MeshMaterial3d(materials.add(face.material)),
                    face.transform,
                    CaretBlink,
                    SceneEntity,
                ));
            }
        }
    }

    /*
    // Translucent Z-planes for ternary branches (thin cuboids facing Z)
    let z_levels: std::collections::HashSet<i32> = state
        .nodes
        .iter()
        .map(|n| (n.pos.z * 10.0) as i32)
        .filter(|z| z.abs() > 1)
        .collect();

    let plane_mesh = meshes.add(Cuboid::new(14.0, 16.0, 0.005));
    for z_int in z_levels {
        let z = z_int as f32 / 10.0;
        let color = if z > 0.0 {
            Color::srgba(0.29, 0.87, 0.50, 0.04)
        } else {
            Color::srgba(0.973, 0.443, 0.443, 0.04)
        };
        let mat = materials.add(StandardMaterial {
            base_color: color,
            unlit: true,
            alpha_mode: AlphaMode::Blend,
            cull_mode: None,
            ..default()
        });
        commands.spawn((
            PbrBundle {
                mesh: plane_mesh.clone(),
                material: mat,
                transform: Transform::from_xyz(0.0, 0.0, z),
                ..default()
            },
            SceneEntity,
        ));
    }
    */
}

/// The top edge: the two actions that are about the document rather than about
/// the graph, and the name of the thing they belong to.
///
/// Both wear `EditorChrome` on their container and not on their parts — the
/// system that writes that `display` blanks every carrier it finds, so a part
/// that carried it too would be a second writer on the same node.
fn spawn_ui(mut commands: Commands, ui_font: Res<UiFont>) {
    commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                top: Val::Px(12.0),
                left: Val::Px(12.0),
                flex_direction: FlexDirection::Row,
                column_gap: Val::Px(8.0),
                ..default()
            },
            EditorChrome,
        ))
        .with_children(|row| {
            row.spawn((
                Button,
                chrome_button_node(),
                BackgroundColor(CONTROL_REST),
                NewButton,
            ))
            .with_children(|b| {
                b.spawn((
                    Text::new("New"),
                    text_font(&ui_font.0, 14.0),
                    TextColor(INK_BRIGHT),
                ));
            });
            row.spawn((
                Button,
                chrome_button_node(),
                BackgroundColor(CONTROL_REST),
                ExamplesButton,
            ))
            .with_children(|b| {
                b.spawn((
                    Text::new("Examples"),
                    text_font(&ui_font.0, 14.0),
                    TextColor(INK_BRIGHT),
                ));
            });
        });

    // Centred by a full-width row rather than by a guessed offset, so it stays
    // centred as the window resizes. The same arrangement the mode toggle has.
    commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                top: Val::Px(14.0),
                left: Val::Px(0.0),
                right: Val::Px(0.0),
                flex_direction: FlexDirection::Row,
                justify_content: JustifyContent::Center,
                ..default()
            },
            EditorChrome,
        ))
        .with_children(|row| {
            row.spawn((
                Text::new("SemGrid Prototype"),
                text_font(&ui_font.0, 18.0),
                TextColor(Color::srgb(0.95, 0.95, 1.0)),
            ));
        });
}

/// The shape of a button that stands on the scene rather than inside a panel:
/// the same padding and radius `modal_button` has, without the margin a
/// button in a row of buttons needs — the row here sets its own gap.
fn chrome_button_node() -> Node {
    Node {
        padding: UiRect::axes(Val::Px(14.0), Val::Px(8.0)),
        border_radius: BorderRadius::all(Val::Px(6.0)),
        ..default()
    }
}

/// What a control on the scene rests in, and what it turns under the pointer.
///
/// This pair was the de-facto theme long before it had a name — the resting
/// fill alone stood as a literal in eleven places. Named here because
/// `paint_hover` has to say it once, and a colour that eleven sites agree on
/// by coincidence is a colour that will one day disagree.
const CONTROL_REST: Color = Color::srgba(0.16, 0.16, 0.22, 0.9);
const CONTROL_HOT: Color = Color::srgba(0.2, 0.2, 0.3, 0.95);
/// A button inside a modal sits on the modal's own backdrop rather than on the
/// scene, so it rests and lifts a shade brighter to keep the same contrast.
const MODAL_REST: Color = Color::srgba(0.18, 0.18, 0.28, 0.95);
const MODAL_HOT: Color = Color::srgba(0.25, 0.25, 0.35, 0.95);
/// What a row of a list turns under the pointer. A row rests invisible — the
/// panel behind it is its colour — so only the lit half is worth a name.
const ROW_HOT: Color = Color::srgba(0.2, 0.2, 0.3, 0.95);
/// Nothing at all, spelt as a colour. A row's resting fill, and the one value
/// that would read as a mistake written as `srgba(0.0, 0.0, 0.0, 0.0)`.
const FILL_NONE: Color = Color::srgba(0.0, 0.0, 0.0, 0.0);

/// What a control that is on screen but cannot be used is filled and written
/// in. Being switched off outranks the pointer, which is why this pair is not
/// part of `HoverFill`: a control with a state needs one writer deciding the
/// state and the pointer together, and that is what `sync_chrome_buttons` and
/// `update_step_button_visuals` are.
const CONTROL_OFF: Color = Color::srgba(0.10, 0.10, 0.13, 0.9);
const INK_OFF: Color = Color::srgb(0.35, 0.35, 0.4);

/// The three inks, dimmest first: a label at rest beside a lit one, a label
/// that is the point of its button, and a label under the pointer.
const INK_DIM: Color = Color::srgb(0.6, 0.6, 0.7);
const INK_BRIGHT: Color = Color::srgb(0.85, 0.85, 0.9);
const INK_HOT: Color = Color::srgb(1.0, 1.0, 1.0);

/// What a control is filled with, by whether the pointer stands on it.
///
/// A component carrying two colours rather than two constants inside the
/// system, because the same painter has to serve a bar button that rests
/// opaque and a list row that rests invisible, and what separates those is two
/// colours and nothing else.
///
/// **Only for controls whose look depends on nothing but the pointer.**
/// `update_step_button_visuals` and `sync_mode_toggles` decide a fill from a
/// state *and* the pointer, in one writer each, and say why. Hanging this on
/// their nodes would put a second writer on the same colour, and the two would
/// take turns — which is the arrangement those two systems were written to end.
#[derive(Component, Clone, Copy)]
struct HoverFill {
    rest: Color,
    hot: Color,
}

/// The same for the text under it, and separate from it on purpose: a row
/// whose ink says something of its own — a severity, a greyed-out suggestion,
/// a set of tallies in three colours — keeps its ink and takes only the fill.
#[derive(Component, Clone, Copy)]
struct HoverInk {
    rest: Color,
    hot: Color,
}

/// Paint every `HoverFill` by where the pointer is.
///
/// `Pressed` reads as `Hovered` and not as a third look: the press is already
/// answered by whatever the button does, and a control that darkened for the
/// duration of a click would be reporting the click twice.
///
/// The ink goes to *every* child that has one rather than to `children[0]`.
/// That is what lets the checkbox share this system — its first child is the
/// swatch, which has no `TextColor` at all — and it is why a control may hold
/// one label or two without the painter being told which.
///
/// Nothing is ordered around this. `Interaction` is written in `PreUpdate`, so
/// a row spawned during `Update` is at `None` for the rest of its first frame
/// and takes its colour the moment the focus pass first sees it.
fn paint_hover(
    mut control_q: Query<
        (
            &Interaction,
            &HoverFill,
            &mut BackgroundColor,
            Option<&HoverInk>,
            Option<&Children>,
        ),
        Changed<Interaction>,
    >,
    mut ink_q: Query<&mut TextColor>,
) {
    for (interaction, fill, mut bg, ink, children) in control_q.iter_mut() {
        let hot = matches!(*interaction, Interaction::Hovered | Interaction::Pressed);
        let wanted = if hot { fill.hot } else { fill.rest };
        if bg.0 != wanted {
            bg.0 = wanted;
        }
        let (Some(ink), Some(children)) = (ink, children) else {
            continue;
        };
        let wanted = if hot { ink.hot } else { ink.rest };
        for child in children.iter() {
            let Ok(mut color) = ink_q.get_mut(child) else {
                continue;
            };
            if color.0 != wanted {
                color.0 = wanted;
            }
        }
    }
}

/// Marker on the bottom-right box that holds the problem list and the run
/// controls. It owns nothing but the frame; the two zones inside it are their
/// own nodes.
#[derive(Component)]
struct RunPanel;

/// The box's frame at rest. Named because two places draw it: the spawn, and
/// the alarm putting it back (`paint_diagnostics_alarm`).
const RUN_PANEL_BORDER: Color = Color::srgb(0.25, 0.25, 0.4);

/// The rule between the two zones. Shown only while there is a list above it.
#[derive(Component)]
struct RunPanelRule;

/// What the screen shows: one of the three projections, or nothing of the
/// editor at all.
///
/// These four used to be one control together with the camera mode, on the
/// argument that the user is choosing "what the screen shows" and that the
/// camera belongs in that list. It held until the two answers had to differ:
/// rotating freely and projecting in parallel are both reasonable and were
/// unreachable together, because one entry decided both. So the question is
/// two questions now, and `CameraEntry` is the other.
///
/// `Screenshot` stays here rather than moving out with the camera. It is not a
/// projection either, but it is the same kind of statement — what is left
/// standing on the screen — and it has nothing to do with who steers.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ViewEntry {
    /// The oblique picture with the convergence eased in. The default.
    Default,
    /// The oblique picture, parallel. The one the layout is specified in.
    Orthographic,
    /// A real camera's perspective, from the angle the oblique shear implies.
    /// The one view that also turns the camera, and the reason is in
    /// `camera::view_angles`.
    Perspective,
    /// Everything the editor draws about itself, gone. Not a way of looking at
    /// the program so much as a way of looking at nothing else.
    Screenshot,
}

impl ViewEntry {
    const ALL: [ViewEntry; 4] = [
        ViewEntry::Default,
        ViewEntry::Orthographic,
        ViewEntry::Perspective,
        ViewEntry::Screenshot,
    ];

    fn label(self) -> &'static str {
        match self {
            ViewEntry::Default => "Default",
            ViewEntry::Orthographic => "Orthographic",
            ViewEntry::Perspective => "Perspective",
            ViewEntry::Screenshot => "Screenshot",
        }
    }

    /// The projection this entry stands for. `Screenshot` stands for none —
    /// it leaves the camera exactly where it is.
    fn projection(self) -> Option<camera::ViewProjection> {
        match self {
            ViewEntry::Default => Some(camera::ViewProjection::Default),
            ViewEntry::Orthographic => Some(camera::ViewProjection::Orthographic),
            ViewEntry::Perspective => Some(camera::ViewProjection::Perspective),
            ViewEntry::Screenshot => None,
        }
    }
}

/// Who steers the camera.
///
/// Two purposes rather than two settings: `Bound` keeps the camera on the caret
/// and the graph in reach, `Explore` hands the camera to the mouse and takes
/// the graph away. The second half of that is not a side effect — a graph that
/// changed under a freely flying camera would be a change nobody saw happen.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CameraEntry {
    /// The camera follows the caret. Editing is what this mode is for.
    Bound,
    /// Orbit, pan and zoom by hand — and with the mouse busy steering, the
    /// graph is read-only.
    Explore,
}

impl CameraEntry {
    const ALL: [CameraEntry; 2] = [CameraEntry::Bound, CameraEntry::Explore];

    fn label(self) -> &'static str {
        match self {
            CameraEntry::Bound => "Bound",
            CameraEntry::Explore => "Explore",
        }
    }

    fn mode(self) -> camera::CameraMode {
        match self {
            CameraEntry::Bound => camera::CameraMode::Bound,
            CameraEntry::Explore => camera::CameraMode::Free,
        }
    }
}

/// Which entry the live state *is*, read rather than remembered.
///
/// Nothing stores the selection, and that is what makes the screenshot mode
/// return by itself: it never touches the camera, so the moment
/// `end_screenshot_mode` clears `entered_at` the answer falls back to whatever
/// the camera was already doing. A remembered selection would have to be put
/// back by hand, and would be wrong the first time something else moved it.
fn view_entry(orbit: &camera::OrbitCamera, screenshot: &ScreenshotMode) -> ViewEntry {
    if screenshot.active() {
        return ViewEntry::Screenshot;
    }
    match orbit.view {
        camera::ViewProjection::Default => ViewEntry::Default,
        camera::ViewProjection::Orthographic => ViewEntry::Orthographic,
        camera::ViewProjection::Perspective => ViewEntry::Perspective,
    }
}

/// The same for the other question, and derived for the same reason.
///
/// Unlike the view, this one has nothing that overrides it: the screenshot
/// mode hides the chrome and leaves the camera to whoever had it.
fn camera_entry(orbit: &camera::OrbitCamera) -> CameraEntry {
    match orbit.mode {
        camera::CameraMode::Bound => CameraEntry::Bound,
        camera::CameraMode::Free => CameraEntry::Explore,
    }
}

/// Which list, if either, is unfolded.
///
/// One resource for two menus rather than a flag each, and that is what makes
/// the awkward case disappear: with two flags, opening the second list while
/// the first stands open leaves both open and overlapping, and each handler
/// would have to know about the other to prevent it. A single answer to "which
/// one" cannot represent the broken state at all.
#[derive(Resource, Default, Clone, Copy, PartialEq, Eq)]
enum MenuOpen {
    #[default]
    None,
    Camera,
    View,
}

/// The row at the bottom-left holding the two menus and the three checkboxes
/// beside them. Wears `EditorChrome` for everything in it.
#[derive(Component)]
struct ViewBar;

/// The button that opens the view list, and shows what is chosen.
#[derive(Component)]
struct ViewMenuButton;

/// The text inside that button, which is what a sync writes.
#[derive(Component)]
struct ViewMenuLabel;

/// The list itself. Carried so a click on its own padding does not read as a
/// click somewhere else and fold it.
#[derive(Component)]
struct ViewMenuPopup;

/// On every node the view list is built from, so the sweep that clears it
/// cannot reach anything else — the camera list least of all, since that one
/// is built the same way and would go with it.
#[derive(Component)]
struct ViewMenuEntity;

/// One row of the view list.
#[derive(Component)]
struct ViewMenuOption(ViewEntry);

/// The same five, for the camera list. Separate types rather than one generic
/// marker because `trigger_q.single()` has to find exactly one button, and a
/// shared marker would make it find two and silently open neither.
#[derive(Component)]
struct CameraMenuButton;

#[derive(Component)]
struct CameraMenuLabel;

#[derive(Component)]
struct CameraMenuPopup;

#[derive(Component)]
struct CameraMenuEntity;

/// One row of the camera list.
#[derive(Component)]
struct CameraMenuOption(CameraEntry);

/// Go to a view.
///
/// Three of the four are projections and the fourth is the screenshot mode,
/// which is not a camera state at all and returns before touching one.
///
/// The camera is turned with the view, but only in the bound mode. The two
/// oblique views look straight down the depth axis; the perspective has no
/// shear to carry the third axis, so it has to be looked at from where the
/// shear implies a viewer stands, or the depth folds into a point. In the free
/// mode the angles are the user's and nothing here takes them back.
#[allow(clippy::too_many_arguments)]
fn apply_view_entry(
    entry: ViewEntry,
    orbit: &mut camera::OrbitCamera,
    tween: &mut camera::CameraTween,
    screenshot: &mut ScreenshotMode,
    rebuild: &mut NeedsRebuild,
    height: f32,
    caret: Vec3,
    now: f32,
) {
    let Some(projection) = entry.projection() else {
        // Not a camera state: the camera is left exactly where it is, and the
        // rebuild is for the caret, which goes away by not being spawned.
        screenshot.entered_at = Some(now);
        rebuild.0 = true;
        return;
    };
    if orbit.view == projection {
        return;
    }
    // The field of view that keeps the picture the size it already is, worked
    // out before the view changes and from the standoff that is still in
    // force. It belongs to the perspective from then on and nothing recomputes
    // it — the same handover the free camera gets.
    //
    // Only from the bound camera. The free one already draws every view with
    // `free_fov`, so its lens is the one in force and re-deriving it from the
    // scale setting would throw away whatever the wheel has done since.
    if projection == camera::ViewProjection::Perspective
        && orbit.mode == camera::CameraMode::Bound
    {
        orbit.free_fov = camera::matched_fov(orbit.cell_pixels, orbit.radius, height);
    }
    orbit.view = projection;
    if orbit.mode != camera::CameraMode::Bound {
        return;
    }
    let (theta, phi) = camera::view_angles(projection);
    let radius = match projection {
        // The parallel picture is indifferent to the standoff and the shallow
        // one derives its convergence from it, so both want the bound radius.
        // The perspective keeps the one it had, which is what the field of
        // view above was just matched to.
        camera::ViewProjection::Perspective => orbit.radius,
        _ => camera::bound_radius(&*orbit, height),
    };
    tween.to_view(&*orbit, theta, phi, radius, caret);
}

/// Hand the camera over, or take it back.
///
/// Going free keeps the picture the size it is and stops following the caret.
/// It cannot keep it *exactly*: the oblique views fake their viewpoint with a
/// shear that is only true for the bound orientation, and a camera that can be
/// turned has to drop it. So the shear fades out while the camera turns to
/// where the shear was pretending to stand — on the same clock and the same
/// curve, so the two very nearly cancel. The perspective view already stands
/// there unsheared and has nothing to travel to.
///
/// Coming back is a journey to where the current view says the camera belongs,
/// and it leaves the scale setting alone.
///
/// The read-only half of `Explore` is not here: it is a question asked of the
/// mode by `exploring`, so there is one answer and not a second flag to keep
/// in step.
fn apply_camera_entry(
    entry: CameraEntry,
    orbit: &mut camera::OrbitCamera,
    tween: &mut camera::CameraTween,
    height: f32,
    caret: Vec3,
) {
    let wanted = entry.mode();
    if orbit.mode == wanted {
        return;
    }
    orbit.mode = wanted;
    match wanted {
        // The perspective view is already a free camera's picture; only the
        // leash is off.
        camera::CameraMode::Free if orbit.view == camera::ViewProjection::Perspective => {
            tween.cancel()
        }
        camera::CameraMode::Free => {
            // The lens that keeps the caret's plane the size it is, fixed at
            // handover. Not while the way back is still fading out: the free
            // share of the picture is still drawn with the old lens then, and
            // keeping it is what keeps the turnaround smooth.
            if orbit.free_blend <= 0.0 {
                orbit.free_fov = camera::matched_fov(orbit.cell_pixels, orbit.radius, height);
            }
            let (theta, phi) = camera::oblique_view_angles();
            tween.to_view(&*orbit, theta, phi, orbit.radius, orbit.target);
        }
        camera::CameraMode::Bound => {
            let (theta, phi) = camera::view_angles(orbit.view);
            let radius = match orbit.view {
                camera::ViewProjection::Perspective => orbit.radius,
                _ => camera::bound_radius(&*orbit, height),
            };
            tween.to_view(&*orbit, theta, phi, radius, caret);
        }
    }
}

/// The trigger, a row of options, and folding the list again.
///
/// Folding on a click elsewhere is the pattern `text_input_focus` uses, and it
/// needs the same care: Bevy marks only the topmost node `Pressed`, so a press
/// on a row leaves the trigger and the list itself at `None`. Everything that
/// counts as "inside" is therefore asked before the fall-through, and each of
/// the three answers returns rather than dropping into the next.
///
/// Both menus are folded through one resource, so a press on the other menu's
/// trigger is not a case this has to know about: that handler writes `Camera`
/// where this one wrote `View`, and the list that was open simply is not any
/// more.
#[allow(clippy::too_many_arguments)]
fn handle_view_menu_click(
    trigger_q: Query<&Interaction, (Changed<Interaction>, With<ViewMenuButton>)>,
    popup_q: Query<&Interaction, (Changed<Interaction>, With<ViewMenuPopup>)>,
    option_q: Query<(&Interaction, &ViewMenuOption), Changed<Interaction>>,
    mouse: Res<ButtonInput<MouseButton>>,
    windows: Query<&Window>,
    pick: Res<PickState>,
    time: Res<Time>,
    mut open: ResMut<MenuOpen>,
    mut orbit: ResMut<camera::OrbitCamera>,
    mut tween: ResMut<camera::CameraTween>,
    mut screenshot: ResMut<ScreenshotMode>,
    mut rebuild: ResMut<NeedsRebuild>,
) {
    if let Some(entry) = option_q
        .iter()
        .find(|(interaction, _)| **interaction == Interaction::Pressed)
        .map(|(_, option)| option.0)
    {
        let height = windows
            .single()
            .map(|window| window.height())
            .unwrap_or(1080.0);
        apply_view_entry(
            entry,
            &mut orbit,
            &mut tween,
            &mut screenshot,
            &mut rebuild,
            height,
            render::cell_center_world(pick.selected_pos),
            time.elapsed_secs(),
        );
        *open = MenuOpen::None;
        return;
    }
    if trigger_q.iter().any(|i| *i == Interaction::Pressed) {
        *open = if *open == MenuOpen::View {
            MenuOpen::None
        } else {
            MenuOpen::View
        };
        return;
    }
    // The list's own padding is inside it, and a press there is not a press
    // somewhere else.
    if popup_q.iter().any(|i| *i == Interaction::Pressed) {
        return;
    }
    if *open == MenuOpen::View && mouse.just_pressed(MouseButton::Left) {
        *open = MenuOpen::None;
    }
}

/// The same three questions for the camera list.
///
/// Handing the camera to the mouse also takes the graph away, and taking it
/// away has to be tidy: `leave_insert_mode` is what ends INSERT, drops what
/// was typed, tears down a draft by either hand and unmakes a node that was
/// still owed a property. Without it a half-built node would stand in a graph
/// nothing can finish, and `sync_prompt_seed` would delete it on the next
/// caret move — quietly, in a mode that promised to change nothing.
///
/// A New question or the Examples list may stand across the switch: both
/// replace the graph rather than edit it, and both answer in `Explore` too.
#[allow(clippy::too_many_arguments)]
fn handle_camera_menu_click(
    trigger_q: Query<&Interaction, (Changed<Interaction>, With<CameraMenuButton>)>,
    popup_q: Query<&Interaction, (Changed<Interaction>, With<CameraMenuPopup>)>,
    option_q: Query<(&Interaction, &CameraMenuOption), Changed<Interaction>>,
    mouse: Res<ButtonInput<MouseButton>>,
    windows: Query<&Window>,
    mut open: ResMut<MenuOpen>,
    mut orbit: ResMut<camera::OrbitCamera>,
    mut tween: ResMut<camera::CameraTween>,
    mut state: ResMut<GraphState>,
    mut pick: ResMut<PickState>,
    mut prompt: ResMut<InsertPrompt>,
    mut pending: ResMut<PendingNode>,
    mut draft: ResMut<DraftState>,
    mut mode: ResMut<EditorMode>,
    mut rebuild: ResMut<NeedsRebuild>,
) {
    if let Some(entry) = option_q
        .iter()
        .find(|(interaction, _)| **interaction == Interaction::Pressed)
        .map(|(_, option)| option.0)
    {
        if entry == CameraEntry::Explore {
            leave_insert_mode(
                &mut state,
                &mut pick,
                &mut prompt,
                &mut pending,
                &mut draft,
                &mut mode,
                &mut rebuild,
            );
        }
        let height = windows
            .single()
            .map(|window| window.height())
            .unwrap_or(1080.0);
        apply_camera_entry(
            entry,
            &mut orbit,
            &mut tween,
            height,
            render::cell_center_world(pick.selected_pos),
        );
        *open = MenuOpen::None;
        return;
    }
    if trigger_q.iter().any(|i| *i == Interaction::Pressed) {
        *open = if *open == MenuOpen::Camera {
            MenuOpen::None
        } else {
            MenuOpen::Camera
        };
        return;
    }
    if popup_q.iter().any(|i| *i == Interaction::Pressed) {
        return;
    }
    if *open == MenuOpen::Camera && mouse.just_pressed(MouseButton::Left) {
        *open = MenuOpen::None;
    }
}

/// The node a menu's list stands in.
///
/// A child of the trigger, opening upward — the bar sits on the bottom edge
/// and there is no room below it.
fn menu_popup_node() -> Node {
    Node {
        position_type: PositionType::Absolute,
        left: Val::Px(0.0),
        bottom: Val::Percent(100.0),
        margin: UiRect::bottom(Val::Px(6.0)),
        min_width: Val::Percent(100.0),
        flex_direction: FlexDirection::Column,
        padding: UiRect::all(Val::Px(2.0)),
        border_radius: BorderRadius::all(Val::Px(4.0)),
        border: UiRect::all(Val::Px(1.0)),
        ..default()
    }
}

/// The look of one row, and the ink its text takes.
///
/// The chosen row rests lit, so its hover has to lift from *there* rather than
/// from nothing: a painter that sent it back to transparent would unchoose it
/// on the way out.
fn menu_row_look(chosen: bool) -> (impl Bundle, Color) {
    let rest = if chosen { ROW_HOT } else { FILL_NONE };
    let ink_rest = if chosen { INK_BRIGHT } else { INK_DIM };
    (
        (
            Node {
                padding: UiRect::axes(Val::Px(8.0), Val::Px(4.0)),
                border_radius: BorderRadius::all(Val::Px(3.0)),
                ..default()
            },
            BackgroundColor(rest),
            HoverFill {
                rest,
                hot: if chosen {
                    Color::srgba(0.26, 0.26, 0.36, 0.95)
                } else {
                    ROW_HOT
                },
            },
            HoverInk {
                rest: ink_rest,
                hot: INK_BRIGHT,
            },
            Button,
        ),
        ink_rest,
    )
}

/// Write the trigger's caption, and build or clear the list.
///
/// The list is a despawned subtree rather than a node whose `display` is
/// toggled, and that is not a style choice: `sync_editor_chrome` writes
/// `Display::Flex` on every `EditorChrome` node whenever a modal closes, so a
/// folded list that wore the marker would be torn open by something that knows
/// nothing about it. Under a trigger that wears it, a subtree that is simply
/// not there cannot be revealed. `PlayerControls` holds its row the same way.
fn sync_view_menu(
    mut commands: Commands,
    open: Res<MenuOpen>,
    orbit: Res<camera::OrbitCamera>,
    screenshot: Res<ScreenshotMode>,
    ui_font: Res<UiFont>,
    trigger_q: Query<Entity, With<ViewMenuButton>>,
    content_q: Query<Entity, With<ViewMenuEntity>>,
    mut label_q: Query<&mut Text, With<ViewMenuLabel>>,
    mut cache: Local<Option<(bool, ViewEntry)>>,
) {
    let current = view_entry(&orbit, &screenshot);
    let caption = format!("View: {} \u{25BE}", current.label());
    for mut text in label_q.iter_mut() {
        if text.0 != caption {
            text.0 = caption.clone();
        }
    }

    // Whether this list is unfolded, and which row is lit. `ViewEntry` is
    // `PartialEq` but not `Hash`, which is all a latch needs.
    let unfolded = *open == MenuOpen::View;
    let fp = (unfolded, current);
    if *cache == Some(fp) {
        return;
    }
    *cache = Some(fp);

    for e in content_q.iter() {
        commands.entity(e).despawn();
    }
    if !unfolded {
        return;
    }
    let Ok(trigger) = trigger_q.single() else {
        return;
    };
    let font = ui_font.0.clone();
    commands.entity(trigger).with_children(|parent| {
        parent
            .spawn((
                menu_popup_node(),
                BackgroundColor(Color::srgba(0.08, 0.08, 0.14, 0.98)),
                BorderColor::all(Color::srgb(0.25, 0.25, 0.4)),
                // Above everything that stacks by spawn order — the run panel
                // is drawn after this one and would otherwise cover it — and
                // well below the modals, which own the screen outright at 50.
                GlobalZIndex(10),
                Button,
                ViewMenuPopup,
                ViewMenuEntity,
            ))
            .with_children(|list| {
                for entry in ViewEntry::ALL {
                    let (look, ink) = menu_row_look(entry == current);
                    list.spawn((look, ViewMenuOption(entry), ViewMenuEntity))
                        .with_children(|row| {
                            row.spawn((
                                Text::new(entry.label()),
                                text_font(&font, 14.0),
                                TextColor(ink),
                            ));
                        });
                }
            });
    });
}

/// The same, for the camera list.
fn sync_camera_menu(
    mut commands: Commands,
    open: Res<MenuOpen>,
    orbit: Res<camera::OrbitCamera>,
    ui_font: Res<UiFont>,
    trigger_q: Query<Entity, With<CameraMenuButton>>,
    content_q: Query<Entity, With<CameraMenuEntity>>,
    mut label_q: Query<&mut Text, With<CameraMenuLabel>>,
    mut cache: Local<Option<(bool, CameraEntry)>>,
) {
    let current = camera_entry(&orbit);
    let caption = format!("Camera: {} \u{25BE}", current.label());
    for mut text in label_q.iter_mut() {
        if text.0 != caption {
            text.0 = caption.clone();
        }
    }

    let unfolded = *open == MenuOpen::Camera;
    let fp = (unfolded, current);
    if *cache == Some(fp) {
        return;
    }
    *cache = Some(fp);

    for e in content_q.iter() {
        commands.entity(e).despawn();
    }
    if !unfolded {
        return;
    }
    let Ok(trigger) = trigger_q.single() else {
        return;
    };
    let font = ui_font.0.clone();
    commands.entity(trigger).with_children(|parent| {
        parent
            .spawn((
                menu_popup_node(),
                BackgroundColor(Color::srgba(0.08, 0.08, 0.14, 0.98)),
                BorderColor::all(Color::srgb(0.25, 0.25, 0.4)),
                GlobalZIndex(10),
                Button,
                CameraMenuPopup,
                CameraMenuEntity,
            ))
            .with_children(|list| {
                for entry in CameraEntry::ALL {
                    let (look, ink) = menu_row_look(entry == current);
                    list.spawn((look, CameraMenuOption(entry), CameraMenuEntity))
                        .with_children(|row| {
                            row.spawn((
                                Text::new(entry.label()),
                                text_font(&font, 14.0),
                                TextColor(ink),
                            ));
                        });
                }
            });
    });
}

fn spawn_view_bar(mut commands: Commands, ui_font: Res<UiFont>) {
    let font = ui_font.0.clone();
    commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                left: Val::Px(12.0),
                bottom: Val::Px(BOTTOM_CHROME_MARGIN),
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                column_gap: Val::Px(8.0),
                ..default()
            },
            ViewBar,
            EditorChrome,
        ))
        .with_children(|bar| {
            let trigger = || {
                (
                    Button,
                    Node {
                        padding: UiRect::axes(Val::Px(14.0), Val::Px(8.0)),
                        border_radius: BorderRadius::all(Val::Px(6.0)),
                        ..default()
                    },
                    BackgroundColor(CONTROL_REST),
                    HoverFill {
                        rest: CONTROL_REST,
                        hot: CONTROL_HOT,
                    },
                    HoverInk {
                        rest: INK_DIM,
                        hot: INK_BRIGHT,
                    },
                )
            };
            // Who steers first, then what is drawn: the camera decides whether
            // the graph can be touched at all, which is the larger of the two
            // answers.
            bar.spawn((trigger(), CameraMenuButton))
                .with_children(|button| {
                    button.spawn((
                        Text::new("Camera: Bound \u{25BE}"),
                        text_font(&font, 14.0),
                        TextColor(INK_DIM),
                        CameraMenuLabel,
                    ));
                });
            bar.spawn((trigger(), ViewMenuButton))
                .with_children(|button| {
                    button.spawn((
                        Text::new("View: Default \u{25BE}"),
                        text_font(&font, 14.0),
                        TextColor(INK_DIM),
                        ViewMenuLabel,
                    ));
                });
            spawn_inline_checkbox(
                bar,
                &font,
                "Clipping",
                ClippingCheckbox,
                ClippingCheckboxBox,
            );
            spawn_inline_checkbox(
                bar,
                &font,
                "Input labels",
                InputCaptionsCheckbox,
                InputCaptionsCheckboxBox,
            );
            spawn_inline_checkbox(bar, &font, "Guides", GuidesCheckbox, GuidesCheckboxBox);
            spawn_inline_checkbox(bar, &font, "Depth", DepthCueCheckbox, DepthCueCheckboxBox);
        });
}

/// The flex twin of the old corner checkbox: the same row, the same swatch, but
/// a child of a container rather than an address of its own. It carries no
/// `EditorChrome` — the bar wears that for everything in it.
fn spawn_inline_checkbox<C: Bundle, B: Bundle>(
    parent: &mut ChildSpawnerCommands,
    font: &Handle<Font>,
    label: &str,
    component: C,
    swatch: B,
) {
    parent
        .spawn((
            Button,
            Node {
                padding: UiRect::axes(Val::Px(10.0), Val::Px(8.0)),
                border_radius: BorderRadius::all(Val::Px(6.0)),
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                column_gap: Val::Px(8.0),
                ..default()
            },
            BackgroundColor(CONTROL_REST),
            // The swatch is the first child and carries no `TextColor`, which
            // is the case `paint_hover` walks every child for: only the label
            // beside it takes the ink.
            HoverFill {
                rest: CONTROL_REST,
                hot: CONTROL_HOT,
            },
            HoverInk {
                rest: INK_DIM,
                hot: INK_BRIGHT,
            },
            component,
        ))
        .with_children(|parent| {
            parent.spawn((
                Node {
                    width: Val::Px(16.0),
                    height: Val::Px(16.0),
                    border: UiRect::all(Val::Px(1.5)),
                    border_radius: BorderRadius::all(Val::Px(3.0)),
                    flex_shrink: 0.0,
                    ..default()
                },
                BackgroundColor(UNCHECKED_COLOR),
                BorderColor::all(Color::srgb(0.35, 0.35, 0.5)),
                swatch,
            ));
            parent.spawn((Text::new(label), text_font(font, 14.0), TextColor(INK_DIM)));
        });
}

/// The two states a checkbox swatch is painted in.
const CHECKED_COLOR: Color = Color::srgb(0.133, 0.827, 0.933);
const UNCHECKED_COLOR: Color = Color::srgba(0.06, 0.06, 0.12, 0.95);

/// Marker for the checkbox that turns the level-of-detail grading on.
#[derive(Component)]
struct ClippingCheckbox;

/// Marker on that checkbox's swatch.
#[derive(Component)]
struct ClippingCheckboxBox;

/// Whether the input anchors' captions are drawn: the `[i]` beside an Input
/// and the `[i]:name` beside each of a FunctionCall's parameters.
///
/// Off to begin with. The type letters on the strands are not on it — they say
/// what flows, the captions only which slot it flows into, and that is the
/// part a reader who already knows the call can do without.
///
/// Baked into the scene like `lod::Clipping`: the captions are spawned with the
/// nodes, so flipping it asks for a rebuild.
#[derive(Resource)]
struct InputCaptions(bool);

impl Default for InputCaptions {
    fn default() -> Self {
        Self(false)
    }
}

/// The view-bar switches the spawn pass reads, as one parameter.
///
/// Bundled because `rebuild_scene` stands at Bevy's sixteen-parameter limit:
/// each new switch joins this struct instead of growing the system.
#[derive(bevy::ecs::system::SystemParam)]
struct SceneToggles<'w> {
    clipping: Res<'w, lod::Clipping>,
    input_captions: Res<'w, InputCaptions>,
}

/// Marker for the checkbox that turns the input anchors' captions on.
#[derive(Component)]
struct InputCaptionsCheckbox;

/// Marker on that checkbox's swatch.
#[derive(Component)]
struct InputCaptionsCheckboxBox;

/// Marker for the checkbox that turns the carets' guides on.
#[derive(Component)]
struct GuidesCheckbox;

/// Marker on that checkbox's swatch.
#[derive(Component)]
struct GuidesCheckboxBox;

/// Marker for the checkbox that turns the depth darkening on. The crease line
/// is not on it: that one is always drawn.
#[derive(Component)]
struct DepthCueCheckbox;

/// Marker on that checkbox's swatch.
#[derive(Component)]
struct DepthCueCheckboxBox;

/// Toggle the depth darkening.
///
/// The odd one of the four, and only in where it writes: `Clipping`,
/// `InputCaptions` and `Guides` each own a resource, while the cue is a
/// component on the camera — that is what puts it in front of the render
/// world, where the pass reaches it as a uniform. So this is a query and not a
/// `ResMut`.
///
/// No rebuild: nothing about the cue is baked into a material. The pass reads
/// the uniform every frame and simply reads a different number.
///
/// `sync_depth_cue` writes the projection and zoom fields and never this one,
/// so the two do not fight over the component.
fn handle_depth_cue_checkbox(
    interaction_q: Query<&Interaction, (Changed<Interaction>, With<DepthCueCheckbox>)>,
    mut cues: Query<&mut depth_cue::DepthCue>,
) {
    if !interaction_q
        .iter()
        .any(|interaction| *interaction == Interaction::Pressed)
    {
        return;
    }
    for mut cue in cues.iter_mut() {
        cue.mode = if cue.mode == depth_cue::MODE_CREASE {
            depth_cue::MODE_DARKENING
        } else {
            depth_cue::MODE_CREASE
        };
    }
}

fn sync_depth_cue_checkbox(
    cues: Query<&depth_cue::DepthCue>,
    mut box_q: Query<&mut BackgroundColor, With<DepthCueCheckboxBox>>,
) {
    let on = cues.iter().any(|cue| cue.mode == depth_cue::MODE_DARKENING);
    let wanted = if on { CHECKED_COLOR } else { UNCHECKED_COLOR };
    for mut color in box_q.iter_mut() {
        if color.0 != wanted {
            color.0 = wanted;
        }
    }
}

/// Toggle the guides.
///
/// No rebuild, unlike its neighbour: the guides are persistent entities that
/// `update_guides` places afresh every frame, so turning them off is a matter
/// of the next frame not placing them. Nothing about them is baked into the
/// scene for a rebuild to have to unbake.
fn handle_guides_checkbox(
    interaction_q: Query<&Interaction, (Changed<Interaction>, With<GuidesCheckbox>)>,
    mut guides: ResMut<guide::Guides>,
) {
    for interaction in interaction_q.iter() {
        if *interaction == Interaction::Pressed {
            guides.0 = !guides.0;
        }
    }
}

fn sync_guides_checkbox(
    guides: Res<guide::Guides>,
    mut box_q: Query<&mut BackgroundColor, With<GuidesCheckboxBox>>,
) {
    let wanted = if guides.0 {
        CHECKED_COLOR
    } else {
        UNCHECKED_COLOR
    };
    for mut color in box_q.iter_mut() {
        if color.0 != wanted {
            color.0 = wanted;
        }
    }
}

/// Toggle the grading. Every opacity it decides is baked into a material at
/// spawn — a caret move already rebuilds the scene, so nothing follows it per
/// frame — which is why this has to ask for a rebuild itself, the way
/// `apply_view_entry` does for the caret the screenshot mode removes.
fn handle_clipping_checkbox(
    interaction_q: Query<&Interaction, (Changed<Interaction>, With<ClippingCheckbox>)>,
    mut clipping: ResMut<lod::Clipping>,
    mut rebuild: ResMut<NeedsRebuild>,
) {
    for interaction in interaction_q.iter() {
        if *interaction == Interaction::Pressed {
            clipping.0 = !clipping.0;
            rebuild.0 = true;
        }
    }
}

/// Toggle the input captions. A rebuild, for the same reason as clipping: they
/// are spawned with the scene and only a fresh scene leaves them out.
fn handle_input_captions_checkbox(
    interaction_q: Query<&Interaction, (Changed<Interaction>, With<InputCaptionsCheckbox>)>,
    mut captions: ResMut<InputCaptions>,
    mut rebuild: ResMut<NeedsRebuild>,
) {
    for interaction in interaction_q.iter() {
        if *interaction == Interaction::Pressed {
            captions.0 = !captions.0;
            rebuild.0 = true;
        }
    }
}

fn sync_input_captions_checkbox(
    captions: Res<InputCaptions>,
    mut box_q: Query<&mut BackgroundColor, With<InputCaptionsCheckboxBox>>,
) {
    let wanted = if captions.0 {
        CHECKED_COLOR
    } else {
        UNCHECKED_COLOR
    };
    for mut color in box_q.iter_mut() {
        if color.0 != wanted {
            color.0 = wanted;
        }
    }
}

fn sync_clipping_checkbox(
    clipping: Res<lod::Clipping>,
    mut box_q: Query<&mut BackgroundColor, With<ClippingCheckboxBox>>,
) {
    let wanted = if clipping.0 {
        CHECKED_COLOR
    } else {
        UNCHECKED_COLOR
    };
    for mut color in box_q.iter_mut() {
        if color.0 != wanted {
            color.0 = wanted;
        }
    }
}

/// The bottom-right box: what is wrong with the graph, and the controls that
/// run it — one frame around both.
///
/// They used to stand apart, the list a full-width bar near the top of the
/// bottom edge and the controls centred below it. Which read as two unrelated
/// things, and they are not: a run does not start while an error stands
/// (`Diagnostics::blocking`), so the list is the *precondition* of the row
/// under it. A shared frame with a rule between the two says that; adjacency
/// alone did not.
///
/// Anchored at the bottom, so the box grows upward. The controls therefore keep
/// their place whatever the list does, and the last error going away does not
/// move the button the user is reaching for.
///
/// One `display` writer per node, which is the whole reason this is three nodes
/// and not one: `EditorChrome` takes the outer box, and `sync_diagnostics_ui`
/// takes the section and the rule. `PlayerControls` writes none — its children
/// come and go instead (`sync_player_controls`).
fn spawn_run_panel(mut commands: Commands) {
    commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                right: Val::Px(14.0),
                bottom: Val::Px(BOTTOM_CHROME_MARGIN),
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::Stretch,
                padding: UiRect::all(Val::Px(10.0)),
                row_gap: Val::Px(6.0),
                // Fixed, not content-sized. A box that grew with the longest
                // message would change width every time the list did, and the
                // controls under it would slide with it — the one thing a row
                // of buttons must never do. Long messages wrap into it instead.
                width: Val::Px(420.0),
                border_radius: BorderRadius::all(Val::Px(6.0)),
                border: UiRect::all(Val::Px(1.0)),
                ..default()
            },
            BackgroundColor(Color::srgba(0.10, 0.10, 0.16, 0.9)),
            BorderColor::all(RUN_PANEL_BORDER),
            // Carried with no handler of its own, so that a click landing on the
            // box does not fall through and move the caret to whatever cell is
            // behind it. The two standing panels do the same.
            Button,
            RunPanel,
            EditorChrome,
        ))
        .with_children(|panel| {
            panel.spawn((
                Node {
                    flex_direction: FlexDirection::Column,
                    row_gap: Val::Px(4.0),
                    ..default()
                },
                // Clear at rest; the fill is the alarm's, which tints the list
                // and only the list (`paint_diagnostics_alarm`).
                BackgroundColor(Color::NONE),
                DiagnosticsPanel,
            ));
            // The rule between the two zones. Drawn as a one-pixel box rather
            // than as a border on either neighbour, because it belongs to the
            // seam and to neither side of it.
            //
            // Always there, like the heading above it: the two zones are what
            // the box *is*, and a frame that lost a line when the list emptied
            // would be a different frame.
            panel.spawn((
                Node {
                    height: Val::Px(1.0),
                    ..default()
                },
                BackgroundColor(Color::srgb(0.25, 0.25, 0.4)),
                RunPanelRule,
            ));
            panel.spawn((
                Node {
                    flex_direction: FlexDirection::Row,
                    justify_content: JustifyContent::FlexEnd,
                    align_items: AlignItems::Center,
                    column_gap: Val::Px(8.0),
                    ..default()
                },
                PlayerControls,
            ));
            // The notices stand on the box's roof rather than in it: placed
            // off the box's own top edge, so they ride up and down with the
            // list as it grows and shrinks, and taken out of the flow, so the
            // box does not grow with them (`sync_notices`).
            panel.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    bottom: Val::Percent(100.0),
                    left: Val::Px(0.0),
                    right: Val::Px(0.0),
                    flex_direction: FlexDirection::Column,
                    justify_content: JustifyContent::FlexEnd,
                    align_items: AlignItems::Stretch,
                    row_gap: Val::Px(4.0),
                    padding: UiRect::bottom(Val::Px(NOTICE_GAP)),
                    ..default()
                },
                NoticeStack,
            ));
        });
}

/// One control in that row: a square button wearing a glyph or two.
///
/// A child of the row rather than an address of its own, and wide enough that
/// the glyphs sit in the middle of it rather than filling it. Same colours and
/// radius as the view bar's controls, which is what keeps the two ends of the
/// bottom edge reading as one set. It carries no `EditorChrome`: the run panel
/// wears that for the whole row. Colour is not its
/// business either; `update_step_button_visuals` writes the whole row's.
fn spawn_control_button<C: Bundle>(
    parent: &mut ChildSpawnerCommands,
    font: &Handle<Font>,
    glyph: &str,
    component: C,
) {
    parent
        .spawn((
            Button,
            Node {
                width: Val::Px(40.0),
                height: Val::Px(32.0),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                border_radius: BorderRadius::all(Val::Px(6.0)),
                ..default()
            },
            BackgroundColor(CONTROL_REST),
            component,
            PlayerControlsEntity,
        ))
        .with_children(|button| {
            button.spawn((
                Text::new(glyph),
                text_font(font, 18.0),
                TextColor(Color::srgb(0.6, 0.6, 0.7)),
            ));
        });
}

/// Take out what the caret stands on, where it stands on something that may
/// go. Says whether the graph changed, like the `remove_node` it ends in;
/// flagging the rebuild is the caller's.
///
/// Output and BranchInput are constitutive parts of their scope, not
/// user-placed nodes — neither can be deleted.
fn delete_node_at_caret(state: &mut GraphState, pick: &PickState) -> bool {
    let Some((caret_graph, local)) = state.caret_graph(pick) else {
        return false;
    };
    let Some(node_id) = caret_graph.node_at(local) else {
        return false;
    };
    let is_fixture = matches!(
        caret_graph.graph.nodes.get(&node_id),
        Some(model::node::ENode::Output { .. } | model::node::ENode::BranchInput { .. })
    );
    if is_fixture {
        return false;
    }
    remove_node(state, &node_id)
}

/// Take a node out of the graph it lives in, wherever that is. Returns whether
/// the graph changed, so the caller knows whether to flag a rebuild.
///
/// Found through the node's own scope rather than through the caret's. The
/// caret is where two of the three callers got the node from, but it is not
/// where the third one is: walking away from an unfinished node is what unmakes
/// it, and by the time that is noticed the caret is already standing somewhere
/// else — possibly in another scope entirely.
fn remove_node(state: &mut GraphState, node_id: &model::node::Id) -> bool {
    let Some(context) = state.root_graph().context_of_node(node_id) else {
        return false;
    };
    let updated = state
        .root_graph()
        .resolve_context(&context)
        .minus_node(node_id);
    let Some(owning_graph) = state.root_graph_mut().resolve_context_mut(&context) else {
        return false;
    };
    *owning_graph = updated;
    // `minus_node` took the edges its own graph held. Every other edge in the
    // scene is the root's — `plus_edge` is only ever called there — so a node
    // removed from a branch leaves its wiring behind, pointing at anchors that
    // are gone. Swept here, at the one removal in the program, rather than left
    // for `edges()` to walk into.
    let swept = state.root_graph().minus_dangling_edges();
    *state.root_graph_mut() = swept;
    // Removing a node can shrink a constraint-less input that fed off it, so
    // shapes have to be recomputed, not just the layout.
    state.resettle();
    true
}

/// May a node of this kind come into being at `local`?
///
/// The single source for both the greying of the suggestions and what `Enter`
/// accepts. It was written twice before — the handler and the button visuals —
/// and the two copies disagreed about a branch scope's `z == 0` plane and
/// about the Output row.
///
/// `graph` is the scope the caret addresses, `local` the caret in that scope's
/// coordinates.
fn kind_allowed(
    graph: &layout::LayoutGraph,
    is_root_scope: bool,
    local: IVec3,
    kind: &AddKind,
) -> bool {
    // The scope's last Z row belongs to its Output alone.
    if graph.output_z().is_some_and(|z| local.z >= z) {
        return false;
    }
    match kind {
        // The one kind that *needs* an occupied cell: a Pattern is added below
        // the Pattern the caret stands on. In practice that is always its gap
        // cell — the other one names the arm's type, so INSERT there edits
        // instead of building — and the gap belongs to the Pattern precisely so
        // that this test can find it.
        AddKind::Pattern => matches!(
            graph
                .node_at(local)
                .and_then(|id| graph.graph.nodes.get(&id)),
            Some(model::node::ENode::Pattern { .. })
        ),
        // Every scope reserves its Z=0 plane as the entry row, and only the
        // root scope's holds Inputs — a branch's already holds its
        // BranchInput.
        AddKind::Input => {
            graph.node_at(local).is_none() && is_root_scope && local.z == 0 && local.y == 0
        }
        // The mirror image, on the same row one scope in. A Tunnel is what an
        // Input is to the root: where a value enters. The root has no
        // enclosing graph to be tunnelled from, which is why this is the one
        // kind refused *because* the scope is the root — and `node_at`
        // refuses the branch's own (0,0,0), since the BranchInput already
        // stands on it.
        AddKind::Tunnel => {
            graph.node_at(local).is_none() && !is_root_scope && local.z == 0 && local.y == 0
        }
        _ => graph.node_at(local).is_none() && local.z != 0,
    }
}

/// The arm listed directly after `arm` in its Match — the order the Match
/// decides by, and the one `plus_pattern_below` inserts a new arm into. `None`
/// for the last arm, or for anything that is not a Pattern of `graph`.
fn arm_after(graph: &layout::LayoutGraph, arm: &model::node::Id) -> Option<model::node::Id> {
    let Some(model::node::ENode::Pattern { parent_match, .. }) = graph.graph.nodes.get(arm) else {
        return None;
    };
    let Some(model::node::ENode::Match { patterns, .. }) = graph.graph.nodes.get(parent_match)
    else {
        return None;
    };
    let index = patterns.iter().position(|pattern| pattern == arm)?;
    patterns.get(index + 1).cloned()
}

/// Create a node of this kind at the caret. `None` when nothing was built.
///
/// For most kinds the caret does not follow: it keeps addressing the cell,
/// which now holds the new node. The five kinds that come into the world
/// unfinished are the exception — there the caret ends up on the cell that
/// names the missing property, because that is where it has to be answered, and
/// the `PendingEdit` that comes back is what an Escape undoes. For three of
/// them that means moving; an Input and a Tunnel are built on that cell
/// already.
fn insert_node_kind(
    state: &mut GraphState,
    pick: &mut PickState,
    kind: &AddKind,
) -> Option<Inserted> {
    // The caret's scope is the editing target — there is nothing else to
    // agree with, so no context guard is needed here.
    let scope = state.scope_of_caret(pick)?;
    let caret_before = pick.selected_pos;
    let node_id_domain = state.node_id_domain.clone();
    let anchor_id_domain = state.anchor_id_domain.clone();
    let scope_graph = state.root_graph().resolve_context(&scope.path);
    if !kind_allowed(scope_graph, scope.path.is_empty(), scope.local, kind) {
        return None;
    }
    let new_pos = scope.local;
    // What stands under the caret before anything is built. Only a Pattern
    // reads it: it is the arm the new one goes below, and after the settle it
    // is still how the new arm is found — as the one listed right behind it.
    let arm_above = scope_graph.node_at(scope.local);
    let (new_layout, new_node_id_domain, new_anchor_id_domain) = match kind {
        AddKind::Constant(choice, value) => scope_graph.plus_constant(
            make_etype(*choice, value.clone()),
            new_pos,
            node_id_domain,
            anchor_id_domain,
        ),
        AddKind::Input => scope_graph.plus_input(new_pos, node_id_domain, anchor_id_domain),
        AddKind::Tunnel => scope_graph.plus_tunnel(new_pos, node_id_domain, anchor_id_domain),
        AddKind::FunctionCall(function_declaration_id) => {
            // The declaration decides the call's arity — `plus_function_call`
            // mints one input anchor per parameter — so a kind naming a
            // function the catalogue does not hold builds nothing.
            let declaration = state.function_declarations.get(function_declaration_id)?;
            scope_graph.plus_function_call(
                (function_declaration_id.clone(), declaration),
                new_pos,
                node_id_domain,
                anchor_id_domain,
            )
        }
        // Built without a type at all, rather than with a placeholder one: the
        // caret lands on the cell that names it and INSERT stays on, so it is
        // either typed in the next keystrokes or the node goes away with the
        // Escape. Nothing that was never chosen is ever shown.
        AddKind::TypeCast => {
            scope_graph.plus_type_cast(None, new_pos, node_id_domain, anchor_id_domain)
        }
        AddKind::Match => scope_graph.plus_match(new_pos, node_id_domain, anchor_id_domain),
        AddKind::Pattern => {
            // `kind_allowed` already established that the caret stands on a
            // Pattern — on its gap cell, which is the address for this. The
            // selected arm keeps its row and the new one goes below it, which
            // is where the caret follows to.
            let id = arm_above.clone()?;
            scope_graph.plus_pattern_below(&id, node_id_domain, anchor_id_domain)
        }
    };
    if let Some(target) = state.root_graph_mut().resolve_context_mut(&scope.path) {
        *target = new_layout;
    }
    state.node_id_domain = new_node_id_domain;
    state.anchor_id_domain = new_anchor_id_domain;
    state.resettle();

    // Where the property that is still missing is edited. All of them sit in
    // the scope the node was built in, so no descent into a branch is needed.
    //
    // Two are `2 * Z` from the cell the node was built on for the same reason:
    // both a TypeCast and a Match hold a gap open after their input anchor, so
    // what names the type is the second cell behind it, not the first. An
    // Input and a Tunnel need no step at all: each is built on the very cell
    // that declares its type, so the caret is already standing on the
    // question.
    //
    // A new Pattern is the one that cannot be stepped to. It is built one row
    // below the arm the caret stood on, but the settle re-spaces the arms by
    // their heights, so it ends up below that arm's *whole branch* — one row
    // only while that branch is empty. Its cell is read back instead, and the
    // caret goes one cell further on to the type the arm matches.
    let target = match kind {
        AddKind::TypeCast | AddKind::Match => caret_before + IVec3::Z * 2,
        AddKind::Pattern => {
            let settled = state.root_graph().resolve_context(&scope.path);
            let Some(cell) = arm_above
                .and_then(|above| arm_after(settled, &above))
                .and_then(|new_arm| cell_of_node(state, &new_arm))
            else {
                return Some(Inserted::Done);
            };
            cell + IVec3::Z * layout::PATTERN_TYPE_LOCAL_Z
        }
        AddKind::Input | AddKind::Tunnel => caret_before,
        _ => return Some(Inserted::Done),
    };
    pick.selected_pos = state.root_graph().clamp_to_volume(target);
    // Read back rather than threaded out of the builders: every one of them
    // mints its ids internally, and the node standing on the property cell is
    // the node that was just built — for a Match that is its Pattern, which is
    // both what the caret addresses and what removing takes the Match with.
    //
    // If it cannot be found the node is still there and the graph still
    // changed; only the offer to unmake it is lost, and saying `Done` is the
    // reading that leaves nothing dangling.
    let Some(node) = state
        .caret_graph(pick)
        .and_then(|(layout, local)| layout.node_at(local))
    else {
        return Some(Inserted::Done);
    };
    Some(Inserted::Pending(PendingEdit { node, caret_before }))
}

/// Declare a new type — and, where the row named a literal, that literal — on
/// whichever node carries one. Returns whether the graph changed, so the caller
/// knows whether to flag a rebuild.
///
/// Type and literal are written together, which is what lets one keystroke say
/// both: `42` on a TypeCast makes it produce the integer 42, `Integer` makes it
/// cast to integers. The two used to be two acts, a dropdown and a checkbox,
/// and the half-state between them — a literal pinned but not yet typed — is
/// gone with them.
fn set_node_type(
    state: &mut GraphState,
    node_id: &model::node::Id,
    choice: TypeChoice,
    value: Option<String>,
) -> bool {
    // A new tree with the node swapped out, the way every `plus_*` builder
    // makes one, rather than a write into the stored node.
    let Some(retyped) = state
        .layout_graph
        .with_node_type(node_id, make_etype(choice, value))
    else {
        return false;
    };
    state.layout_graph = retyped;
    // Anchor heights follow declared types, so a type change reshapes the node
    // and its neighbours.
    state.resettle();
    true
}

/// Rename an Input. The name is written along the body, so it decides how many
/// cells that body claims — renaming reshapes the node exactly the way retyping
/// a value does.
fn set_input_name(state: &mut GraphState, node_id: &model::node::Id, name: &str) -> bool {
    let Some(renamed) = state.layout_graph.with_input_name(node_id, name) else {
        return false;
    };
    state.layout_graph = renamed;
    state.resettle();
    true
}

/// Commit a prompt row. `None` when nothing changed.
///
/// Every setter takes the node from the **caret**, not from the row, for the
/// same reason `Create` does: the caret is what the prompt is about, so a row
/// can never point at something that has moved on since it was drawn. A row
/// whose action does not fit the cell the caret now stands on commits nothing.
///
/// Only `Create` can come back `Pending` — answering a property is what *ends*
/// a pending node, never what starts one.
fn apply_prompt_action(
    state: &mut GraphState,
    pick: &mut PickState,
    action: &PromptAction,
) -> Option<Inserted> {
    let target = insert_target(state, pick);
    let changed = match (action, target) {
        (PromptAction::Create(kind), _) => return insert_node_kind(state, pick, kind),
        (PromptAction::SetName(name), InsertTarget::Edit(id, EditTarget::InputName)) => {
            set_input_name(state, &id, name)
        }
        (
            PromptAction::SetType(choice, value),
            InsertTarget::Edit(
                id,
                EditTarget::InputType
                | EditTarget::ConstantValue
                | EditTarget::CastType
                | EditTarget::PatternType
                | EditTarget::TunnelType,
            ),
        ) => set_node_type(state, &id, *choice, value.clone()),
        _ => false,
    };
    changed.then_some(Inserted::Done)
}

/// The mode control's three segments are the mouse's way between the modes,
/// and each is the key it stands for: INSERT is what `i` does, NORMAL is what
/// `Escape` does — down to the placeholder a cancelled insert drops, and the
/// run a left EVALUATE drops — and EVALUATE is what `e` does.
///
/// INSERT is not offered from EVALUATE, as `i` is not: the run would end by a
/// press that says "edit", and a run is left by saying so. From INSERT the
/// EVALUATE segment does start a run, as `▶` does there; `yield_insert_to_run`
/// leaves INSERT on the way.
#[allow(clippy::too_many_arguments)]
fn handle_mode_toggle(
    interaction_q: Query<(&Interaction, &ModeToggle), Changed<Interaction>>,
    mut eval: ResMut<EvalState>,
    orbit: Res<camera::OrbitCamera>,
    diagnostics: Res<Diagnostics>,
    mut open: ResMut<DiagnosticsOpen>,
    mut state: ResMut<GraphState>,
    mut pick: ResMut<PickState>,
    mut prompt: ResMut<InsertPrompt>,
    mut pending: ResMut<PendingNode>,
    mut draft: ResMut<DraftState>,
    mut mode: ResMut<EditorMode>,
    mut rebuild: ResMut<NeedsRebuild>,
    (mut alarm, time): (ResMut<DiagnosticsAlarm>, Res<Time>),
) {
    if modal_is_open(&eval) || exploring(&orbit) {
        return;
    }
    for (interaction, toggle) in interaction_q.iter() {
        let now = mode_now(*mode, &eval);
        // Guarded so a press on the segment that is already on doesn't mark
        // `EditorMode` changed for nothing.
        if *interaction != Interaction::Pressed || toggle.0 == now {
            continue;
        }
        match (now, toggle.0) {
            (EditorMode::Evaluate, EditorMode::Normal) => leave_evaluation(&mut eval),
            (EditorMode::Evaluate, _) => {}
            (_, EditorMode::Evaluate) => {
                // The segment is far from the list, so a refusal is said the
                // way a key's is (`DiagnosticsAlarm`).
                if start_refused(&eval, &diagnostics) {
                    alarm.since = Some(time.elapsed_secs());
                }
                begin_evaluation(&mut eval, &state, &diagnostics, &mut open);
            }
            (_, EditorMode::Insert) => {
                prompt.clear();
                *mode = EditorMode::Insert;
                // The caret is drawn per mode, and it is a scene entity.
                rebuild.0 = true;
            }
            (_, EditorMode::Normal) => {
                leave_insert_mode(
                    &mut state,
                    &mut pick,
                    &mut prompt,
                    &mut pending,
                    &mut draft,
                    &mut mode,
                    &mut rebuild,
                );
            }
        }
    }
}

/// Clicking a suggestion is the same act as `Enter` on it — without this the
/// mode control would hand a mouse user a list they cannot use.
fn handle_insert_prompt_click(
    interaction_q: Query<(&Interaction, &InsertPromptOption), Changed<Interaction>>,
    eval: Res<EvalState>,
    orbit: Res<camera::OrbitCamera>,
    mut state: ResMut<GraphState>,
    // Written, not read: a kind that comes into the world unfinished moves the
    // caret onto the cell that finishes it.
    mut pick: ResMut<PickState>,
    mut prompt: ResMut<InsertPrompt>,
    mut pending: ResMut<PendingNode>,
    mut mode: ResMut<EditorMode>,
    mut rebuild: ResMut<NeedsRebuild>,
) {
    if is_evaluating(&eval) || exploring(&orbit) {
        return;
    }
    for (interaction, option) in interaction_q.iter() {
        if *interaction != Interaction::Pressed {
            continue;
        }
        if let Some(outcome) = apply_prompt_action(&mut state, &mut pick, &option.0) {
            commit_outcome(
                &state,
                &mut pick,
                outcome,
                &mut prompt,
                &mut pending,
                &mut mode,
                &mut rebuild,
            );
        }
    }
}

/// Leaving INSERT without committing anything — the one act behind `Escape`
/// and behind a click on the control's NORMAL half.
///
/// What was typed is dropped: there is no half-written name worth keeping. And
/// where what stands under the caret was built a moment ago and is still
/// waiting for its one mandatory property, dropping what was typed means
/// dropping the node: a cancelled insert leaves no placeholder behind, and the
/// caret goes back to the cell it was standing on.
///
/// Says whether it did drop one, which is the one case where the graph a
/// caller was still holding questions about is gone underneath it.
fn leave_insert_mode(
    state: &mut GraphState,
    pick: &mut PickState,
    prompt: &mut InsertPrompt,
    pending: &mut PendingNode,
    draft: &mut DraftState,
    mode: &mut EditorMode,
    rebuild: &mut NeedsRebuild,
) -> bool {
    // An edge being drawn is unmade the way a half-built node is, and by the
    // same act: leaving INSERT is what cancels whatever INSERT had open. The
    // pointer's draft goes too — it is the button that would have committed it
    // and Escape is allowed to overrule a held button.
    //
    // The caret goes back to where the aim started, for the reason it goes back
    // after a cancelled insert: an aim that was thought better of should leave
    // no trace, and where the caret was standing is part of that. The cell and
    // not the anchor, unlike after a commit — nothing was changed, so the cell
    // the caret left is still exactly the cell it left. A pointer draft has no
    // such cell and moves nothing.
    let home = draft.caret_before();
    if draft.active.take().is_some() {
        if let Some(home) = home {
            pick.selected_pos = state.root_graph().clamp_to_volume(home);
        }
        rebuild.0 = true;
    }
    if let Some(edit) = pending.0.take() {
        if remove_node(state, &edit.node) {
            pick.selected_pos = state.root_graph().clamp_to_volume(edit.caret_before);
            prompt.clear();
            *mode = EditorMode::Normal;
            rebuild.0 = true;
            return true;
        }
    }
    prompt.clear();
    if *mode != EditorMode::Normal {
        *mode = EditorMode::Normal;
        // The caret is drawn per mode, and it is a scene entity.
        rebuild.0 = true;
    }
    false
}

/// The next property of the panel after the one the caret stands on, and
/// nothing else: gaps are skipped, and there is no wrap.
///
/// `TAB` walks every row and comes round again, because walking is what it is
/// for. This is the other thing — what is left to answer after an answer — and
/// a place to build is not something left to answer, nor is the row that was
/// just filled in.
fn next_property_cell(state: &GraphState, pick: &PickState) -> Option<IVec3> {
    let subject = panel_subject(state, pick)?;
    let here = caret_row_address(state, pick);
    let index = subject.rows.iter().position(|row| row.address == here)?;
    subject
        .rows
        .iter()
        .skip(index + 1)
        .find(|row| matches!(row.address, RowAddress::Property(..)))
        .map(|row| row.cell)
}

/// What follows a committed row, whichever key or click committed it.
///
/// INSERT stays on while there is anything left to say about the node the
/// caret stands on — first whatever the new node still owes, then every
/// property of it that has not been reached yet. An Input is the whole rule in
/// one: built, it owes a type; typed, the name is next; named, there is nothing
/// further and INSERT ends. It is `TAB` without the wrap, which is what makes
/// it an end rather than a round.
fn commit_outcome(
    state: &GraphState,
    pick: &mut PickState,
    outcome: Inserted,
    prompt: &mut InsertPrompt,
    pending: &mut PendingNode,
    mode: &mut EditorMode,
    rebuild: &mut NeedsRebuild,
) {
    prompt.clear();
    rebuild.0 = true;
    // A node that came into the world unfinished has already had the caret put
    // on the cell that names what it owes, and that cell is where the answer
    // has to be given — so there is nowhere else to go first.
    let stay = matches!(outcome, Inserted::Pending(_));
    // Answering a property is what finishes a node, so any commit clears the
    // mark — and a new one only ever comes from a `Create`.
    pending.0 = match outcome {
        Inserted::Pending(edit) => Some(edit),
        Inserted::Done => None,
    };
    if stay {
        return;
    }
    // Read before the caret is written, so the answer is about where it stood.
    let next = next_property_cell(state, pick);
    match next {
        Some(cell) => pick.selected_pos = state.root_graph().clamp_to_volume(cell),
        // Nothing further to say about it: a Constant *is* its literal and a
        // call *is* its function, both already given by the row that built
        // them, and the last property of a node is the last thing it has.
        None => *mode = EditorMode::Normal,
    }
}

/// The suggestions the prompt currently offers — which is a question about the
/// caret's cell first and about the typed text second. Each cell names one
/// property, so each answers with the rows that property can take.
///
/// The prefix filters, the legality only greys — those are two different
/// questions, and typing must not make a row silently disappear because the
/// caret happens to stand somewhere it is not allowed. The typed literal is
/// the exception that proves it: there the prefix is not something to filter
/// by, it *is* the row.
fn prompt_candidates(state: &GraphState, pick: &PickState, text: &str) -> Vec<Suggestion> {
    match insert_target(state, pick) {
        InsertTarget::Create => create_candidates(state, pick, text),
        // A wiring is not a row anything could offer. What the anchor's INSERT
        // proposes is the blinking edge itself, out in the picture where the
        // two ends it joins can be seen — a list naming anchors would be the
        // same statement written worse.
        InsertTarget::Connect(_) => Vec::new(),
        // A name answers to no list. The one row is the text itself, which
        // keeps what `Return` commits visible in the place it is visible for
        // every other property.
        InsertTarget::Edit(_, EditTarget::InputName) => vec![Suggestion {
            action: PromptAction::SetName(text.to_string()),
            label: text.to_string(),
            detail: "Name".to_string(),
            // An empty name is a name: an Input is identified by its index,
            // and clearing the name has to stay possible.
            allowed: true,
        }],
        // A declared type is a closed set of five, all of them always legal —
        // the node already stands there, so nothing about the caret can forbid
        // one. No literal, and for the same reason on both: what an Input and
        // a Tunnel declare is the *shape* of a value that arrives from
        // somewhere else, never the value.
        InsertTarget::Edit(_, EditTarget::InputType | EditTarget::TunnelType) => type_rows(text),
        // A Constant *is* its literal, so only literals are offered. Naming a
        // bare type here would build a constant with nothing in it, which
        // `eval_value_for_type` refuses anyway.
        InsertTarget::Edit(_, EditTarget::ConstantValue) => literal_rows(text),
        // Both at once, and that is the whole point of the cell: `Integer`
        // casts to integers, `42` produces the integer 42. A cast has one
        // answer it cannot give, which is `none`.
        InsertTarget::Edit(_, EditTarget::CastType) => refuse_none_cast(type_or_literal_rows(text)),
        InsertTarget::Edit(_, EditTarget::PatternType) => type_or_literal_rows(text),
    }
}

/// A base type or a literal, in one list — what a TypeCast's and a Pattern's
/// cell can both be set to.
fn type_or_literal_rows(text: &str) -> Vec<Suggestion> {
    literal_rows(text)
        .into_iter()
        .chain(type_rows(text))
        .collect()
}

/// Refuse `none` as a cast target.
///
/// A cast to `none` would ignore whatever flows in and hand back a fixed
/// `none` — which is a Constant, spelled the long way round and with an input
/// anchor that means nothing. A Pattern is the opposite case and keeps it: an
/// arm that matches `none` is how the sad path is caught.
///
/// Greyed rather than dropped, because those are two different questions: the
/// prefix filters and the legality only greys. A row that vanished as the word
/// was typed would leave the user looking for a typo.
fn refuse_none_cast(rows: Vec<Suggestion>) -> Vec<Suggestion> {
    rows.into_iter()
        .map(|mut row| {
            if matches!(row.action, PromptAction::SetType(TypeChoice::None, _)) {
                row.allowed = false;
                row.detail = "casts nothing".to_string();
            }
            row
        })
        .collect()
}

/// Shift reports the uppercase character and the labels are CamelCase, so every
/// prefix test has to ignore case in both directions.
fn matches_prefix(label: &str, text: &str) -> bool {
    label
        .to_ascii_lowercase()
        .starts_with(&text.to_ascii_lowercase())
}

/// The five base types, as rows that declare one.
fn type_rows(text: &str) -> Vec<Suggestion> {
    TYPE_CHOICES
        .iter()
        .filter(|choice| matches_prefix(type_choice_label(**choice), text))
        .map(|choice| Suggestion {
            action: PromptAction::SetType(*choice, None),
            label: type_choice_label(*choice).to_string(),
            detail: String::new(),
            allowed: true,
        })
        .collect()
}

/// The literal the text spells, if any, and the three that are written as a
/// word — as rows that *set* a property rather than build a node. The create
/// prompt spells the same two sources of literals its own way, because there
/// they build a Constant instead.
fn literal_rows(text: &str) -> Vec<Suggestion> {
    let typed = typed_literal(text).map(|(choice, raw, _closed)| {
        let r#type = make_etype(choice, Some(raw.clone()));
        let parses = eval::EValue::parse(&r#type, &raw).is_ok();
        Suggestion {
            action: PromptAction::SetType(choice, Some(raw)),
            label: if parses {
                r#type.to_string()
            } else {
                text.to_string()
            },
            detail: literal_type_name(choice),
            allowed: parses,
        }
    });
    typed
        .into_iter()
        .chain(
            LITERAL_KEYWORDS
                .iter()
                .filter(|(label, _, _)| matches_prefix(label, text))
                .map(|(label, choice, value)| Suggestion {
                    action: PromptAction::SetType(*choice, value.map(str::to_string)),
                    label: label.to_string(),
                    detail: literal_type_name(*choice),
                    allowed: true,
                }),
        )
        .collect()
}

/// What the prompt offers on a cell that names nothing: the node kinds, the
/// literals and every declared function, each with whether it may be created
/// where the caret stands.
fn create_candidates(state: &GraphState, pick: &PickState, text: &str) -> Vec<Suggestion> {
    let prefix = text.to_ascii_lowercase();
    let scope = state.scope_of_caret(pick);
    let resolved = scope.as_ref().map(|s| {
        (
            state.root_graph().resolve_context(&s.path),
            s.path.is_empty(),
            s.local,
        )
    });
    // A HashMap has no order, so an as-it-comes iteration would reshuffle the
    // list between frames. Sorted by name — byte order, which puts the symbols
    // ahead of the words and leaves `||` behind `substr`.
    let mut functions: Vec<_> = state.function_declarations.iter().collect();
    functions.sort_by(|a, b| a.1.name.cmp(&b.1.name));

    let caret_allows = |kind: &AddKind| {
        resolved.is_some_and(|(graph, is_root, local)| kind_allowed(graph, is_root, local, kind))
    };

    let mut candidates: Vec<Suggestion> = Vec::new();
    // The typed literal is not prefix-filtered — it *is* the text, and nothing
    // could hide behind it: no declared name begins with a digit or a quote.
    // It leads the list because it is the most literal reading of what stands
    // there.
    if let Some((choice, raw, _closed)) = typed_literal(text) {
        let r#type = make_etype(choice, Some(raw.clone()));
        // Checked with the one validator this codebase has, and the same one
        // the value will meet again at evaluation time — so a row that commits
        // here cannot fail there. It reads the raw text, not the typed one:
        // its `Char` arm wants exactly one character and would refuse `'c'`.
        let parses = eval::EValue::parse(&r#type, &raw).is_ok();
        let kind = AddKind::Constant(choice, Some(raw));
        let allowed = parses && caret_allows(&kind);
        candidates.push(Suggestion {
            action: PromptAction::Create(kind),
            // Through the type's own rendering while it parses, which puts the
            // quotes back on: `'a` is offered as `'a'`, so the closing quote
            // reads as implied rather than as missing. What does not parse
            // keeps the typed text — dressing `'ab` up as `'ab'` would promise
            // something that cannot be built.
            label: if parses {
                r#type.to_string()
            } else {
                text.to_string()
            },
            detail: literal_type_name(choice),
            allowed,
        });
    }

    candidates.extend(
        NODE_KINDS
            .iter()
            .map(|(kind, label)| (kind.clone(), label.to_string(), String::new()))
            .chain(LITERAL_KEYWORDS.iter().map(|(label, choice, value)| {
                (
                    AddKind::Constant(*choice, value.map(str::to_string)),
                    label.to_string(),
                    literal_type_name(*choice),
                )
            }))
            .chain(functions.into_iter().map(|(id, declaration)| {
                (
                    AddKind::FunctionCall(id.clone()),
                    declaration.name.clone(),
                    signature_detail(declaration),
                )
            }))
            .filter(|(_, label, _)| label.to_ascii_lowercase().starts_with(&prefix))
            .map(|(kind, label, detail)| {
                let allowed = caret_allows(&kind);
                Suggestion {
                    action: PromptAction::Create(kind),
                    label,
                    detail,
                    allowed,
                }
            }),
    );
    candidates
}

/// The literal the prompt text spells, if it spells one: its type, the raw
/// text between the quotes, and whether a closing quote has been typed.
///
/// The closing quote is optional — `'a` and `'a'` name the same character — so
/// the raw text drops a leading quote and *at most one* matching trailing one.
/// That makes `'''` the apostrophe and `''` nothing at all, which is not a
/// character and so cannot be committed. The empty *string* on the other hand
/// exists, so a lone `"` is a complete literal while a lone `'` is not.
///
/// A bare `-` or `+` is not a number, it is the name of a function, and the
/// list has to keep offering it.
fn typed_literal(text: &str) -> Option<(TypeChoice, String, bool)> {
    let first = text.chars().next()?;
    let quote = match first {
        '\'' => TypeChoice::Char,
        '"' => TypeChoice::String,
        c if c.is_ascii_digit() => return Some((TypeChoice::Int, text.to_string(), false)),
        '-' | '+' if text.len() > 1 => return Some((TypeChoice::Int, text.to_string(), false)),
        _ => return None,
    };
    // Both quotes are ASCII, so one byte is one quote and the slicing is safe.
    let body = &text[1..];
    let closed = body.ends_with(first);
    let raw = if closed {
        &body[..body.len() - 1]
    } else {
        body
    };
    Some((quote, raw.to_string(), closed))
}

/// Whether `Space` writes a space instead of making room: inside a quote that
/// has not been closed yet, and only there. Without it a string with a space
/// in it could not be typed at all. It asks `typed_literal`, so opening and
/// closing are decided in one place — were the two to drift apart, `Space`
/// would type into a literal the parser already considers finished.
fn in_open_quote(text: &str) -> bool {
    matches!(
        typed_literal(text),
        Some((TypeChoice::Char | TypeChoice::String, _, false))
    )
}

/// The parameter types of a declared function, for the prompt's muted right
/// column: it is what tells `charAt` from `concat`, and `substr` from `min`,
/// before the node exists.
///
/// Inputs only. The output type is what the finished node's own output anchor
/// shows, and spelling it out here would nearly double the widest row.
fn signature_detail(declaration: &model::function_declaration::FunctionDeclaration) -> String {
    declaration
        .inputs
        .iter()
        .map(|parameter| match &parameter.r#type {
            // An unconstrained parameter — `=` and `!=` compare any two values
            // — has no name in the type language: `EType::None` is the failed
            // result, not a top type, and the declaration's doc says `EType`
            // must not grow one. So this column says it in prose instead.
            None => "any".to_string(),
            Some(r#type) => short_type_name(r#type),
        })
        .collect::<Vec<_>>()
        .join(",")
}

/// A literal's type for that same column — through `short_type_name` as well,
/// so `Int` reads as `Int` in both halves of the list rather than as `Integer`
/// in one of them. `type_choice_label` keeps the long word for the rows that
/// *are* a type, where it is the thing being named rather than an aside.
fn literal_type_name(choice: TypeChoice) -> String {
    short_type_name(&infer::from_model_type(&make_etype(choice, None)))
}

/// A type as the suggestion list spells it. `EType`'s own rendering writes
/// `Integer`, which is the right word everywhere it has room; a row that has
/// to fit `Char|String,Char|String` beside a name does not.
fn short_type_name(r#type: &infer::EType) -> String {
    match r#type {
        infer::EType::Int(_) => "Int".to_string(),
        infer::EType::SumType(parts) => parts
            .iter()
            .map(short_type_name)
            .collect::<Vec<_>>()
            .join("|"),
        other => other.to_string(),
    }
}

/// Step the highlight to the next committable suggestion. Rows that are greyed
/// out can never be committed, so the highlight does not stop on them.
///
/// It walks in one direction and **does not wrap**: stepping off either end
/// leaves the list, and with nothing highlighted `Return` is the editor's
/// newline again. That is the way back out, and a wrapping list would have none
/// short of `Escape`. From outside the list the two ends are one keypress away —
/// down enters at the first row, up at the last.
fn step_selection(candidates: &[Suggestion], from: Option<usize>, delta: isize) -> Option<usize> {
    let len = candidates.len();
    if len == 0 {
        return None;
    }
    let mut index = match from {
        Some(index) => index.min(len - 1) as isize + delta,
        None if delta > 0 => 0,
        None => len as isize - 1,
    };
    while (0..len as isize).contains(&index) {
        if candidates[index as usize].allowed {
            return Some(index as usize);
        }
        index += delta;
    }
    None
}

/// Where the highlight lands after the text changed: the first suggestion that
/// can actually be committed — and none at all while nothing is typed, because
/// nothing typed is nothing chosen. On a create prompt a highlight there would
/// also take `Return` away from the column it opens; on a node that was built a
/// keystroke ago and is waiting for its type, it would answer the question with
/// whatever row happened to sort first.
///
/// The one exception is a row that *is* the text. An Input's name answers to no
/// list: its single row carries whatever has been typed, and an empty name is a
/// name — an Input is told apart by its index, so clearing the name has to stay
/// committable. So an empty prompt highlights a row whose label is empty too,
/// and nothing else.
///
/// The rule lives here rather than in the callers, so there is one place that
/// decides it.
fn first_selection(text: &str, candidates: &[Suggestion]) -> Option<usize> {
    let index = candidates
        .iter()
        .position(|suggestion| suggestion.allowed)?;
    (!text.is_empty() || candidates[index].label.is_empty()).then_some(index)
}

/// Re-ask the list after the text changed. Every key that edits the text ends
/// in this, and it is a function rather than six copies because the list
/// depends on the caret as much as on the text, and that pair is easy to get
/// half right.
fn reselect(prompt: &mut InsertPrompt, state: &GraphState, pick: &PickState) {
    let candidates = prompt_candidates(state, pick, &prompt.text);
    prompt.selected = first_selection(&prompt.text, &candidates);
}

/// The highlight as it stands against *this* list. Clamped on read rather than
/// on write: a caret move under a standing prompt can shorten the list, and a
/// stale index must not survive that. Sole reader of `InsertPrompt::selected`,
/// so the row that is drawn highlighted and the row `Return` commits can never
/// come apart.
fn clamped_selection(candidates: &[Suggestion], selected: Option<usize>) -> Option<usize> {
    selected
        .filter(|_| !candidates.is_empty())
        .map(|index| index.min(candidates.len() - 1))
}

/// How many suggestions are on screen at once. There is no scrolling in this
/// codebase, so a longer list is windowed rather than clipped — the highlight
/// has to be able to walk all the way to the last entry.
const PROMPT_ROWS: usize = 8;

/// The slice of the candidate list that is on screen, always containing
/// `selected`.
///
/// Derived from `selected` rather than remembered: a stored scroll offset
/// would go stale the moment a keystroke or a caret move reshapes the list,
/// the same reason `selected` itself is re-clamped on read. The cost is that
/// the list slides by one per keypress once the highlight passes the middle,
/// instead of standing still until the highlight reaches an edge.
fn prompt_window(len: usize, selected: usize) -> std::ops::Range<usize> {
    if len <= PROMPT_ROWS {
        return 0..len;
    }
    let start = selected
        .saturating_sub(PROMPT_ROWS / 2)
        .min(len - PROMPT_ROWS);
    start..start + PROMPT_ROWS
}

/// The prompt's suggestion rows, windowed around the highlight. Shared by the
/// prompt that creates nodes and the ones that change a property: the rows are
/// the same rows, only the container differs — which is why this takes no
/// marker of its own and the caller tags its own container.
fn spawn_prompt_rows(
    options: &mut ChildSpawnerCommands,
    font: &Handle<Font>,
    candidates: &[Suggestion],
    selected: Option<usize>,
) {
    // With no highlight the window has nothing to follow, so it sits where the
    // list starts — which is where the first arrow keypress enters it.
    let window = prompt_window(candidates.len(), selected.unwrap_or(0));
    // What the window hides is said, not swallowed: the list can be long
    // enough that a silent cut would read as "that is all there is".
    if window.start > 0 {
        spawn_prompt_hint(options, font, format!("… {} more above", window.start));
    }
    for (index, suggestion) in candidates
        .iter()
        .enumerate()
        .take(window.end)
        .skip(window.start)
    {
        // Only a committable row can hold the highlight, so a greyed one never
        // looks like the answer to `Enter`.
        let highlighted = selected == Some(index) && suggestion.allowed;
        let label_color = if suggestion.allowed {
            Color::srgb(0.85, 0.85, 0.9)
        } else {
            Color::srgb(0.35, 0.35, 0.4)
        };
        let mut entity = options.spawn((
            Node {
                padding: UiRect::axes(Val::Px(8.0), Val::Px(4.0)),
                border_radius: BorderRadius::all(Val::Px(3.0)),
                flex_direction: FlexDirection::Row,
                justify_content: JustifyContent::SpaceBetween,
                align_items: AlignItems::Center,
                column_gap: Val::Px(12.0),
                ..default()
            },
            BackgroundColor(if highlighted { ROW_HOT } else { FILL_NONE }),
        ));
        // A greyed row is not clickable at all, for the same reason the "… N
        // more" tally is not: what cannot be committed must not be committable
        // by another route. `Enter` filters on `allowed`, but the click path
        // commits whatever the row carries — and only the *create* actions are
        // checked a second time, inside `insert_node_kind`.
        if suggestion.allowed {
            // A quieter lift than the highlight, and deliberately so: in this
            // list the full `ROW_HOT` already means *this is what `Enter`
            // takes*, and a pointer that said the same thing would be a second
            // answer to a question with one. The highlighted row still lifts,
            // just barely, so that hovering it is not the one place the
            // pointer goes unanswered.
            entity.insert((
                Button,
                InsertPromptOption(suggestion.action.clone()),
                HoverFill {
                    rest: if highlighted { ROW_HOT } else { FILL_NONE },
                    hot: if highlighted {
                        Color::srgba(0.24, 0.24, 0.34, 0.95)
                    } else {
                        Color::srgba(0.16, 0.16, 0.24, 0.7)
                    },
                },
            ));
        }
        entity.with_children(|row| {
            row.spawn((
                Text::new(suggestion.label.clone()),
                text_font(font, 14.0),
                TextColor(label_color),
            ));
            // Spawned only when it says something — `SpaceBetween` already
            // puts a lone child at the start, so a row without a detail
            // needs no empty placeholder to stay left-aligned.
            if !suggestion.detail.is_empty() {
                row.spawn((
                    Text::new(suggestion.detail.clone()),
                    text_font(font, 12.0),
                    TextColor(if suggestion.allowed {
                        Color::srgb(0.6, 0.6, 0.7)
                    } else {
                        label_color
                    }),
                    // The signature is the row's width, not its slack:
                    // shrinking it would wrap `Char|String,Char|String`
                    // onto a second line and make the rows uneven.
                    Node {
                        flex_shrink: 0.0,
                        ..default()
                    },
                ));
            }
        });
    }
    if window.end < candidates.len() {
        spawn_prompt_hint(
            options,
            font,
            format!("… {} more below", candidates.len() - window.end),
        );
    }
}

/// A row that counts what the window leaves off. It carries neither `Button`
/// nor `InsertPromptOption`: clicking a tally must not build anything.
fn spawn_prompt_hint(options: &mut ChildSpawnerCommands, font: &Handle<Font>, text: String) {
    options
        .spawn(Node {
            padding: UiRect::axes(Val::Px(8.0), Val::Px(2.0)),
            ..default()
        })
        .with_children(|row| {
            row.spawn((
                Text::new(text),
                text_font(font, 12.0),
                TextColor(Color::srgb(0.35, 0.35, 0.4)),
            ));
        });
}

// ── Editor panel UI ─────────────────────────────────────────

/// Build the left column: the two address lines, then the panel under them.
///
/// `top: 56.0` clears the New/Help row above — 12 px down, and about 33 high
/// with `chrome_button_node`'s padding around 14 px text.
///
/// Spanned from edge to edge rather than given the panel's width, because the
/// relative line is as long as the caret is deep and there is no reason to
/// fold it while the screen is still going. The panel states its own 280 and
/// so keeps it; the lines take what is left, and wrap at the far margin.
fn spawn_editor_column(mut commands: Commands, ui_font: Res<UiFont>) {
    commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                top: Val::Px(56.0),
                left: Val::Px(12.0),
                right: Val::Px(12.0),
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(6.0),
                ..default()
            },
            EditorColumn,
            EditorChrome,
        ))
        .with_children(|column| {
            // Dimmed: the path is the context the address is read in.
            column.spawn((
                Text::new(""),
                text_font(&ui_font.0, 12.0),
                TextColor(Color::srgba(0.55, 0.55, 0.65, 0.9)),
                AddressLine::Relative,
            ));
            column.spawn((
                Text::new(""),
                text_font(&ui_font.0, 12.0),
                TextColor(Color::srgb(0.85, 0.85, 0.9)),
                AddressLine::Absolute,
            ));
            // The panel's frame, spawned once and never taken down. Empty at
            // startup — `sync_editor_panel` fills it. It flows under the lines
            // rather than standing at a `top` of its own, so however far they
            // wrapped is how far down it begins. `Button` on the root so
            // `pick_cells`' `over_ui` test covers it and a click on the panel
            // doesn't move the caret to whatever cell lies behind it.
            column.spawn((
                Node {
                    width: Val::Px(280.0),
                    flex_direction: FlexDirection::Column,
                    padding: UiRect::all(Val::Px(10.0)),
                    border_radius: BorderRadius::all(Val::Px(6.0)),
                    row_gap: Val::Px(6.0),
                    display: Display::None,
                    ..default()
                },
                BackgroundColor(Color::srgba(0.10, 0.10, 0.16, 0.9)),
                Button,
                EditorPanel,
            ));
        });
}

#[derive(Default, PartialEq, Eq, Clone)]
struct EditorPanelFingerprint {
    /// The whole drawn view, values included — every row's text is in here, so
    /// a commit that changes one under a standing panel moves the fingerprint.
    subject: Option<PanelSubject>,
    /// Which row the caret stands on. Moving between two cells of the *same*
    /// node changes only this, which is why it is not folded into the subject.
    focus: Option<usize>,
    /// The prompt's text, cursor and highlight, but only while the panel is
    /// drawing it. That is also the bit that catches the NORMAL→INSERT switch,
    /// where nothing else in here moves.
    prompt: Option<(String, usize, Option<usize>)>,
    candidates: Vec<Suggestion>,
    /// Where the edge being drawn has got to, while one is being drawn. Its own
    /// field because nothing else in here moves when the aim steps: the caret
    /// has not moved, the node's rows say the same as before, and the panel
    /// would otherwise stand still while the picture changed under it.
    connect: Option<String>,
    visible: bool,
}

/// The panel beside the caret: the node the caret stands on, every property
/// that node has, and the addressed one picked out — outlined in NORMAL, typed
/// into in INSERT.
///
/// One panel and not two. It also carries the create prompt, because a cell
/// that names no property is still a cell of the same volume, and standing
/// there is still standing somewhere: on the gap between two arms of a Match it
/// is the row that would open, and on an empty cell it is the panel's whole
/// content.
///
/// Sole writer of the panel's `display`, so the modals are folded in here
/// rather than left to `EditorChrome`; contents are respawned only when the
/// fingerprint moves.
fn sync_editor_panel(
    mut commands: Commands,
    state: Res<GraphState>,
    pick: Res<PickState>,
    eval: Res<EvalState>,
    screenshot: Res<ScreenshotMode>,
    mode: Res<EditorMode>,
    prompt: Res<InsertPrompt>,
    draft: Res<DraftState>,
    ui_font: Res<UiFont>,
    mut panel_q: Query<(Entity, &mut Node), With<EditorPanel>>,
    panel_children_q: Query<Entity, With<EditorPanelEntity>>,
    mut cache: Local<EditorPanelFingerprint>,
) {
    let subject = panel_subject(&state, &pick);
    let here = caret_row_address(&state, &pick);
    let focus = subject
        .as_ref()
        .and_then(|s| s.rows.iter().position(|row| row.address == here));
    // Where the caret's cell is not a row the panel drew — an empty cell, or a
    // hole in a node that names nothing — the create prompt stands on its own
    // at the foot of the panel instead of inside a row.
    let loose_prompt =
        *mode == EditorMode::Insert && focus.is_none() && matches!(here, RowAddress::ArmGap(_));
    let visible = (subject.is_some() || loose_prompt)
        && !modal_is_open(&eval)
        && !is_evaluating(&eval)
        && !screenshot.active();
    let editing = visible && *mode == EditorMode::Insert;
    let candidates = if editing {
        prompt_candidates(&state, &pick, &prompt.text)
    } else {
        Vec::new()
    };
    let selected = clamped_selection(&candidates, prompt.selected);
    // The edge being drawn, said the way every other address in the editor is
    // said. Not a row: a row of the panel names a property, and an anchor names
    // none — which is the whole reason the caret standing on one means "wire
    // this" and not "answer that". So it stands under the rows instead, and
    // only while there is an edge being drawn.
    //
    // Both ends, and in the direction the edge would be stored — producer to
    // consumer — rather than in the order the two were reached. The caret marks
    // one end and the panel's own heading says which node that is, so a line
    // naming only the other end would leave the reader assembling the sentence
    // from two places. And there is the end the caret cannot stand on: a
    // Tunnel's input has no addressable cell, so for that one this line is the
    // only thing that says where the edge goes.
    let connect = (editing && matches!(here, RowAddress::Connect(_))).then(|| {
        let address = |anchor: &model::anchor::Id| {
            state
                .root_graph()
                .anchor_cell(anchor)
                .map(cell_text)
                .unwrap_or_else(|| "?".to_string())
        };
        match draft.wiring() {
            Some((from, to)) => format!("{} → {}", address(&from), address(&to)),
            // Only the Output of an otherwise empty program can say this: there
            // is no producer anywhere for its input to come from.
            None => "nothing to reach".to_string(),
        }
    });

    let fp = EditorPanelFingerprint {
        subject: subject.clone(),
        focus,
        prompt: editing.then(|| (prompt.text.clone(), prompt.cursor, selected)),
        candidates: candidates.clone(),
        connect: connect.clone(),
        visible,
    };
    if *cache == fp {
        return;
    }
    *cache = fp;

    for e in panel_children_q.iter() {
        commands.entity(e).despawn();
    }

    let Ok((panel_entity, mut panel_node)) = panel_q.single_mut() else {
        return;
    };
    panel_node.display = if visible {
        Display::Flex
    } else {
        Display::None
    };
    if !visible {
        return;
    }

    let font = &ui_font.0;
    commands.entity(panel_entity).with_children(|panel| {
        if let Some(subject) = &subject {
            spawn_editor_label(panel, font, &subject.heading);
            for (index, row) in subject.rows.iter().enumerate() {
                let focused = focus == Some(index);
                if matches!(row.address, RowAddress::ArmGap(_)) {
                    // A gap is a row at every arm for `TAB`'s sake; for the eye
                    // it opens only where the caret is standing in it.
                    if focused {
                        spawn_arm_gap(panel, font, editing, &prompt, &candidates, selected);
                    }
                    continue;
                }
                spawn_labeled_row(panel, font, &row.label, |slot| {
                    if focused && editing {
                        spawn_prompt_body(
                            slot,
                            font,
                            &prompt.text,
                            prompt.cursor,
                            &candidates,
                            selected,
                        );
                    } else if focused {
                        // The same box INSERT types in, only quiet: nothing
                        // moves on the switch, the border lights up and the
                        // text starts answering.
                        slot.spawn((
                            editor_text_input_node(),
                            BackgroundColor(Color::srgba(0.06, 0.06, 0.12, 0.95)),
                            BorderColor::all(Color::srgb(0.24, 0.40, 0.46)),
                        ))
                        .with_children(|boxed| {
                            boxed.spawn((
                                Text::new(row.value.clone()),
                                text_font(font, 14.0),
                                TextColor(Color::srgb(0.91, 0.89, 0.87)),
                            ));
                        });
                    } else {
                        // Dimmer than the addressed row, and no box: it is here
                        // to be read, and reaching it is what `TAB` is for.
                        slot.spawn((
                            Text::new(row.value.clone()),
                            text_font(font, 14.0),
                            TextColor(Color::srgb(0.64, 0.63, 0.62)),
                        ));
                    }
                });
            }
        }
        if let Some(aim) = &connect {
            spawn_labeled_row(panel, font, "Edge", |slot| {
                slot.spawn((
                    Text::new(aim.clone()),
                    text_font(font, 14.0),
                    TextColor(Color::srgb(0.133, 0.827, 0.933)),
                ));
            });
        }
        if loose_prompt {
            panel
                .spawn((
                    Node {
                        flex_direction: FlexDirection::Column,
                        ..default()
                    },
                    EditorPanelEntity,
                ))
                .with_children(|column| {
                    spawn_prompt_body(
                        column,
                        font,
                        &prompt.text,
                        prompt.cursor,
                        &candidates,
                        selected,
                    );
                });
        }
    });
}

/// The place a new arm would go: the line it would open on, and in INSERT the
/// prompt that builds it — which on this cell offers nothing but `Pattern`.
fn spawn_arm_gap(
    panel: &mut ChildSpawnerCommands,
    font: &Handle<Font>,
    editing: bool,
    prompt: &InsertPrompt,
    candidates: &[Suggestion],
    selected: Option<usize>,
) {
    panel
        .spawn((
            Node {
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(4.0),
                ..default()
            },
            EditorPanelEntity,
        ))
        .with_children(|gap| {
            gap.spawn((
                Node {
                    height: Val::Px(1.0),
                    ..default()
                },
                BackgroundColor(Color::srgb(0.133, 0.827, 0.933)),
            ));
            if editing {
                spawn_prompt_body(gap, font, &prompt.text, prompt.cursor, candidates, selected);
            }
        });
}

fn spawn_editor_label(panel: &mut ChildSpawnerCommands, font: &Handle<Font>, text: &str) {
    panel.spawn((
        Text::new(text),
        text_font(font, 15.0),
        TextColor(Color::srgb(0.75, 0.75, 0.9)),
        EditorPanelEntity,
    ));
}

fn spawn_labeled_row(
    panel: &mut ChildSpawnerCommands,
    font: &Handle<Font>,
    label: &str,
    widget: impl FnOnce(&mut ChildSpawnerCommands),
) {
    panel
        .spawn((
            Node {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                column_gap: Val::Px(8.0),
                ..default()
            },
            EditorPanelEntity,
        ))
        .with_children(|row| {
            row.spawn((
                Text::new(label.to_string()),
                text_font(font, 13.0),
                TextColor(Color::srgb(0.6, 0.6, 0.7)),
                // A label is one word and stays one line. `min_width` and not
                // `width`, because an arm's number grows with the arm count and
                // no fixed column is provably wide enough: the short labels
                // still line up on the same edge they always did, and a long
                // one takes the room it needs instead of breaking in half.
                TextLayout::new_with_no_wrap(),
                Node {
                    min_width: Val::Px(70.0),
                    flex_shrink: 0.0,
                    ..default()
                },
            ));
            row.spawn(Node {
                flex_grow: 1.0,
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                column_gap: Val::Px(6.0),
                ..default()
            })
            .with_children(widget);
        });
}

/// Shape of a one-line input: the prompt's own text line, and the modal fields
/// that still are real text boxes.
fn editor_text_input_node() -> Node {
    Node {
        padding: UiRect::axes(Val::Px(10.0), Val::Px(6.0)),
        border: UiRect::all(Val::Px(1.5)),
        border_radius: BorderRadius::all(Val::Px(4.0)),
        flex_grow: 1.0,
        min_width: Val::Px(0.0),
        ..default()
    }
}

/// The prompt itself: the line being typed with the caret drawn at the cursor,
/// and the suggestion rows under it.
///
/// The same widget wherever it stands — in a property's row, on the line where
/// an arm would open, or alone in a panel that is about no node. It carries no
/// marker of its own, for the reason `spawn_prompt_rows` carries none: whatever
/// holds it is already tagged, and `despawn` takes its children with it.
fn spawn_prompt_body(
    parent: &mut ChildSpawnerCommands,
    font: &Handle<Font>,
    text: &str,
    cursor: usize,
    candidates: &[Suggestion],
    selected: Option<usize>,
) {
    parent
        .spawn(Node {
            flex_direction: FlexDirection::Column,
            flex_grow: 1.0,
            min_width: Val::Px(0.0),
            row_gap: Val::Px(2.0),
            ..default()
        })
        .with_children(|column| {
            column
                .spawn((
                    editor_text_input_node(),
                    BackgroundColor(Color::srgba(0.06, 0.06, 0.12, 0.95)),
                    BorderColor::all(Color::srgb(0.133, 0.827, 0.933)),
                ))
                .with_children(|row| {
                    let (before, after) = text.split_at(cursor);
                    row.spawn((
                        Text::new(format!("{}|{}", before, after)),
                        text_font(font, 14.0),
                        // A prefix nothing answers to is shown on the text
                        // itself. An empty box below would read as a broken
                        // widget instead of as a refusal.
                        TextColor(if candidates.is_empty() {
                            Color::srgb(0.95, 0.30, 0.30)
                        } else {
                            Color::srgb(0.91, 0.89, 0.87)
                        }),
                    ));
                });
            if candidates.is_empty() {
                return;
            }
            column
                .spawn((
                    Node {
                        flex_direction: FlexDirection::Column,
                        padding: UiRect::all(Val::Px(2.0)),
                        border_radius: BorderRadius::all(Val::Px(4.0)),
                        ..default()
                    },
                    BackgroundColor(Color::srgba(0.08, 0.08, 0.14, 0.98)),
                ))
                .with_children(|options| {
                    spawn_prompt_rows(options, font, candidates, selected);
                });
        });
}

/// Begin a run: the checks a press has to pass, and whichever phase comes of
/// them — the values modal where there are Inputs to answer for, otherwise the
/// run itself, at step 0.
///
/// A free function because two buttons start a run now. `▶` takes a step at a
/// time from here on, `▶▌` goes to the end, but what it takes to *start* is the
/// same question asked once.
fn begin_evaluation(
    eval: &mut EvalState,
    state: &GraphState,
    diagnostics: &Diagnostics,
    open: &mut DiagnosticsOpen,
) {
    if is_evaluating(eval) {
        // Already showing a modal or running — ignore.
        return;
    }
    // What used to be one question asked here — is anything wired to the Output —
    // is now the whole of what `lint` finds, and it is asked of the graph
    // standing still rather than discovered a step into the run.
    //
    // No modal. A modal names one thing, has to be dismissed before the graph
    // can be looked at, and would take the list with it; the panel is already
    // on screen, says all of them at once, and each row goes to the cell it is
    // about. Unfolding it is the whole of the answer — the press is not
    // ignored, it is answered somewhere the answer can be acted on.
    if diagnostics.blocking() {
        open.0 = true;
        return;
    }
    // Flatten pattern sub-scenes in so eval and var-decl collection see every
    // node, not just the program-level ones.
    let graph = state.root_graph().flattened_graph();
    let inputs = infer::collect_inputs(&graph);
    if !inputs.is_empty() {
        eval.phase = EvalPhase::InputPrompt {
            inputs: inputs
                .into_iter()
                .map(|(id, _name)| (id, String::new()))
                .collect(),
        };
        return;
    }
    // A program with no Inputs still opens on step 0. There is nothing waiting
    // at its edges to look at, which is what a program given nothing looks like
    // — and the alternative is starting such a run one step in while every other
    // run starts at zero, so that the number on screen would mean two things.
    eval.phase = EvalPhase::Running {
        states: vec![eval::State::nothing_yet()],
        current: 0,
        user_input_values: std::collections::HashMap::new(),
    };
}

/// Nothing but the press. What the button *looks* like is
/// `update_step_button_visuals`' business, along with the rest of the row —
/// see the note there about why the tint used to live in each handler and no
/// longer does.
fn handle_evaluate_button(
    interaction_q: Query<&Interaction, (Changed<Interaction>, With<EvaluateButton>)>,
    mut eval: ResMut<EvalState>,
    state: Res<GraphState>,
    diagnostics: Res<Diagnostics>,
    mut open: ResMut<DiagnosticsOpen>,
) {
    if interaction_q.iter().any(|i| *i == Interaction::Pressed) {
        begin_evaluation(&mut eval, &state, &diagnostics, &mut open);
    }
}

/// Identifier of the currently displayed modal kind, used by sync_modal_ui
/// to detect phase transitions without comparing full enum payloads.
///
/// And by `keymap::Context`, for the same reason from the other side: which
/// dialog stands is all a key binding asks, never what it holds — so moving
/// the lit row of the Examples list neither respawns the modal nor rebuilds
/// the panel.
#[derive(Default, PartialEq, Eq, Clone, Copy)]
enum ModalKind {
    #[default]
    None,
    Error,
    ConfirmNew,
    Examples,
    InputPrompt,
}

fn modal_kind(phase: &EvalPhase) -> ModalKind {
    match phase {
        EvalPhase::ErrorModal(_) => ModalKind::Error,
        EvalPhase::ConfirmNew => ModalKind::ConfirmNew,
        EvalPhase::ExamplesPrompt { .. } => ModalKind::Examples,
        EvalPhase::InputPrompt { .. } => ModalKind::InputPrompt,
        _ => ModalKind::None,
    }
}

fn sync_modal_ui(
    mut commands: Commands,
    eval: Res<EvalState>,
    state: Res<GraphState>,
    ui_font: Res<UiFont>,
    modal_q: Query<Entity, With<ModalEntity>>,
    mut last_kind: Local<ModalKind>,
) {
    let kind_now = modal_kind(&eval.phase);
    if kind_now == *last_kind {
        return;
    }
    *last_kind = kind_now;
    // Tear down the previous modal.
    for e in modal_q.iter() {
        commands.entity(e).despawn();
    }

    match &eval.phase {
        EvalPhase::ErrorModal(msg) => {
            spawn_error_modal(&mut commands, &ui_font.0, msg.clone());
        }
        EvalPhase::ConfirmNew => {
            spawn_confirm_new_modal(&mut commands, &ui_font.0);
        }
        EvalPhase::ExamplesPrompt { lit } => {
            spawn_examples_modal(&mut commands, &ui_font.0, *lit);
        }
        EvalPhase::InputPrompt { inputs } => {
            let root = state.root_graph();
            let graph = root.flattened_graph();
            // Asked for by index as well as by name, and listed in the index's
            // order: the index is the one label every Input is certain to
            // have — a name may be empty and two Inputs may carry the same
            // one — so it leads, and the same number stands on the node itself.
            let mut rows: Vec<(Option<usize>, model::node::Id, String)> = inputs
                .iter()
                .map(|(id, _)| {
                    let name = match graph.nodes.get(id) {
                        Some(model::node::ENode::Input { name, .. }) => name.clone(),
                        _ => "?".to_string(),
                    };
                    (root.input_index(id), id.clone(), name)
                })
                .collect();
            // An Input with no index cannot happen — every one of them is laid
            // out in the root scope — but were it to, it sorts last rather than
            // first, where it would renumber what the eye already read.
            rows.sort_by(|(a_index, a_id, _), (b_index, b_id, _)| {
                a_index
                    .unwrap_or(usize::MAX)
                    .cmp(&b_index.unwrap_or(usize::MAX))
                    .then_with(|| a_id.cmp(b_id))
            });
            spawn_input_modal(
                &mut commands,
                &ui_font.0,
                rows.into_iter()
                    .map(|(index, id, name)| {
                        let label = match index {
                            Some(index) if name.is_empty() => format!("[{}]", index),
                            Some(index) => format!("[{}] {}", index, name),
                            None => name,
                        };
                        (id, label)
                    })
                    .collect(),
            );
        }
        _ => {}
    }
}

fn spawn_error_modal(commands: &mut Commands, font: &Handle<Font>, msg: String) {
    commands
        .spawn((
            backdrop_node(),
            BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.55)),
            GlobalZIndex(50),
            ModalEntity,
        ))
        .with_children(|root| {
            root.spawn((
                panel_node(),
                BackgroundColor(Color::srgba(0.10, 0.10, 0.16, 0.98)),
                BorderColor::all(Color::srgb(0.25, 0.25, 0.4)),
                ModalEntity,
            ))
            .with_children(|panel| {
                panel.spawn((
                    Text::new(msg),
                    text_font(font, 16.0),
                    TextColor(Color::srgb(0.95, 0.95, 1.0)),
                    Node {
                        margin: UiRect::all(Val::Px(12.0)),
                        ..default()
                    },
                    ModalEntity,
                ));
                panel
                    .spawn((modal_button(), ModalOkButton, ModalEntity))
                    .with_children(|b| {
                        b.spawn((
                            Text::new("OK"),
                            text_font(font, 14.0),
                            TextColor(Color::srgb(0.85, 0.85, 0.9)),
                        ));
                    });
            });
        });
}

/// The question a New has to get through. Same frame as the error modal, two
/// buttons instead of one, and the affirmative one named after what it does
/// rather than after agreeing — "Discard" is the fact of the matter, and the
/// graph is not recoverable once it is pressed.
fn spawn_confirm_new_modal(commands: &mut Commands, font: &Handle<Font>) {
    commands
        .spawn((
            backdrop_node(),
            BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.55)),
            GlobalZIndex(50),
            ModalEntity,
        ))
        .with_children(|root| {
            root.spawn((
                panel_node(),
                BackgroundColor(Color::srgba(0.10, 0.10, 0.16, 0.98)),
                BorderColor::all(Color::srgb(0.25, 0.25, 0.4)),
                ModalEntity,
            ))
            .with_children(|panel| {
                panel.spawn((
                    Text::new("New"),
                    text_font(font, 20.0),
                    TextColor(Color::srgb(0.95, 0.95, 1.0)),
                    Node {
                        margin: UiRect::all(Val::Px(12.0)),
                        align_self: AlignSelf::Center,
                        ..default()
                    },
                    ModalEntity,
                ));
                panel.spawn((
                    Text::new("Discard the current graph and start over?"),
                    text_font(font, 16.0),
                    TextColor(Color::srgb(0.85, 0.85, 0.9)),
                    Node {
                        margin: UiRect::all(Val::Px(12.0)),
                        ..default()
                    },
                    ModalEntity,
                ));
                panel
                    .spawn((
                        Node {
                            flex_direction: FlexDirection::Row,
                            justify_content: JustifyContent::Center,
                            margin: UiRect::all(Val::Px(8.0)),
                            ..default()
                        },
                        ModalEntity,
                    ))
                    .with_children(|btns| {
                        btns.spawn((modal_button(), ConfirmNewButton, ModalEntity))
                            .with_children(|b| {
                                b.spawn((
                                    Text::new("Discard"),
                                    text_font(font, 14.0),
                                    TextColor(Color::srgb(0.85, 0.85, 0.9)),
                                    ModalEntity,
                                ));
                            });
                        btns.spawn((modal_button(), ModalCancelButton, ModalEntity))
                            .with_children(|b| {
                                b.spawn((
                                    Text::new("Cancel"),
                                    text_font(font, 14.0),
                                    TextColor(Color::srgb(0.85, 0.85, 0.9)),
                                    ModalEntity,
                                ));
                            });
                    });
            });
        });
}

/// The list of examples, one row per thesis figure. Same frame as the New
/// question, and it says the same thing that question says, because a row does
/// what Discard does and then builds: the graph on screen is gone once a row is
/// pressed. There is no second question — this modal is the question, and
/// Cancel is its other answer.
///
/// One text per row, number and title together: the UI font is monospaced, so
/// padding the number is what lines the titles up, and a row with one text is
/// one that `HoverInk` lights whole.
///
/// `lit` is the row the keyboard stands on, drawn lit from the start so the
/// first frame already says what `Return` would load; `sync_example_lit` keeps
/// it so as `j`/`k` move it.
fn spawn_examples_modal(commands: &mut Commands, font: &Handle<Font>, lit: usize) {
    commands
        .spawn((
            backdrop_node(),
            BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.55)),
            GlobalZIndex(50),
            ModalEntity,
        ))
        .with_children(|root| {
            root.spawn((
                panel_node(),
                BackgroundColor(Color::srgba(0.10, 0.10, 0.16, 0.98)),
                BorderColor::all(Color::srgb(0.25, 0.25, 0.4)),
                ModalEntity,
            ))
            .with_children(|panel| {
                panel.spawn((
                    Text::new("Examples"),
                    text_font(font, 20.0),
                    TextColor(Color::srgb(0.95, 0.95, 1.0)),
                    Node {
                        margin: UiRect::all(Val::Px(12.0)),
                        align_self: AlignSelf::Center,
                        ..default()
                    },
                    ModalEntity,
                ));
                panel.spawn((
                    Text::new("Loading an example discards the current graph."),
                    text_font(font, 14.0),
                    TextColor(INK_DIM),
                    Node {
                        margin: UiRect::axes(Val::Px(12.0), Val::Px(4.0)),
                        ..default()
                    },
                    ModalEntity,
                ));
                panel
                    .spawn((
                        Node {
                            flex_direction: FlexDirection::Column,
                            margin: UiRect::axes(Val::Px(8.0), Val::Px(8.0)),
                            ..default()
                        },
                        ModalEntity,
                    ))
                    .with_children(|list| {
                        // The font is monospaced, so padding the names to the
                        // longest one puts the figure numbers in a column.
                        let name_width = example::CATALOGUE
                            .iter()
                            .map(|entry| entry.name.chars().count())
                            .max()
                            .unwrap_or(0);
                        for (index, entry) in example::CATALOGUE.iter().enumerate() {
                            let (fill, ink) = example_row_look(index == lit);
                            list.spawn((
                                Button,
                                Node {
                                    padding: UiRect::axes(Val::Px(4.0), Val::Px(4.0)),
                                    border_radius: BorderRadius::all(Val::Px(3.0)),
                                    ..default()
                                },
                                BackgroundColor(fill.rest),
                                fill,
                                ink,
                                ExampleOption(index),
                                ModalEntity,
                            ))
                            .with_children(|row| {
                                row.spawn((
                                    Text::new(format!(
                                        "{:<name_width$}  {}",
                                        entry.name,
                                        entry.figure_numbers()
                                    )),
                                    text_font(font, 14.0),
                                    TextColor(ink.rest),
                                    ModalEntity,
                                ));
                            });
                        }
                    });
                panel
                    .spawn((
                        Node {
                            flex_direction: FlexDirection::Row,
                            justify_content: JustifyContent::Center,
                            margin: UiRect::all(Val::Px(8.0)),
                            ..default()
                        },
                        ModalEntity,
                    ))
                    .with_children(|btns| {
                        btns.spawn((modal_button(), ModalCancelButton, ModalEntity))
                            .with_children(|b| {
                                b.spawn((
                                    Text::new("Cancel"),
                                    text_font(font, 14.0),
                                    TextColor(Color::srgb(0.85, 0.85, 0.9)),
                                    ModalEntity,
                                ));
                            });
                    });
            });
        });
}

/// How an Examples row answers the pointer, lit by the keyboard or not.
///
/// The lit row rests where a hovered one is lifted to, and lifts a little
/// further under the pointer — `menu_row_look`'s arrangement, for its reason:
/// a painter that sent the lit row back to transparent as the pointer left it
/// would unlight the row `Return` is about to load.
fn example_row_look(lit: bool) -> (HoverFill, HoverInk) {
    if lit {
        (
            HoverFill {
                rest: ROW_HOT,
                hot: Color::srgba(0.26, 0.26, 0.36, 0.95),
            },
            HoverInk {
                rest: INK_HOT,
                hot: INK_HOT,
            },
        )
    } else {
        (
            HoverFill {
                rest: FILL_NONE,
                hot: ROW_HOT,
            },
            HoverInk {
                rest: INK_BRIGHT,
                hot: INK_HOT,
            },
        )
    }
}

/// Keep the Examples list lit on the row the keyboard stands on.
///
/// A second writer of these rows' colours beside `paint_hover`, and the one
/// arrangement in which two writers cannot take turns: this rewrites the
/// `HoverFill` and `HoverInk` that `paint_hover` reads, and paints from the
/// same `Interaction` that it would. Whichever of the two runs last in a frame
/// paints what the other would have.
///
/// Asked every frame rather than on a change of `EvalState`, which is written
/// mutably all over and so changes far more often than the lit row does; a row
/// that already looks right is compared and left alone.
fn sync_example_lit(
    eval: Res<EvalState>,
    mut row_q: Query<(
        &ExampleOption,
        &Interaction,
        &mut HoverFill,
        &mut HoverInk,
        &mut BackgroundColor,
        &Children,
    )>,
    mut ink_q: Query<&mut TextColor>,
) {
    let EvalPhase::ExamplesPrompt { lit } = &eval.phase else {
        return;
    };
    for (option, interaction, mut fill, mut ink, mut bg, children) in row_q.iter_mut() {
        let (want_fill, want_ink) = example_row_look(option.0 == *lit);
        if fill.rest == want_fill.rest && fill.hot == want_fill.hot && ink.rest == want_ink.rest {
            continue;
        }
        *fill = want_fill;
        *ink = want_ink;
        let hot = matches!(*interaction, Interaction::Hovered | Interaction::Pressed);
        bg.0 = if hot { fill.hot } else { fill.rest };
        let wanted = if hot { ink.hot } else { ink.rest };
        for child in children.iter() {
            if let Ok(mut color) = ink_q.get_mut(child) {
                color.0 = wanted;
            }
        }
    }
}

fn spawn_input_modal(
    commands: &mut Commands,
    font: &Handle<Font>,
    rows: Vec<(model::node::Id, String)>,
) {
    commands
        .spawn((
            backdrop_node(),
            BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.55)),
            GlobalZIndex(50),
            ModalEntity,
        ))
        .with_children(|root| {
            root.spawn((
                panel_node(),
                BackgroundColor(Color::srgba(0.10, 0.10, 0.16, 0.98)),
                BorderColor::all(Color::srgb(0.25, 0.25, 0.4)),
                ModalEntity,
            ))
            .with_children(|panel| {
                panel.spawn((
                    Text::new("Enter values for the inputs:"),
                    text_font(font, 16.0),
                    TextColor(Color::srgb(0.95, 0.95, 1.0)),
                    Node {
                        margin: UiRect::all(Val::Px(8.0)),
                        ..default()
                    },
                    ModalEntity,
                ));
                for (order, (node_id, name)) in rows.into_iter().enumerate() {
                    panel
                        .spawn((
                            Node {
                                flex_direction: FlexDirection::Row,
                                align_items: AlignItems::Center,
                                margin: UiRect::axes(Val::Px(8.0), Val::Px(4.0)),
                                ..default()
                            },
                            ModalEntity,
                        ))
                        .with_children(|row| {
                            row.spawn((
                                Text::new(format!("{}:", name)),
                                text_font(font, 14.0),
                                TextColor(Color::srgb(0.85, 0.85, 0.9)),
                                Node {
                                    // Wide enough for the index that now leads
                                    // the name: at this size the bracketed
                                    // number costs about four characters, and
                                    // a column that cannot hold it wraps the
                                    // label onto a second line and pulls the
                                    // field beside it out of line.
                                    width: Val::Px(150.0),
                                    ..default()
                                },
                                ModalEntity,
                            ));
                            row.spawn((
                                Button,
                                Node {
                                    padding: UiRect::axes(Val::Px(8.0), Val::Px(4.0)),
                                    min_width: Val::Px(180.0),
                                    border: UiRect::all(Val::Px(1.5)),
                                    border_radius: BorderRadius::all(Val::Px(4.0)),
                                    ..default()
                                },
                                BackgroundColor(Color::srgba(0.06, 0.06, 0.12, 0.95)),
                                BorderColor::all(Color::srgb(0.12, 0.12, 0.24)),
                                TextInputBox,
                                TextInput {
                                    value: String::new(),
                                    // The first field opens focused, so the
                                    // modal can be answered without the mouse:
                                    // `e`, the values, `Return`.
                                    focused: order == 0,
                                    cursor: 0,
                                },
                                ModalInputValue { node_id, order },
                                ModalEntity,
                            ))
                            .with_children(|input| {
                                input.spawn((
                                    Text::new(""),
                                    text_font(font, 14.0),
                                    TextColor(Color::srgb(0.91, 0.89, 0.87)),
                                    TextInputDisplay,
                                    ModalEntity,
                                ));
                            });
                        });
                }
                panel
                    .spawn((
                        Node {
                            flex_direction: FlexDirection::Row,
                            justify_content: JustifyContent::FlexEnd,
                            margin: UiRect::all(Val::Px(8.0)),
                            ..default()
                        },
                        ModalEntity,
                    ))
                    .with_children(|btns| {
                        btns.spawn((modal_button(), ModalCancelButton, ModalEntity))
                            .with_children(|b| {
                                b.spawn((
                                    Text::new("Cancel"),
                                    text_font(font, 14.0),
                                    TextColor(Color::srgb(0.85, 0.85, 0.9)),
                                ));
                            });
                        btns.spawn((modal_button(), ModalEvaluateButton, ModalEntity))
                            .with_children(|b| {
                                b.spawn((
                                    Text::new("Evaluate"),
                                    text_font(font, 14.0),
                                    TextColor(Color::srgb(0.85, 0.85, 0.9)),
                                ));
                            });
                    });
            });
        });
}

fn backdrop_node() -> Node {
    Node {
        position_type: PositionType::Absolute,
        top: Val::Px(0.0),
        left: Val::Px(0.0),
        width: Val::Percent(100.0),
        height: Val::Percent(100.0),
        justify_content: JustifyContent::Center,
        align_items: AlignItems::Center,
        ..default()
    }
}

fn panel_node() -> Node {
    Node {
        flex_direction: FlexDirection::Column,
        align_items: AlignItems::Stretch,
        padding: UiRect::all(Val::Px(16.0)),
        min_width: Val::Px(360.0),
        border_radius: BorderRadius::all(Val::Px(8.0)),
        border: UiRect::all(Val::Px(1.0)),
        ..default()
    }
}

/// A button inside a modal: its shape, its fill, and how it answers the
/// pointer — a bundle rather than a `Node`, because all six of them are the
/// same button and the three things that made them one were being written out
/// six times. The margin is what separates it from `chrome_button_node`: a
/// modal's buttons stand in a row that sets no gap of its own.
fn modal_button() -> impl Bundle {
    (
        Button,
        Node {
            padding: UiRect::axes(Val::Px(14.0), Val::Px(8.0)),
            margin: UiRect::axes(Val::Px(6.0), Val::Px(0.0)),
            border_radius: BorderRadius::all(Val::Px(6.0)),
            ..default()
        },
        BackgroundColor(MODAL_REST),
        HoverFill {
            rest: MODAL_REST,
            hot: MODAL_HOT,
        },
        HoverInk {
            rest: INK_BRIGHT,
            hot: INK_HOT,
        },
    )
}

/// Ask before resetting. The question is a modal phase like any other, so
/// everything that already steps aside for a modal steps aside for this one
/// too; `handle_confirm_new_button` is what carries it out.
///
/// A run owns the graph, so it refuses then. `Explore` does not: its read-only
/// promise is about edits under a flying camera, and starting over is not an
/// edit of the graph — it is another graph, and asked about first.
fn handle_new_button(
    interaction_q: Query<&Interaction, (Changed<Interaction>, With<NewButton>)>,
    mut eval: ResMut<EvalState>,
) {
    if is_evaluating(&eval) {
        return;
    }
    if interaction_q.iter().any(|i| *i == Interaction::Pressed) {
        eval.phase = EvalPhase::ConfirmNew;
    }
}

/// Open the Examples list, under the same one refusal as New: a run owns the
/// graph. `Explore` lets it open, for the reason `handle_new_button` gives.
fn handle_examples_button(
    interaction_q: Query<&Interaction, (Changed<Interaction>, With<ExamplesButton>)>,
    mut eval: ResMut<EvalState>,
) {
    if is_evaluating(&eval) {
        return;
    }
    if interaction_q.iter().any(|i| *i == Interaction::Pressed) {
        eval.phase = EvalPhase::ExamplesPrompt { lit: 0 };
    }
}

/// The top bar's two buttons, and the thing they could not say: that a run has
/// taken them.
///
/// Help stood beside New until the bar along the bottom edge took the job over;
/// Examples stands there now. The argument is the same for both: their handlers
/// refuse to act while `is_evaluating`, and the bar is *not* hidden for it —
/// `sync_editor_chrome` steps aside for a modal or a screenshot, and a
/// `Running` phase is neither. So it stood there answering the pointer and
/// doing nothing. A `HoverFill` would have kept that promise; this keeps the
/// one `update_step_button_visuals` settled on for the transport row instead:
/// one writer, three states, the switched-off one first, because it outranks
/// wherever the pointer is.
///
/// No `Changed<Interaction>` filter: what turns it grey is the phase, and a
/// phase moves without the pointer moving with it.
fn sync_chrome_buttons(
    eval: Res<EvalState>,
    mut button_q: Query<
        (&Interaction, &mut BackgroundColor, &Children),
        Or<(With<NewButton>, With<ExamplesButton>)>,
    >,
    mut text_color_q: Query<&mut TextColor>,
) {
    let enabled = !is_evaluating(&eval);
    for (interaction, mut bg, children) in button_q.iter_mut() {
        let (fill, ink) = match (enabled, interaction) {
            (false, _) => (CONTROL_OFF, INK_OFF),
            (true, Interaction::Hovered | Interaction::Pressed) => (CONTROL_HOT, INK_HOT),
            (true, Interaction::None) => (CONTROL_REST, INK_BRIGHT),
        };
        if bg.0 != fill {
            bg.0 = fill;
        }
        let Ok(mut color) = text_color_q.get_mut(children[0]) else {
            continue;
        };
        if color.0 != ink {
            color.0 = ink;
        }
    }
}

/// Replace the program with a fresh one: what a New does, and what loading an
/// example does before it builds.
///
/// Only the root sub-layout is replaced; the wrapper and its `root_id` stand,
/// which is what keeps the caret's addresses meaning the same thing. The id
/// domains are threaded through rather than reset, so an id minted before the
/// New can never collide with one minted after it.
///
/// The run is not ended here. Both callers are pressed from a modal, so the
/// phase is that modal's, and each sets it to `Idle` itself.
fn start_over(state: &mut GraphState, pick: &mut PickState) {
    let node_id_domain = state.node_id_domain.clone();
    let anchor_id_domain = state.anchor_id_domain.clone();
    let (fresh, new_node_id_domain, new_anchor_id_domain) =
        layout::LayoutGraph::new(node_id_domain, anchor_id_domain);
    *state.root_graph_mut() = fresh;
    state.node_id_domain = new_node_id_domain;
    state.anchor_id_domain = new_anchor_id_domain;
    pick.selected_pos = IVec3::ZERO;
    state.resettle();
}

/// Carry out the New that was asked about. See `start_over`.
///
/// No guard: the button only exists while the modal stands, and
/// `handle_new_button` refuses to open that modal while a run owns the graph.
fn handle_confirm_new_button(
    interaction_q: Query<&Interaction, (Changed<Interaction>, With<ConfirmNewButton>)>,
    mut state: ResMut<GraphState>,
    mut rebuild: ResMut<NeedsRebuild>,
    mut pick: ResMut<PickState>,
    mut eval: ResMut<EvalState>,
) {
    if interaction_q.iter().any(|i| *i == Interaction::Pressed) {
        discard_graph(&mut state, &mut pick, &mut rebuild, &mut eval);
    }
}

/// What `Discard` and `Return` on the New question both do: start over, and
/// close the question. One function, so that the key and the button beside it
/// cannot come to mean two things.
fn discard_graph(
    state: &mut GraphState,
    pick: &mut PickState,
    rebuild: &mut NeedsRebuild,
    eval: &mut EvalState,
) {
    start_over(state, pick);
    rebuild.0 = true;
    eval.phase = EvalPhase::Idle;
}

/// Load the example whose row was pressed. See `load_example`.
///
/// Only while the list stands; `Explore` does not refuse it, for the reason
/// `handle_new_button` gives.
fn handle_example_option(
    interaction_q: Query<(&Interaction, &ExampleOption), Changed<Interaction>>,
    mut state: ResMut<GraphState>,
    mut rebuild: ResMut<NeedsRebuild>,
    mut pick: ResMut<PickState>,
    mut eval: ResMut<EvalState>,
) {
    if !matches!(eval.phase, EvalPhase::ExamplesPrompt { .. }) {
        return;
    }
    let Some(entry) = interaction_q
        .iter()
        .find(|(interaction, _)| **interaction == Interaction::Pressed)
        .and_then(|(_, option)| example::CATALOGUE.get(option.0))
    else {
        return;
    };
    load_example(entry, &mut state, &mut pick, &mut rebuild, &mut eval);
}

/// Start over exactly as New does, then let the example build onto the fresh
/// graph, and close the list. A pressed row and `Return` on the lit one both
/// come here.
fn load_example(
    entry: &example::Example,
    state: &mut GraphState,
    pick: &mut PickState,
    rebuild: &mut NeedsRebuild,
    eval: &mut EvalState,
) {
    start_over(state, pick);
    // A step the editor refuses leaves the graph as far as it got. That is a
    // bug in the example, not a state a user meets, and the half-built graph
    // is the quickest way to see which step it was.
    match (entry.build)(state, pick) {
        Ok(()) => info!("loaded example {}", entry.name),
        Err(step) => warn!("example {} stopped: {step}", entry.name),
    }
    // The builder walked the caret all over the program; a figure starts with
    // it at the origin, in the top-level volume, the way a New leaves it.
    pick.selected_pos = IVec3::ZERO;
    rebuild.0 = true;
    eval.phase = EvalPhase::Idle;
}

/// Sole writer of every `EditorChrome` node's `display`.
///
/// Two reasons and one answer: a modal owns the screen, or the point is that
/// nothing of the editor is on it at all. Both say the same thing about the
/// chrome, so both are decided here rather than at each widget.
fn sync_editor_chrome(
    eval: Res<EvalState>,
    screenshot: Res<ScreenshotMode>,
    mut hideable: Query<&mut Node, With<EditorChrome>>,
    mut last_hidden: Local<Option<bool>>,
) {
    let hidden = modal_is_open(&eval) || screenshot.active();
    if *last_hidden == Some(hidden) {
        return;
    }
    *last_hidden = Some(hidden);
    let d = if hidden { Display::None } else { Display::Flex };
    for mut n in hideable.iter_mut() {
        n.display = d;
    }
}

/// What the button does, and nothing about how it looks: `modal_button` hands
/// every one of them a `HoverFill`, and `paint_hover` is their only painter. A
/// modal button is only on screen while its own modal is, so there is no state
/// here for a look to depend on — which is the whole condition `HoverFill`
/// states for itself.
fn handle_modal_ok_button(
    interaction_q: Query<&Interaction, (Changed<Interaction>, With<ModalOkButton>)>,
    mut eval: ResMut<EvalState>,
) {
    if interaction_q.iter().any(|i| *i == Interaction::Pressed) {
        eval.phase = EvalPhase::Idle;
    }
}

fn handle_modal_cancel_button(
    interaction_q: Query<&Interaction, (Changed<Interaction>, With<ModalCancelButton>)>,
    mut eval: ResMut<EvalState>,
) {
    if interaction_q.iter().any(|i| *i == Interaction::Pressed) {
        eval.phase = EvalPhase::Idle;
    }
}

fn handle_modal_evaluate_button(
    interaction_q: Query<&Interaction, (Changed<Interaction>, With<ModalEvaluateButton>)>,
    mut eval: ResMut<EvalState>,
    state: Res<GraphState>,
    input_q: Query<(&ModalInputValue, &TextInput)>,
) {
    if interaction_q.iter().any(|i| *i == Interaction::Pressed) {
        submit_input_values(
            &mut eval,
            &state,
            input_q
                .iter()
                .map(|(m, input)| (&m.node_id, input.value.as_str())),
        );
    }
}

/// Answer the values modal: parse what was typed against each Input's declared
/// type and begin the run on step 0, or name what did not parse. The
/// `Evaluate` button and `Return` in the modal both come here.
fn submit_input_values<'a>(
    eval: &mut EvalState,
    state: &GraphState,
    values: impl Iterator<Item = (&'a model::node::Id, &'a str)>,
) {
    let graph = state.root_graph().flattened_graph();
    let mut user_input_values: std::collections::HashMap<model::node::Id, eval::EValue> =
        std::collections::HashMap::new();
    let mut parse_errors: Vec<String> = Vec::new();
    for (node_id, typed) in values {
        if let Some(model::node::ENode::Input { r#type, name, .. }) = graph.nodes.get(node_id) {
            // An Input that declares nothing has nothing to parse the
            // answer as. Like a cast with no target, that is a half-built
            // node and so an error of the graph, not a `none` travelling
            // along an edge.
            let Some(r#type) = r#type else {
                parse_errors.push(format!("{}: no type declared", name));
                continue;
            };
            match eval::EValue::parse(r#type, typed) {
                Ok(value) => {
                    user_input_values.insert(node_id.clone(), value);
                }
                Err(error) => parse_errors.push(format!("{}: {}", name, error)),
            }
        }
    }
    if !parse_errors.is_empty() {
        eval.phase = EvalPhase::ErrorModal(parse_errors.join("\n"));
    } else {
        eval.phase = EvalPhase::Running {
            states: vec![eval::State::nothing_yet()],
            current: 0,
            user_input_values,
        };
    }
}

/// The keyboard's half of the four dialogs: the values modal and the error
/// modal on the way into a run and out of one, and the New question and the
/// Examples list in front of a fresh graph. Without it, `e` on a program with
/// Inputs opened a modal only the mouse could answer, and New and Examples
/// could not be answered from the keyboard at all.
///
/// Which key does what is `keymap::BINDINGS`' to say, as it is for every other
/// system that reads the keyboard: the dialog is a field of `keymap::Context`,
/// the editor's rows step aside while one stands, and the dialog's own rows
/// are the only ones `resolve` can answer with. So the panel shows these keys
/// while the dialog is open, and the README lists them from the same rows.
///
/// Every arm calls what the button beside it calls — `submit_input_values` for
/// `Evaluate`, `discard_graph` for `Discard`, `load_example` for a row — so a
/// key and its button cannot come to mean two things.
///
/// After `text_input_keyboard`, so that what was typed in the same batch as
/// the `Return` is in the fields when they are read.
///
/// The context is asked afresh per message, as the editor's systems ask it: a
/// `Return` that answers one dialog may open another, and the keys behind it
/// in the batch are that one's.
#[allow(clippy::too_many_arguments)]
fn handle_modal_keys(
    mut key_events: MessageReader<KeyboardInput>,
    keys: Res<ButtonInput<KeyCode>>,
    mut eval: ResMut<EvalState>,
    mode: Res<EditorMode>,
    mut state: ResMut<GraphState>,
    mut pick: ResMut<PickState>,
    prompt: Res<InsertPrompt>,
    draft: Res<DraftState>,
    mut rebuild: ResMut<NeedsRebuild>,
    orbit: Res<camera::OrbitCamera>,
    mut input_q: Query<(&ModalInputValue, &mut TextInput)>,
) {
    let mods = keymap::Mods {
        shift: keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight),
        ctrl: keys.pressed(KeyCode::ControlLeft) || keys.pressed(KeyCode::ControlRight),
    };
    for ev in key_events.read() {
        if ev.state != bevy::input::ButtonState::Pressed {
            continue;
        }
        let context = keymap::context(
            mode_now(*mode, &eval),
            modal_kind(&eval.phase),
            &state,
            &pick,
            &prompt,
            &draft,
            alt_held(&keys),
            exploring(&orbit),
        );
        let Some((action, binding)) = keymap::resolve(&context, &ev.logical_key, mods) else {
            continue;
        };
        if binding.once && ev.repeat {
            continue;
        }
        match action {
            keymap::Action::CloseModal => eval.phase = EvalPhase::Idle,
            keymap::Action::SubmitValues => {
                let mut fields: Vec<(usize, model::node::Id, String)> = input_q
                    .iter()
                    .map(|(m, input)| (m.order, m.node_id.clone(), input.value.clone()))
                    .collect();
                fields.sort_by_key(|(order, _, _)| *order);
                submit_input_values(
                    &mut eval,
                    &state,
                    fields.iter().map(|(_, id, typed)| (id, typed.as_str())),
                );
            }
            keymap::Action::FieldStep => {
                let count = input_q.iter().count();
                if count == 0 {
                    continue;
                }
                // From the focused field, or from before the first one when
                // none is — so `Tab` lands on the first and `Shift+Tab` on the
                // last.
                let from = input_q
                    .iter()
                    .find(|(_, input)| input.focused)
                    .map(|(m, _)| m.order);
                let to = match (from, mods.shift) {
                    (Some(at), false) => (at + 1) % count,
                    (Some(at), true) => (at + count - 1) % count,
                    (None, false) => 0,
                    (None, true) => count - 1,
                };
                for (m, mut input) in input_q.iter_mut() {
                    let focused = m.order == to;
                    if input.focused != focused {
                        input.focused = focused;
                        if focused {
                            input.cursor = input.value.len();
                        }
                    }
                }
            }
            keymap::Action::DiscardGraph => {
                discard_graph(&mut state, &mut pick, &mut rebuild, &mut eval);
            }
            // Stopping at either end rather than wrapping round, unlike `Tab`
            // in the values modal: a held `j` is how the last row is reached,
            // and a list that wrapped would carry it past and back to the top.
            keymap::Action::ExampleStep(delta) => {
                let last = example::CATALOGUE.len().saturating_sub(1);
                if let EvalPhase::ExamplesPrompt { lit } = &mut eval.phase {
                    *lit = lit.saturating_add_signed(delta).min(last);
                }
            }
            keymap::Action::LoadExample => {
                let EvalPhase::ExamplesPrompt { lit } = &eval.phase else {
                    continue;
                };
                let Some(entry) = example::CATALOGUE.get(*lit) else {
                    continue;
                };
                load_example(entry, &mut state, &mut pick, &mut rebuild, &mut eval);
            }
            // Everything else is the editor's, the caret's, the wiring's or
            // the run's, and no dialog is open for it to be this system's.
            _ => {}
        }
    }
}

/// End the screenshot mode at the first sign of life.
///
/// The input is not swallowed: it does whatever it normally does, and the mode
/// ending is a side effect of the editor being used again rather than a command
/// of its own. That is also why no system ordering is needed — nothing here
/// races anything, and a `MessageReader` carries its own cursor, so the camera
/// draining motion for itself does not drain it for us.
///
/// The readers are drained whatever the mode, because a message lives two
/// frames: left standing, the movement that reached for the button would be
/// waiting the moment the mode began, and end it before the grace could.
fn end_screenshot_mode(
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    mouse: Res<ButtonInput<MouseButton>>,
    mut motion: MessageReader<MouseMotion>,
    mut wheel: MessageReader<MouseWheel>,
    mut screenshot: ResMut<ScreenshotMode>,
    mut rebuild: ResMut<NeedsRebuild>,
) {
    // `fold` and `count`, not `any`/`next`: both have to walk the whole queue.
    // A short-circuiting read leaves the rest of it standing for next frame,
    // and next frame it would end a mode that had only just begun.
    let moved = motion
        .read()
        .fold(false, |seen, m| seen || m.delta != Vec2::ZERO);
    let scrolled = wheel.read().count() > 0;
    if !screenshot.listening(time.elapsed_secs()) {
        return;
    }
    let touched = moved
        || scrolled
        || keys.get_just_pressed().next().is_some()
        || mouse.get_just_pressed().next().is_some();
    if touched {
        screenshot.entered_at = None;
        rebuild.0 = true;
    }
}

/// Fill the control row with what the current phase has to offer.
///
/// Idle is `▶ ▶▌` — begin, or begin and go all the way. Running is `◀ ■ ▶ ▶▌`,
/// and `■` stands exactly where `▶` did: the same place answers "begin" and
/// "stop", so the row grows outward from a fixed point rather than shuffling
/// under the pointer. `▶▌` keeps its own place at the end throughout, because
/// it means the same thing in both.
///
/// The shapes are the ones the bundled font has, which is why they are not the
/// media-control block: it carries neither `⏭` (U+23ED) nor `⏩`, so `▶▌` is
/// U+25B6 with U+258C — a left half block, which fills the left half of its
/// cell and so sits against the triangle. Likewise `■` (U+25A0) rather than
/// `⏹`. No pause at all, and none is wanted: a run already sits on its step
/// until told to take another.
///
/// Latched on the phase, so the row is rebuilt only when it changes. The latch
/// is an `Option` rather than a `bool` so the first run fills the idle row too;
/// as a bare `bool` it would start out agreeing with "not running" and put
/// nothing on screen until the first evaluation.
fn sync_player_controls(
    mut commands: Commands,
    eval: Res<EvalState>,
    ui_font: Res<UiFont>,
    row_q: Query<Entity, With<PlayerControls>>,
    content_q: Query<Entity, With<PlayerControlsEntity>>,
    mut was_running: Local<Option<bool>>,
) {
    let running_now = matches!(eval.phase, EvalPhase::Running { .. });
    if *was_running == Some(running_now) {
        return;
    }
    *was_running = Some(running_now);
    for e in content_q.iter() {
        commands.entity(e).despawn();
    }
    let Ok(row) = row_q.single() else {
        return;
    };
    commands.entity(row).with_children(|parent| {
        if !running_now {
            spawn_control_button(parent, &ui_font.0, "\u{25B6}", EvaluateButton);
            spawn_control_button(parent, &ui_font.0, "\u{25B6}\u{258C}", FullRunButton);
            return;
        }
        // Ahead of the buttons, so it reads to the *left* of them. The row is
        // right-aligned, and a counter on the right would shove every button
        // sideways the moment "Step 9" became "Step 10". Here it grows into the
        // empty half of the box and nothing else moves — which is the whole
        // point of the row being pinned to that edge.
        //
        // Spawned empty: `update_step_button_visuals` writes it every frame, and
        // it is the only thing that knows which step the row has moved to since.
        parent.spawn((
            Text::new(""),
            text_font(&ui_font.0, 14.0),
            TextColor(Color::srgb(0.6, 0.6, 0.7)),
            StepCounterText,
            PlayerControlsEntity,
        ));
        // Prev before Exit before Next: the two arrows sit either side of the
        // step they move, and what stops the run is between them, where the
        // thing that started it stood.
        spawn_control_button(parent, &ui_font.0, "\u{25C0}", PrevStepButton);
        spawn_control_button(parent, &ui_font.0, "\u{25A0}", ExitEvaluationButton);
        spawn_control_button(parent, &ui_font.0, "\u{25B6}", NextStepButton);
        spawn_control_button(parent, &ui_font.0, "\u{25B6}\u{258C}", FullRunButton);
    });
}

fn handle_eval_step_buttons(
    prev_q: Query<&Interaction, (With<PrevStepButton>, Changed<Interaction>)>,
    next_q: Query<&Interaction, (With<NextStepButton>, Changed<Interaction>)>,
    exit_q: Query<&Interaction, (With<ExitEvaluationButton>, Changed<Interaction>)>,
    mut eval: ResMut<EvalState>,
    state: Res<GraphState>,
) {
    if exit_q.iter().any(|i| *i == Interaction::Pressed) {
        leave_evaluation(&mut eval);
        return;
    }
    if prev_q.iter().any(|i| *i == Interaction::Pressed) {
        step_back(&mut eval);
    }
    if next_q.iter().any(|i| *i == Interaction::Pressed) {
        step_next(&mut eval, &state);
    }
}

/// `■`, and `Escape` in EVALUATE: the run is dropped, and with it the mode,
/// since EVALUATE is nothing but a run being on screen (`mode_now`).
fn leave_evaluation(eval: &mut EvalState) {
    eval.phase = EvalPhase::Idle;
}

/// `◀`, and `Ctrl+h`. At step 0 there is nothing behind, and the press is
/// simply not answered — the run stays where it is.
fn step_back(eval: &mut EvalState) {
    if let EvalPhase::Running { current, .. } = &mut eval.phase {
        if *current > 0 {
            *current -= 1;
        }
    }
}

/// `Ctrl+Shift+h`: back to the step a run opens on. The history is kept, so
/// `Ctrl+l` walks forward through the same snapshots rather than computing
/// them again — a rewind, not a restart.
fn step_to_start(eval: &mut EvalState) {
    if let EvalPhase::Running { current, .. } = &mut eval.phase {
        *current = 0;
    }
}

/// `▶` while running, and `Ctrl+l`: one more step past the one on screen.
fn step_next(eval: &mut EvalState, state: &GraphState) {
    let graph = state.root_graph().flattened_graph();
    // Compute the next step first (immutable borrow of `eval.phase`), then
    // apply it — `Err` reassigns `eval.phase`, which the borrow would block.
    let step_result = if let EvalPhase::Running {
        states,
        current,
        user_input_values,
    } = &eval.phase
    {
        graph
            .nodes
            .get(&graph.output_node_id)
            .cloned()
            .map(|output_node| {
                states[*current].eval_next_step(
                    &graph,
                    user_input_values,
                    (graph.output_node_id.clone(), output_node),
                    &state.function_declarations,
                )
            })
    } else {
        None
    };
    match step_result {
        Some(Ok(next_state)) => {
            if let EvalPhase::Running {
                states, current, ..
            } = &mut eval.phase
            {
                // Only record a new snapshot if the step actually resolved
                // more nodes, so a dead `Next` press does not grow history.
                if next_state.node_ids_to_values.len() > states[*current].node_ids_to_values.len() {
                    states.truncate(*current + 1);
                    states.push(next_state);
                    *current += 1;
                }
            }
        }
        Some(Err(errors)) => {
            eval.phase = EvalPhase::ErrorModal(errors.join("\n"));
        }
        None => {}
    }
}

/// Say that the run should reach its end, and start one if none is going.
///
/// Only ever says it — `apply_run_to_end` is what does it. That split is what
/// carries the wish across the values modal: pressed on an idle graph with
/// Inputs, this opens the modal and the run begins a few presses later, with
/// nothing in between that could have remembered what was asked for.
///
/// No hover tint, like `Prev` and `Next` beside it: these three say whether they
/// can be pressed, not whether they are being looked at.
fn handle_full_run_button(
    interaction_q: Query<&Interaction, (Changed<Interaction>, With<FullRunButton>)>,
    mut eval: ResMut<EvalState>,
    state: Res<GraphState>,
    diagnostics: Res<Diagnostics>,
    mut open: ResMut<DiagnosticsOpen>,
) {
    if interaction_q.iter().any(|i| *i == Interaction::Pressed) {
        request_run_to_end(&mut eval, &state, &diagnostics, &mut open);
    }
}

/// What `▶▌` says, and `Shift+e` from NORMAL and `Ctrl+Shift+l` in EVALUATE
/// with it: begin a run if none is going, and wish it to its end.
fn request_run_to_end(
    eval: &mut EvalState,
    state: &GraphState,
    diagnostics: &Diagnostics,
    open: &mut DiagnosticsOpen,
) {
    if matches!(eval.phase, EvalPhase::Idle) {
        begin_evaluation(eval, state, diagnostics, open);
        // A graph that will not run must not be left with a standing wish to
        // run to its end: the wish would be granted the moment the last hole
        // was filled, by a press nobody made.
        if diagnostics.blocking() {
            return;
        }
    }
    eval.run_to_end = true;
}

/// Take the run to its end, one step at a time, in a single frame.
///
/// Exactly what pressing `Next` until it goes quiet would do, and for the same
/// reason: every snapshot is kept, so `Step N` lands on the last number and
/// `Prev` walks back through the run rather than jumping over it. The button
/// spares presses, not the history.
///
/// Three ways to stop, and all three are needed:
///
/// - the Output has a value, which is what being evaluated *is*;
/// - the step failed, which ends the run the way a failed `Next` does;
/// - the step resolved nothing new. This is the one that matters: a node whose
///   inputs never all arrive leaves `eval_next_step` returning the state
///   unchanged, for ever. `Next` already tests for it — a press that resolves
///   nothing does not grow the history — and here it is the difference between
///   stopping and hanging.
///
/// The cap behind them is a real bound rather than a guess: a productive round
/// resolves at least one node, so there cannot be more rounds than there are
/// nodes. It is there in case a fourth way to stand still is ever invented.
///
/// The graph is flattened once. A step never changes it, and flattening deep
/// clones every sub-layout — doing it per round would cost more than the steps.
fn apply_run_to_end(mut eval: ResMut<EvalState>, state: Res<GraphState>) {
    if !eval.run_to_end {
        return;
    }
    // Still on its way to a run — the values modal is open, and the wish waits
    // for it rather than being spent on a phase that is not one.
    if matches!(eval.phase, EvalPhase::InputPrompt { .. }) {
        return;
    }
    eval.run_to_end = false;
    if !matches!(eval.phase, EvalPhase::Running { .. }) {
        // Cancelled, or refused before it began. Nothing to run.
        return;
    }
    let graph = state.root_graph().flattened_graph();
    let Some(output_node) = graph.nodes.get(&graph.output_node_id).cloned() else {
        return;
    };
    let cap = graph.nodes.len() + 1;
    let mut rounds = 0usize;
    loop {
        if rounds >= cap {
            warn!("run to end: gave up after {} rounds without finishing", cap);
            break;
        }
        rounds += 1;
        // Computed in a block of its own so the read of `eval.phase` is over
        // before the write below — the same two-step the `Next` press takes,
        // and for the same reason.
        let stepped = {
            let EvalPhase::Running {
                states,
                current,
                user_input_values,
            } = &eval.phase
            else {
                break;
            };
            if states[*current].is_evaluated(&state.root_graph().graph) {
                break;
            }
            states[*current].eval_next_step(
                &graph,
                user_input_values,
                (graph.output_node_id.clone(), output_node.clone()),
                &state.function_declarations,
            )
        };
        let next_state = match stepped {
            Ok(next_state) => next_state,
            Err(errors) => {
                eval.phase = EvalPhase::ErrorModal(errors.join("\n"));
                break;
            }
        };
        let EvalPhase::Running {
            states, current, ..
        } = &mut eval.phase
        else {
            break;
        };
        // Nothing new resolved: the run is standing still and no further press
        // would move it either.
        if next_state.node_ids_to_values.len() <= states[*current].node_ids_to_values.len() {
            break;
        }
        states.truncate(*current + 1);
        states.push(next_state);
        *current += 1;
    }
}

fn update_step_button_visuals(
    eval: Res<EvalState>,
    state: Res<GraphState>,
    diagnostics: Res<Diagnostics>,
    // One query over the whole row rather than one per button with `Without`
    // filters of each other, which grow as the square of them. Which button an
    // entity is, it says itself; the two that are simply pressable whenever they
    // are on screen say nothing and fall through.
    mut row_q: Query<
        (
            &Interaction,
            &mut BackgroundColor,
            &Children,
            Has<PrevStepButton>,
            Has<NextStepButton>,
            Has<FullRunButton>,
            Has<EvaluateButton>,
        ),
        Or<(
            With<EvaluateButton>,
            With<PrevStepButton>,
            With<NextStepButton>,
            With<FullRunButton>,
            With<ExitEvaluationButton>,
        )>,
    >,
    mut text_color_q: Query<&mut TextColor>,
    mut counter_q: Query<&mut Text, With<StepCounterText>>,
) {
    // Running to the end is the one of the three that can be asked for with no
    // run going: it starts one. The other two only move within a run.
    // An error standing in the list above these buttons is the one reason a run
    // cannot start, and now that the list is directly over them it is worth
    // saying in the buttons too. `begin_evaluation` refuses either way — this
    // only makes the refusal visible before it is met.
    //
    // It bears only on *starting*: inside a run the graph cannot change, so a
    // diagnostic cannot appear mid-run to grey out the step that is under way.
    let startable = !diagnostics.blocking();
    let (prev_enabled, next_enabled, full_enabled, start_enabled) = match &eval.phase {
        EvalPhase::Running {
            states, current, ..
        } => {
            let next_possible = !states[*current].is_evaluated(&state.root_graph().graph);
            (*current > 0, next_possible, next_possible, startable)
        }
        EvalPhase::Idle => (false, false, startable, startable),
        // A modal owns the screen and the row is hidden behind it anyway.
        _ => (false, false, false, false),
    };
    // The index itself: snapshot 0 is a run at rest
    // (`eval::State::nothing_yet`), with the prompt's answers waiting at the
    // Inputs and nothing read yet, so step 0 is where a run honestly starts.
    //
    // A number and no total. The history grows one press at a time and its
    // length is how far the run has been stepped, not how long it is — a
    // denominator here would move as the numerator did and mean nothing.
    let counted = match &eval.phase {
        EvalPhase::Running { current, .. } => format!("Step {}", current),
        _ => String::new(),
    };
    for mut text in counter_q.iter_mut() {
        if text.0 != counted {
            text.0 = counted.clone();
        }
    }
    // Three states and one writer for all of them. It used to be two — the
    // greying here, the hover tint in each button's own handler — which left
    // `Evaluate` resting a shade darker than the `Prev` beside it, for no
    // reason either of them stated.
    let apply = |enabled: bool,
                 interaction: &Interaction,
                 bg: &mut BackgroundColor,
                 text_color: &mut TextColor| {
        let (fill, ink) = match (enabled, interaction) {
            (false, _) => (CONTROL_OFF, INK_OFF),
            (true, Interaction::Hovered | Interaction::Pressed) => (CONTROL_HOT, INK_BRIGHT),
            (true, Interaction::None) => (CONTROL_REST, INK_DIM),
        };
        bg.0 = fill;
        text_color.0 = ink;
    };
    for (interaction, mut bg, children, is_prev, is_next, is_full, is_start) in row_q.iter_mut() {
        // `Exit` falls through: it is only ever on screen during a run, and a
        // run can always be left.
        let enabled = if is_prev {
            prev_enabled
        } else if is_next {
            next_enabled
        } else if is_full {
            full_enabled
        } else if is_start {
            start_enabled
        } else {
            true
        };
        if let Ok(mut c) = text_color_q.get_mut(children[0]) {
            apply(enabled, interaction, &mut *bg, &mut *c);
        }
    }
}

/// The yellow a value a run has produced is written in. Named because the label
/// is spawned in one place and regraded in another, and the two have to agree
/// on what colour they are fading.
const VALUE_LABEL_COLOR: Color = Color::srgb(1.0, 0.95, 0.3);

fn sync_value_labels(
    mut commands: Commands,
    eval: Res<EvalState>,
    state: Res<GraphState>,
    pick: Res<PickState>,
    clipping: Res<lod::Clipping>,
    ui_font: Res<UiFont>,
    mut existing_q: Query<(Entity, &ValueLabel, &mut Text, &mut TextColor)>,
) {
    let Some((states, current)) = (match &eval.phase {
        EvalPhase::Running {
            states, current, ..
        } => Some((states, *current)),
        _ => None,
    }) else {
        for (entity, _, _, _) in existing_q.iter() {
            commands.entity(entity).despawn();
        }
        return;
    };

    // These labels outlive a rebuild — they are reconciled by hand rather than
    // cleared with the scene — so the grading has to be asked here too, and
    // asked every frame: the caret moves, the picture around it regrades, and
    // nothing else would tell a standing label about it.
    let grading = caret_grading(&state, &pick, &clipping);
    let opacity_of = |id: &model::node::Id| match state.root_graph().context_of_node(id) {
        Some(context) if grading.hidden(&context) => None,
        Some(context) => Some(grading.content(&context)),
        // A node no scope claims is not the grading's business.
        None => Some(1.0),
    };

    // What *this* step resolved, rather than everything the run knows by now.
    //
    // A snapshot is cumulative — `eval_next_step` folds the state it started
    // from into the one it hands back (`eval::State::merged_with`) — so the
    // whole history stands in every entry, and a label per entry says nothing
    // about the press that produced it. The difference to the snapshot behind
    // does: it is exactly the frontier that press resolved. Snapshot 0 has
    // nothing behind it, and there the difference is the whole of it — which
    // is nothing at all, step 0 having produced nothing. What it shows instead
    // stands on the Inputs' own front cells (`infer::Known::offered_at`), and
    // that is the right place for it: those values were not produced here, they
    // were handed in.
    //
    // The values a step is no longer the news of are not lost with their
    // label: they are written on the anchors themselves, as the literals the
    // run narrowed them to.
    let resolved_now: std::collections::HashMap<&model::node::Id, &eval::EValue> = match current {
        0 => states[0].node_ids_to_values.iter().collect(),
        n => {
            let before = &states[n - 1].node_ids_to_values;
            states[n]
                .node_ids_to_values
                .iter()
                .filter(|(node_id, _)| !before.contains_key(*node_id))
                .collect()
        }
    };

    let mut kept: std::collections::HashSet<model::node::Id> = std::collections::HashSet::new();
    for (entity, label, mut text, mut color) in existing_q.iter_mut() {
        let Some(opacity) = opacity_of(&label.node_id) else {
            // Inside a volume the grading has closed over or taken to nothing.
            // A label is screen chrome and would otherwise hang in front of a
            // box that is supposed to be shut.
            commands.entity(entity).despawn();
            continue;
        };
        if let Some(value) = resolved_now.get(&label.node_id) {
            let rendered = value.to_string();
            if text.0 != rendered {
                text.0 = rendered;
            }
            let wanted = lod::faded_color(VALUE_LABEL_COLOR, opacity);
            if color.0 != wanted {
                color.0 = wanted;
            }
            kept.insert(label.node_id.clone());
        } else {
            commands.entity(entity).despawn();
        }
    }

    // Where the new labels go, asked of every scope rather than of the root's
    // own map.
    //
    // The step driver runs on `flattened_graph()` (see the `Next` handler),
    // which holds the nodes of every branch alongside the root's: a
    // `BranchInput`, a `Tunnel`, a branch's own Output, anything built inside
    // an arm. Those live one `LayoutGraph` further in, under
    // `sub_layouts[pattern_id]`, and asking `root_graph().layout_nodes` for
    // them found nothing and said nothing about it. So a step that resolved a
    // node inside a branch grew the snapshot, advanced the history and drew
    // exactly nothing — several presses of `Next` that read as a dead button,
    // and then the answer appearing at the Output as if from nowhere.
    //
    // `walk_all` is the walk `spawn_graph_nodes` already takes, and
    // `extra_offset` is what carries a branch-local position out into the
    // world — composed exactly as `render::layoutnode_to_rendernode` composes
    // it, so a value stands over the node it belongs to whichever scope that
    // node lives in.
    //
    // Taken only when there is something new to place. This runs every frame
    // and the walk allocates; with every label already standing there is
    // nothing for it to answer.
    let missing: Vec<(&model::node::Id, &eval::EValue)> = resolved_now
        .into_iter()
        .filter(|(id, _)| !kept.contains(*id))
        .collect();
    if missing.is_empty() {
        return;
    }
    // A node's own cell, except where that is not where it answers.
    //
    // A Match hands its value out behind its arms — `match_output_z` is how far
    // behind, the same call the renderer places the anchor with — and its own
    // cell is the entry in front of them. Written there, the answer to a large
    // Match appears at the far end of the run from the branch that produced it,
    // as if the value had jumped back over everything. So it is written where
    // it is handed out, which is also the next thing anything downstream reads.
    //
    // Every other kind keeps its cell. Their outputs sit a cell or two along a
    // body the eye crosses in one go, and moving those labels would buy nothing
    // but a second rule.
    let positions: std::collections::HashMap<model::node::Id, Vec3> = state
        .layout_graph
        .walk_all()
        .into_iter()
        .map(|walked| {
            let answers_at = match walked
                .layout_graph
                .graph
                .nodes
                .get(&walked.layout_node.node_id)
            {
                Some(model::node::ENode::Match { patterns, .. }) => {
                    IVec3::new(0, 0, walked.layout_graph.match_output_z(patterns))
                }
                _ => IVec3::ZERO,
            };
            (
                walked.layout_node.node_id.clone(),
                render::cell_center_world(
                    walked.layout_node.pos + walked.extra_offset + answers_at,
                ),
            )
        })
        .collect();

    for (id, value) in missing {
        let Some(&world_pos) = positions.get(id) else {
            continue;
        };
        let Some(opacity) = opacity_of(id) else {
            continue;
        };
        commands.spawn((
            Text::new(value.to_string()),
            text_font(&ui_font.0, 28.0),
            TextColor(lod::faded_color(VALUE_LABEL_COLOR, opacity)),
            Node {
                position_type: PositionType::Absolute,
                ..default()
            },
            Visibility::Hidden,
            WorldLabel {
                world_pos,
                offset: Vec2::new(60.0, 0.0),
                align: render::LabelAlign::Centered,
            },
            ValueLabel {
                node_id: id.clone(),
            },
        ));
    }
}

/// One of the twelve dashed guides: six leaving the caret, six the pointer.
///
/// A caret says which cell is addressed; its guides say where that cell *is* —
/// how far it stands from each wall of its own scope, on all three axes at
/// once. That is the question a lone box several cells deep in a volume cannot
/// answer, and the one the wheel makes worth asking.
///
/// Persistent, like the pointer's outline and for the same reason: the hovered
/// cell changes with the mouse. The caret's six are persistent too, though its
/// cell only moves on a rebuild — one system placing all twelve is simpler than
/// two saying the same thing in two places.
#[derive(Component)]
struct GuideLine {
    /// 0 = X, 1 = Y, 2 = Z.
    axis: usize,
    /// Running toward the volume's greater face rather than its lesser one.
    greater: bool,
    /// Following the pointer rather than the caret.
    hover: bool,
}

/// The cell a guide ends on, filled in that guide's colour.
///
/// A separate entity and not a child of the line: a guide's transform is
/// stretched along one axis, and anything hanging off it would be stretched
/// with it.
#[derive(Component)]
struct GuideTile {
    axis: usize,
    greater: bool,
    hover: bool,
}

/// Build all twelve guides and their twelve tiles once, and hide them.
fn spawn_guides(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<guide::GuideMaterial>>,
    mut tile_materials: ResMut<Assets<StandardMaterial>>,
    mut kept: ResMut<PersistentAssets>,
) {
    let mesh = meshes.add(render::guide_mesh());
    kept.meshes.insert(mesh.id());
    let tile_meshes: Vec<Handle<Mesh>> = (0..3)
        .map(|axis| {
            let handle = meshes.add(render::guide_tile_mesh(axis));
            kept.meshes.insert(handle.id());
            handle
        })
        .collect();

    // Three axes, two carets. A guide's colour and the axis its dashes are
    // counted along are both fixed for its whole life, so six materials serve
    // all twelve lines — the pair leaving a cell in either direction along one
    // axis differ only by their transform.
    //
    // `Assets<GuideMaterial>` is not one of the registries `clear_scene` wipes,
    // so unlike the mesh these need no protecting.
    for (hover, level) in [(false, render::DISPLAY_WHITE), (true, render::HOVER_GREY)] {
        // Divided by the alpha it will be blended at, so what lands on screen
        // is the guide's own brightness rather than a fraction of it: a tile is
        // meant to read as its line does, filled in.
        //
        // `Assets<StandardMaterial>` *is* one of the registries `clear_scene`
        // wipes, unlike the guides' own, so this one has to be kept.
        let fill = level / render::GUIDE_TILE_ALPHA;
        let tile_material = tile_materials.add(StandardMaterial {
            base_color: Color::LinearRgba(LinearRgba::new(
                fill,
                fill,
                fill,
                render::GUIDE_TILE_ALPHA,
            )),
            alpha_mode: AlphaMode::Blend,
            cull_mode: None,
            unlit: true,
            ..default()
        });
        kept.materials.insert(tile_material.id());
        for (axis, along) in [Vec3::X, Vec3::Y, Vec3::Z].into_iter().enumerate() {
            let material = materials.add(guide::GuideMaterial::along(along, level));
            for greater in [false, true] {
                commands.spawn((
                    Mesh3d(mesh.clone()),
                    MeshMaterial3d(material.clone()),
                    Transform::default(),
                    Visibility::Hidden,
                    GuideLine {
                        axis,
                        greater,
                        hover,
                    },
                ));
                commands.spawn((
                    Mesh3d(tile_meshes[axis].clone()),
                    MeshMaterial3d(tile_material.clone()),
                    Transform::default(),
                    Visibility::Hidden,
                    GuideTile {
                        axis,
                        greater,
                        hover,
                    },
                ));
            }
        }
    }
}

/// Stretch each guide from its caret's cell to the face of the volume that
/// cell stands in.
///
/// A cell in no drawn volume has no walls to measure against, so its guides go
/// off screen rather than running to the world origin — the same reading the
/// picker takes when it drops a cell outside every volume.
fn update_guides(
    pick: Res<PickState>,
    index: Res<PickIndex>,
    screenshot: Res<ScreenshotMode>,
    guides: Res<guide::Guides>,
    mut guide_q: Query<(&GuideLine, &mut Transform, &mut Visibility), Without<GuideTile>>,
    mut tile_q: Query<(&GuideTile, &mut Transform, &mut Visibility), Without<GuideLine>>,
) {
    // Switched off, or in screenshot mode where neither caret is drawn and so
    // neither has anything to lead away from.
    let (caret, hover) = if screenshot.active() || !guides.0 {
        (None, None)
    } else {
        (
            Some(pick.selected_pos),
            pick.active().map(|candidate| candidate.cell),
        )
    };
    for (guide, mut transform, mut visibility) in guide_q.iter_mut() {
        let cell = if guide.hover { hover } else { caret };
        place_guide(
            &mut transform,
            &mut visibility,
            resolve_guide(&index, cell, guide.axis, guide.greater, false),
        );
    }
    for (tile, mut transform, mut visibility) in tile_q.iter_mut() {
        let cell = if tile.hover { hover } else { caret };
        place_guide(
            &mut transform,
            &mut visibility,
            resolve_guide(&index, cell, tile.axis, tile.greater, true),
        );
    }
}

/// Where a guide's line or its tile stands, or `None` where that direction has
/// nothing to show.
///
/// Both go through `render`'s own pair, which share a span helper — so a line
/// and the tile closing it can never disagree about whether the direction
/// exists, and a tile is never left hanging where its line was dropped.
fn resolve_guide(
    index: &PickIndex,
    cell: Option<IVec3>,
    axis: usize,
    greater: bool,
    tile: bool,
) -> Option<Transform> {
    let cell = cell?;
    let volume = index.volume_at(cell)?;
    if tile {
        render::cell_guide_tile(cell, volume.min, volume.max, axis, greater)
    } else {
        render::cell_guide(cell, volume.min, volume.max, axis, greater)
    }
}

/// Put one guide part where it belongs, or take it off screen.
fn place_guide(transform: &mut Transform, visibility: &mut Visibility, placed: Option<Transform>) {
    match placed {
        Some(next) => {
            // Guarded, like the carets': written every frame, and a
            // `Transform` written is a `Transform` changed.
            if *transform != next {
                *transform = next;
            }
            if *visibility != Visibility::Visible {
                *visibility = Visibility::Visible;
            }
        }
        None => {
            if *visibility != Visibility::Hidden {
                *visibility = Visibility::Hidden;
            }
        }
    }
}

/// Build the pointer's caret once, at the cell origin, and hide it.
///
/// The twelve edges become children, so the whole outline moves by the parent's
/// translation alone. They come out cell-local for free: `layout_to_world` is a
/// componentwise scale and therefore linear, so building them at cell `(0,0,0)`
/// and translating by `layout_to_world(cell)` is the same geometry as building
/// them at `cell`.
///
/// One material for all twelve — they are identical, and twelve copies would be
/// twelve draw batches saying the same thing. Every id is registered as
/// persistent, or the first rebuild would drop the assets out from under it.
fn spawn_hover_caret(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut kept: ResMut<PersistentAssets>,
) {
    let edges = render::cell_caret_edges_at(Vec3::ZERO, render::HOVER_GREY);
    let Some(first) = edges.first() else {
        return;
    };
    let material = materials.add(first.material.clone());
    kept.materials.insert(material.id());

    // Children hang off the cell's *centre* rather than its origin corner, so
    // the inset below shrinks the outline in place instead of dragging it
    // toward the corner.
    let centre = render::cell_centre_offset();
    commands
        .spawn((
            HoverCaret,
            Transform::from_scale(Vec3::splat(render::HOVER_CARET_INSET)),
            Visibility::Hidden,
        ))
        .with_children(|parent| {
            for edge in &edges {
                let mesh = meshes.add(edge.mesh.clone());
                kept.meshes.insert(mesh.id());
                parent.spawn((
                    Mesh3d(mesh),
                    MeshMaterial3d(material.clone()),
                    edge.transform
                        .with_translation(edge.transform.translation - centre),
                ));
            }
        });
}

/// Move the pointer's caret onto the cell the pointer is on, or take it off
/// screen.
///
/// Drawn on every cell the pointer can reach, the addressed one included. It
/// used to be held back where the two coincided, on the grounds that a second
/// mark on the cell the caret already stands on says nothing — but stepping the
/// wheel onto that cell then looked exactly like a step that did nothing, and
/// the cell read as missing from the list it is plainly in. The inset is what
/// answers the z-fighting that reasoning was really about.
///
/// Screenshot mode is the one case left: the caret itself is not built there
/// either, because the editor takes no picture of its own.
fn update_hover_caret(
    pick: Res<PickState>,
    screenshot: Res<ScreenshotMode>,
    mut caret_q: Query<(&mut Transform, &mut Visibility), With<HoverCaret>>,
) {
    let target = if screenshot.active() {
        None
    } else {
        pick.active().map(|candidate| candidate.cell)
    };
    let Ok((mut transform, mut visibility)) = caret_q.single_mut() else {
        return;
    };
    match target {
        Some(cell) => {
            let translation =
                render::layout_to_world(cell.as_vec3()) + render::cell_centre_offset();
            // Guarded, both of them: these are written every frame, and a
            // `Transform` written is a `Transform` changed.
            if transform.translation != translation {
                transform.translation = translation;
            }
            if *visibility != Visibility::Visible {
                *visibility = Visibility::Visible;
            }
        }
        None => {
            if *visibility != Visibility::Hidden {
                *visibility = Visibility::Hidden;
            }
        }
    }
}

fn clear_scene(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    rebuild: ResMut<NeedsRebuild>,
    kept: Res<PersistentAssets>,
    query_ast_entities: Query<Entity, With<SceneEntity>>,
) {
    if rebuild.0 {
        for entity in query_ast_entities.iter() {
            commands.entity(entity).despawn();
        }

        // Everything the scene put here goes, and only what said it would
        // outlive the rebuild stays — see `PersistentAssets` for why that has
        // to be stated rather than inferred from who still holds a handle.
        let mesh_ids: Vec<_> = meshes.ids().collect();
        for id in mesh_ids {
            if !kept.meshes.contains(&id) {
                meshes.remove(id);
            }
        }

        let mat_ids: Vec<_> = materials.ids().collect();
        for id in mat_ids {
            if !kept.materials.contains(&id) {
                materials.remove(id);
            }
        }
    }
}
/// Forward the whole spawn pass, once, when something has asked for it.
///
/// Note this sits at exactly sixteen system parameters, which is Bevy's limit
/// for one system. Anything `spawn_graph_nodes` needs next has to arrive
/// bundled rather than as a parameter of its own — a view-bar switch joins
/// `SceneToggles` — or this wrapper has to go, in favour of a run condition on
/// `spawn_graph_nodes` itself.
fn rebuild_scene(
    commands: Commands,
    meshes: ResMut<Assets<Mesh>>,
    materials: ResMut<Assets<StandardMaterial>>,
    materials_grid: ResMut<Assets<grid::GridMaterial>>,
    materials_edge: ResMut<Assets<edge::EdgeMaterial>>,
    images: ResMut<Assets<Image>>,
    state: Res<GraphState>,
    eval: Res<EvalState>,
    ui_font: Res<UiFont>,
    pick: Res<PickState>,
    editor_mode: Res<EditorMode>,
    screenshot: Res<ScreenshotMode>,
    toggles: SceneToggles,
    draft: Res<DraftState>,
    pick_index: ResMut<PickIndex>,
    mut rebuild: ResMut<NeedsRebuild>,
) {
    if rebuild.0 {
        spawn_graph_nodes(
            commands,
            meshes,
            materials,
            materials_grid,
            materials_edge,
            images,
            state,
            eval,
            ui_font,
            pick,
            editor_mode,
            screenshot,
            toggles,
            draft,
            pick_index,
        );
        rebuild.0 = false;
    }
}

/// Redraw when the run moves, because a step changes what the anchors say.
///
/// Watching rather than flagging. `Running` is entered from the Evaluate button
/// and from the input modal, left by `Exit Evaluation` and by any error a step
/// raises, and `current` moves under both `Prev` and `Next` — six places that
/// would each have to remember, against one that cannot forget. The pair it
/// compares is the whole of what the drawing reads out of `EvalState`.
fn sync_eval_rebuild(
    eval: Res<EvalState>,
    mut rebuild: ResMut<NeedsRebuild>,
    mut last: Local<Option<(bool, usize)>>,
) {
    let now = match &eval.phase {
        EvalPhase::Running { current, .. } => (true, *current),
        _ => (false, 0),
    };
    if *last != Some(now) {
        *last = Some(now);
        rebuild.0 = true;
    }
}

/// Where every label pinned into the scene stacks among the UI roots: below all
/// of them. A label names something in the scene and so belongs to it, under
/// whatever panel is drawn over that scene — the suggestions, the editor, a
/// menu. Without it labels stack by spawn order, and a rebuild spawns them
/// after every panel, printing them across the panels' opaque backgrounds.
const WORLD_LABEL_Z: i32 = -1;

#[derive(Component)]
#[require(GlobalZIndex = GlobalZIndex(WORLD_LABEL_Z))]
pub struct WorldLabel {
    pub world_pos: Vec3,
    pub offset: Vec2, // screen-space pixel offset
    /// Which edge of the text box `world_pos` holds in X. Y is always its
    /// middle — see `render::LabelAlign`.
    pub align: render::LabelAlign,
}

/// What a scope's surfaces carry beyond the plain grey plane: the component
/// naming their scope and the focus the caret gives it — both on all four —
/// and the footprint rects that flatten multi-cell nodes, which only the floor
/// takes.
///
/// One struct rather than four more parameters on the spawner, which is the
/// whole of why it exists.
struct ScopeSurfaces {
    scope: ScopeGridEntity,
    focus: SurfaceFocus,
    footprints: [Vec4; grid::MAX_FOOTPRINTS],
    footprint_count: u32,
}

/// Which kind of volume `spawn_volume_surfaces` frames. Both are drawn alike —
/// the same four surfaces, the same outline, the same grading — and differ in
/// what the pointer and the caret may do with them.
enum VolumeKind {
    /// A scope: a `LayoutGraph` whose cells are addressed. Its surfaces name it,
    /// take the caret's focus and can be pointed into.
    Scope(ScopeSurfaces),
    /// A Match's own volume, its envelope around the arms
    /// (`LayoutGraph::match_footprint`). The thesis gives every node a volume
    /// and nests the branch volumes inside the Match's, so the Match is drawn as
    /// one — but it is no scope: it owns no `LayoutGraph`, its cells between
    /// the arms belong to the scope around it, and nothing addresses a cell in
    /// it. So it gets no `ScopeGridEntity`, no grid lines, and no place in the
    /// pick index beyond blocking what its closed box hides. Its focus can only
    /// ever be the outline: it is the volume the caret stands in while in its
    /// envelope and outside its arms (`SurfaceFocus`).
    Match(SurfaceFocus),
}

/// How a volume's surfaces are dressed for where the caret stands.
///
/// Only the caret's own volume draws its interior grid lines: that is the one
/// whose cells are being addressed, and lines in every other volume were a
/// lattice seen through a lattice. The others keep the bare grey plane and
/// their outline, which is what still says where they are.
///
/// The caret's volume also outlines all four of its surfaces in white rather
/// than in line colour — except in screenshot mode, where nothing on screen is
/// being pointed at. Its lines stay there: they are how a cell is read, not a
/// pointer.
///
/// The two answer different questions, so they may land on different volumes.
/// The lines go with the scope whose cells the caret *addresses*
/// (`GraphState::scope_of_caret`); the outline goes with the volume the caret
/// *stands in* (`graded_caret_path`), which is the same one except inside a
/// Match's envelope: there the cells are still the scope's, but the volume the
/// caret has stepped into is the Match's.
#[derive(Clone, Copy)]
struct SurfaceFocus {
    lines_active: f32,
    border_active: f32,
}

impl SurfaceFocus {
    fn of(
        context: &[model::node::Id],
        addressed: Option<&[model::node::Id]>,
        standing_in: Option<&[model::node::Id]>,
        marking: bool,
    ) -> Self {
        let lines = Some(context) == addressed;
        let border = Some(context) == standing_in && marking;
        Self {
            lines_active: if lines { 1.0 } else { 0.0 },
            border_active: if border { 1.0 } else { 0.0 },
        }
    }
}

/// Spawn the four grid surfaces that frame one volume: the floor it stands on,
/// the back wall on its lesser-X side, and the two Z faces closing it front and
/// back.
///
/// Four for every volume there is — the program's scope, every Match and every
/// branch of every Match — so that a volume is recognisable as one wherever it
/// sits. What
/// tells them apart is `fade`, which says how much of this volume survives at
/// the distance it stands from the one the caret is in.
///
/// `tone` darkens the four surfaces the further out of the caret's volume this
/// one stands (`lod::Lod::tone`), so the rooms around the work recede.
///
/// `shell` is the other direction: a closed grey body drawn around the whole
/// volume, filling in and lightening the deeper inside the caret's own the
/// volume sits (`lod::Lod::shell_color`). At alpha `1.0` it is all there is — `spawn_graph_nodes` builds nothing
/// inside a sealed volume, so the sub-graph reads as the one node-sized box it
/// has become. `0.0` spawns none.
///
/// `kind` says whether the volume is a scope or a Match's envelope; only a
/// scope is a room the caret and the pointer enter (see `VolumeKind`).
///
/// `min`/`max` are the volume's inclusive cell bounds in coordinates `offset`
/// carries to global, always `grid_bounds()`. Cells are corner-anchored, so
/// every far edge is `max + 1`.
///
/// `fog_origin` goes to all four surfaces unchanged: it is the caret's, not the
/// volume's, and a fade that re-centred per volume would say nothing about
/// where the work is.
#[allow(clippy::too_many_arguments)]
fn spawn_volume_surfaces(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials_grid: &mut Assets<grid::GridMaterial>,
    materials: &mut Assets<StandardMaterial>,
    min: IVec3,
    max: IVec3,
    offset: IVec3,
    fade: f32,
    tone: f32,
    shell: Srgba,
    fog_origin: Vec3,
    kind: VolumeKind,
    index: &mut PickIndex,
) {
    let (tag, focus, footprints, footprint_count) = match kind {
        VolumeKind::Scope(scope) => (
            Some(scope.scope),
            scope.focus,
            scope.footprints,
            scope.footprint_count,
        ),
        VolumeKind::Match(focus) => (
            None,
            SurfaceFocus {
                // No lattice: no cell is addressed in a Match's volume.
                lines_active: 0.0,
                ..focus
            },
            [Vec4::ZERO; grid::MAX_FOOTPRINTS],
            0,
        ),
    };
    // Every surface is a scene entity; a scope's also names the scope, which
    // is what `update_grid_material` finds it by.
    fn spawn_surface(
        commands: &mut Commands,
        tag: Option<&ScopeGridEntity>,
        surface: impl Bundle,
    ) {
        let mut entity = commands.spawn((surface, SceneEntity));
        if let Some(tag) = tag {
            entity.insert(tag.clone());
        }
    }
    let size_x = (max.x - min.x + 1) as f32 * render::LAYOUT_SCALE.x.abs();
    let size_y = (max.y - min.y + 1) as f32 * render::LAYOUT_SCALE.y.abs();
    let size_z = (max.z - min.z + 1) as f32 * render::LAYOUT_SCALE.z.abs();
    // The inclusive range spans [min, max+1], so its centre is (min+max+1)/2 on
    // every axis. Where a surface pins one of the three, it takes an edge
    // instead — and which edge is the whole of what that surface says.
    let centre =
        |x: f32, y: f32, z: f32| render::layout_to_world(Vec3::new(x, y, z) + offset.as_vec3());
    let mid_x = (min.x + max.x + 1) as f32 * 0.5;
    let mid_y = (min.y + max.y + 1) as f32 * 0.5;
    let mid_z = (min.z + max.z + 1) as f32 * 0.5;

    // ── The shell. Closed where the four surfaces below are open, because it is
    // saying the opposite thing: they frame a volume to be looked into, and this
    // one stands in for a volume that is not to be. Back faces are culled, so it
    // reads as a body rather than as a room seen from inside.
    //
    // Drawn first so what follows can simply leave: by the step where the shell
    // is whole the volume itself has nothing left, and the four surfaces would
    // be four blended planes inside a closed box.
    if shell.alpha > 0.0 {
        let shell_center = centre(mid_x, mid_y, mid_z);
        commands.spawn((
            Mesh3d(meshes.add(Cuboid::new(size_x, size_y, size_z).mesh().build())),
            MeshMaterial3d(materials.add(StandardMaterial {
                base_color: shell.into(),
                unlit: true,
                // Opaque once it is whole: a sealed volume has to occlude, and a
                // blended fragment at alpha 1 still spends an OIT slot to say
                // the same thing.
                alpha_mode: if shell.alpha >= 1.0 {
                    AlphaMode::Opaque
                } else {
                    AlphaMode::Blend
                },
                ..default()
            })),
            Transform::from_translation(shell_center),
            SceneEntity,
        ));
    }

    // What the pointer may reach into, decided here and not asked a second time
    // anywhere else. The volume goes on one list or the other and the guard
    // below is the only thing that chooses, so there is no copy of this
    // condition left to fall out of step with it.
    let lifted = PickVolume {
        min: min + offset,
        max: max + offset,
    };

    // Nothing of the volume itself survives the grading. With no floor there is
    // also no way to click into it, which is the point: what is not drawn is not
    // edited either.
    //
    // Blocked rather than merely absent, because a volume is nested: its cells
    // still lie inside the bounds of the scope around it, and that one may well
    // be drawn. Saying only "not here" would leave the inside of a closed box
    // reading as ordinary empty cells of its parent.
    //
    // A Match's volume is no room to point into: the cells between its arms
    // are the scope's around it, and its arms answer for themselves. It blocks
    // only once its box is closed, because then the box hides what is in it —
    // its own patterns included — from every direction there is.
    if tag.is_none() {
        if shell.alpha >= 1.0 {
            index.blocked.push(lifted);
        }
        if fade <= 0.0 {
            return;
        }
    } else {
        if fade <= 0.0 {
            index.blocked.push(lifted);
            return;
        }
        index.volumes.push(lifted);
    }

    // Every surface is outlined at its own four edges, so together they trace
    // all twelve edges of the volume — which nothing else would: the surfaces
    // blend, never reach the depth buffer, and so stay invisible to the depth
    // cue's rim and crease. One world box, read on each surface along its own
    // two axes; those are unit world axes, so a dot product just picks the
    // coordinate and min stays min.
    //
    // `layout_range_to_world` re-normalises min/max: LAYOUT_SCALE negates Y and
    // Z, so scaling the corners individually would yield an inverted rect and
    // the shader would draw no outline at all.
    let (world_lo, world_hi) =
        render::layout_range_to_world((min + offset).as_vec3(), (max + offset).as_vec3(), 0.0);
    let surface = |axis_u: Vec3, axis_v: Vec3| grid::GridMaterial {
        border_min: Vec2::new(world_lo.dot(axis_u), world_lo.dot(axis_v)),
        border_max: Vec2::new(world_hi.dot(axis_u), world_hi.dot(axis_v)),
        border_active: focus.border_active,
        lines_active: focus.lines_active,
        ..grid::GridMaterial::scope_surface(axis_u, axis_v, fade, tone, fog_origin)
    };

    // ── The floor: the lower bounding edge of the volume's last row, so what
    // stands in it stands *on* it rather than hanging under it.
    let floor_center = centre(mid_x, (max.y + 1) as f32, mid_z);
    spawn_surface(
        commands,
        tag.as_ref(),
        (
            Mesh3d(meshes.add(Plane3d::default().mesh().size(size_x, size_z).build())),
            MeshMaterial3d(materials_grid.add(grid::GridMaterial {
                footprint_count,
                footprints,
                ..surface(Vec3::X, Vec3::Z)
            })),
            Transform::from_translation(floor_center),
        ),
    );

    // ── The back wall, on the lesser-X side. The bound camera's depth axis is
    // world X, so this is the surface the volume is seen *against* — the one
    // that says where it ends behind everything in it.
    let wall_center = centre(min.x as f32, mid_y, mid_z);
    spawn_surface(
        commands,
        tag.as_ref(),
        (
            Mesh3d(
                meshes.add(
                    // `Plane3d::new` takes half sizes and rotates a Y-up plane
                    // onto the normal, so which world axis each one lands on
                    // depends on that normal: for +X the first goes to Y and the
                    // second to Z, where the Z faces' first goes to X and second
                    // to Y.
                    Plane3d::new(Vec3::X, Vec2::new(size_y * 0.5, size_z * 0.5))
                        .mesh()
                        .build(),
                ),
            ),
            // `u` runs the way the volume does, `v` is its rows — the same
            // reading the Z faces' `(X, Y)` gives.
            MeshMaterial3d(materials_grid.add(surface(Vec3::Z, Vec3::Y))),
            Transform::from_xyz(wall_center.x, wall_center.y, wall_center.z),
        ),
    );

    // ── The two Z faces. The front one is where the volume opens — the entry
    // row's face, looking toward the origin — and the back one the far side of
    // its last cell. Both span its X and Y, so the four surfaces together frame
    // the volume without closing it off.
    let face_center = centre(mid_x, mid_y, 0.0);
    for z_cell in [min.z, max.z + 1] {
        let face_z = centre(0.0, 0.0, z_cell as f32).z;
        spawn_surface(
            commands,
            tag.as_ref(),
            (
                Mesh3d(
                    meshes.add(
                        Plane3d::new(Vec3::Z, Vec2::new(size_x * 0.5, size_y * 0.5))
                            .mesh()
                            .build(),
                    ),
                ),
                MeshMaterial3d(materials_grid.add(surface(Vec3::X, Vec3::Y))),
                Transform::from_xyz(face_center.x, face_center.y, face_z),
            ),
        );
    }
}

/// Spawn one structural link: a ribbon from `from` to `to` whose two ends may
/// wear different shapes — and, since a strand may be a conversion rather
/// than a carriage, different colours.
///
/// Two leaves and not one. Almost every link has the same type at both ends
/// and passes the same leaf twice; a cast is where they part, because what
/// leaves an input row is not what arrives at its target. Both are looked up
/// through `render::strand_color`, which is also what paints the flat anchor
/// segments the ribbon meets, so each seam falls on an exact match.
///
///
/// No `Edge` component and no parent entity. `Edge` holds an `Entity` for each
/// end, and a Pattern's band is no anchor — there is nothing to point at. A
/// link is not something the user wired, so nothing needs to pick it, follow it
/// or take it apart.
#[allow(clippy::too_many_arguments)]
fn spawn_link_ribbon(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials_edge: &mut Assets<edge::EdgeMaterial>,
    start_leaf: &infer::EType,
    end_leaf: &infer::EType,
    from: Vec3,
    to: Vec3,
    start: edge::RibbonEnd,
    end: edge::RibbonEnd,
    opacity: edge::StrandOpacity,
) {
    // A leaf that claims no row of its own — a sum type, or `Pending` — has no
    // strand to draw, and a strand has to know what it is at *both* ends
    // before it can be coloured at either.
    if edge::leaf_kind_of(start_leaf).is_none() || edge::leaf_kind_of(end_leaf).is_none() {
        return;
    }
    let curve = edge::EdgeCurve::from_endpoints(from, to);
    let (mesh, arc_total) = edge::build_tapered_ribbon_mesh(&curve, &start, &end);
    commands.spawn((
        Mesh3d(meshes.add(mesh)),
        MeshMaterial3d(materials_edge.add(edge::EdgeMaterial {
            band_color_start: render::strand_color(start_leaf).to_linear(),
            band_color_end: render::strand_color(end_leaf).to_linear(),
            time: 0.0,
            line_mode_start: start.line_mode,
            line_half_thickness: edge::RIBBON_LINE_HALF_THICKNESS_UV,
            line_mode_end: end.line_mode,
            height_start: start.height(),
            height_end: end.height(),
            arc_total,
            dash_period: 0.0,
            dash_duty: 0.0,
            opacity_start: opacity.start,
            opacity_end: opacity.end,
        })),
        SceneEntity,
    ));
}

/// Where a strand meets `anchor`, and what survives of the strand there.
///
/// A placed anchor answers with the point it was drawn at and the grading it
/// was drawn with. One the grading did not place — its node stands in a scope
/// closed over or taken to nothing — answers from the layout instead, at the
/// centre of its first cell (which is where a placed one stands too), and with
/// nothing surviving. A strand into it then fades out on the way rather than
/// being dropped whole, which is what left anchors standing at full strength
/// with nothing running out of them. Where it runs into a sealed box, the box
/// is opaque and hides the rest.
///
/// `None` only for an anchor the layout does not know at all.
fn strand_end(
    state: &GraphState,
    positions: &std::collections::HashMap<model::anchor::Id, Vec3>,
    opacities: &std::collections::HashMap<model::anchor::Id, f32>,
    anchor: &model::anchor::Id,
) -> Option<(Vec3, f32)> {
    if let Some(&placed) = positions.get(anchor) {
        return Some((placed, opacities.get(anchor).copied().unwrap_or(1.0)));
    }
    state
        .root_graph()
        .anchor_cell(anchor)
        .map(|cell| (render::cell_center_world(cell), 0.0))
}

/// Everything an edge is made of, from the two anchors it joins.
///
/// Shared by the edges the graph holds and by the one the editor is still
/// proposing. A draft drawn by machinery of its own would be a promise *about*
/// a picture instead of the picture itself — and the whole reason to draw it at
/// all is that what is promised can be looked at before it is agreed to.
///
/// `parent` is what the strands hang off. The caller owns it, because what the
/// entity *means* differs: an edge the graph holds carries `Edge`, the draft
/// carries `DraftEdge` and blinks.
#[allow(clippy::too_many_arguments)]
fn spawn_edge_strands(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials_edge: &mut Assets<edge::EdgeMaterial>,
    flat_graph: &model::expr_graph::ExprGraph,
    function_declarations: &std::collections::HashMap<
        model::function_declaration::FunctionDeclarationId,
        model::function_declaration::FunctionDeclaration,
    >,
    known: &infer::Known,
    src_id: &model::anchor::Id,
    tgt_id: &model::anchor::Id,
    from_world: Vec3,
    to_world: Vec3,
    parent: Entity,
    opacity: edge::StrandOpacity,
) {
    let src_type = infer::anchor_type(flat_graph, src_id, function_declarations)
        .unwrap_or(infer::EType::Pending);
    // The row a run settled this edge's source on, if one has. Read once
    // and used at both ends: the same narrowing has to reach the target's
    // rows, or a ribbon would leave a row that is no longer drawn or land
    // on one that is not there.
    let taken = known.at_output(flat_graph, src_id);
    let source_rows = render::drawn_rows(&src_type, taken);

    // A source type with no rows — `Pending`, or an anchor the inferer
    // could not resolve at all — leaves no row for a strand to run along.
    // Drawn all the same: what is undecided is the type, not the wiring,
    // and an edge left out reads as an edge never made. One band on the
    // anchors' own row, wearing the grey `plain_anchor_body` gives either
    // end, cut across by the pattern that says the type is still open.
    //
    // It stops short of the target, at the same boundary a mismatched strand
    // stops at: a type with no cases is accepted by no case of the anchor.
    // Both leave the same half cell open, and the dashes are what tell the
    // two apart — a solid strand is a type that does not fit, a dashed one a
    // type not known yet.
    if source_rows.is_empty() {
        let short = render::input_cell_near_boundary_world(to_world);
        spawn_pending_ribbon(
            commands,
            meshes,
            materials_edge,
            from_world,
            short,
            // A band at both ends: there is nothing to taper into, and a
            // hairline would spell a value where there is not even a type
            // yet.
            whole_row_end(from_world.y, false),
            whole_row_end(short.y, false),
            Some(parent),
            opacity,
        );
        return;
    }

    let curve = edge::EdgeCurve::from_endpoints(from_world, to_world);

    // A target that constrains nothing renders as tall as what arrives,
    // so the ribbons must use that same type — otherwise every leaf
    // would collapse onto the anchor's first row.
    let tgt_type = infer::anchor_type(flat_graph, tgt_id, function_declarations)
        .or_else(|| infer::incoming_anchor_type(flat_graph, tgt_id, function_declarations));
    let target_rows = tgt_type
        .as_ref()
        .map(|t| render::drawn_rows(t, taken))
        .unwrap_or_default();

    // graph-level literal on the source anchor. When present, the sole
    // rendered leaf swaps to the thin "value line" style — same rule
    // the anchor strands follow, via the same lookup.
    let src_graph_value = infer::anchor_literal(flat_graph, src_id, known);
    // And the literal the target's rows are drawn with, which is not the
    // source's: a parameter shows the `Integer` it declares however many `3`s
    // run into it, a Tunnel shows the `3`. Read through the call the target
    // anchor itself is drawn from, so each strand finds the shape that is
    // actually there.
    let tgt_graph_value = render::input_anchor_value(flat_graph, tgt_id, known);

    for (k, leaf) in source_rows.iter() {
        // Same row offsets the anchor strands use, so each ribbon meets
        // the strand it continues exactly — the index comes from
        // `drawn_rows` rather than from the loop, so a narrowed row is met
        // where the layout still keeps it.
        let y_src = render::leaf_row_offset(*k);
        // Which row at the target will accept this strand: the one that
        // admits it. Asked as subsumption rather than by kind because a
        // row may be a literal now — a `1` strand belongs on the `1`
        // row of a `1|2` anchor, not merely on some Integer row.
        let landing = target_rows
            .iter()
            .find(|(_, target_leaf)| infer::subsumes(target_leaf, leaf));
        let target_row = landing.map(|(idx, _)| *idx);
        // A leaf that claims no row of its own — a sum type, or `Pending` —
        // has no strand to draw.
        if edge::leaf_kind_of(leaf).is_none() {
            continue;
        }
        // Where the strand ends. A row that accepts it is reached, even at
        // another Y level. With none, the strand keeps its own row and stops
        // at the near boundary of the anchor's cell, and the half cell left
        // open there is the mismatch. It used to dock onto row 0 instead —
        // which drew a `Bool` strand consuming an `Integer` band, the one
        // thing that is not happening.
        //
        // Its own curve rather than the edge's one cut short: a curve aimed at
        // the boundary runs toward −Z as the edge's does, where cutting the
        // shared cubic at a Z would have no single answer on an edge that
        // swings back.
        let short_curve;
        let (strand_curve, y_end) = match target_row {
            Some(row) => (&curve, to_world.y + render::leaf_row_offset(row)),
            None => {
                let short = render::input_cell_near_boundary_world(to_world);
                short_curve = edge::EdgeCurve::from_endpoints(from_world, short);
                (&short_curve, short.y + y_src)
            }
        };
        // A row carrying a value is a line, a row carrying a type is a band,
        // and the strand wears at each end the shape of the row it meets
        // there. Literally the same question the anchors' own strands ask,
        // asked through the same function and of the same leaves, so a strand
        // and the rows it joins cannot end up wearing different shapes.
        //
        // Where the two differ — a literal arriving at a row of its base type
        // — the strand is the one place the line becomes the band, and it
        // does so over its whole length, the way a value entering a Match arm
        // does. Each strand decides this alone: two literals landing on one
        // band each open into the whole of it, and lie on top of each other
        // where they arrive.
        let (leaves_as_line, lands_as_line) = render::strand_ends_as_line(
            leaf,
            src_graph_value.as_deref(),
            landing.map(|(_, target_leaf)| (target_leaf, tgt_graph_value.as_deref())),
        );
        let start = whole_row_end(from_world.y + y_src, leaves_as_line);
        let end = whole_row_end(y_end, lands_as_line);
        let (mesh, arc_total) = edge::build_tapered_ribbon_mesh(strand_curve, &start, &end);
        // An edge carries one type from end to end, so both ends of the
        // ribbon are the one colour — and it is bound here rather than
        // called for twice, because the strand has to be able to say later
        // what colour it was.
        let color = render::strand_color(leaf).to_linear();
        commands.spawn((
            Mesh3d(meshes.add(mesh)),
            MeshMaterial3d(materials_edge.add(edge::EdgeMaterial {
                band_color_start: color,
                band_color_end: color,
                time: 0.0,
                // Equal at the two ends for almost every strand, and then
                // there is nothing to interpolate. The arc length is the real
                // one all the same — it is where a fragment *is*, not merely
                // what the modes are read against.
                line_mode_start: start.line_mode,
                line_half_thickness: edge::RIBBON_LINE_HALF_THICKNESS_UV,
                line_mode_end: end.line_mode,
                height_start: start.height(),
                height_end: end.height(),
                arc_total,
                dash_period: 0.0,
                dash_duty: 0.0,
                opacity_start: opacity.start,
                opacity_end: opacity.end,
            })),
            EdgeStrand {
                source_row: *k,
                target_row,
                color,
            },
            ChildOf(parent),
            SceneEntity,
        ));
    }
}

/// Spawn one pending ribbon: the connection is there, the type that would
/// colour it is not.
///
/// The twin of `spawn_link_ribbon`, and deliberately without its `leaf` — there
/// is none to ask. What it fixes instead is the one appearance every undecided
/// strand in the picture wears: the neutral grey of a pending anchor body, cut
/// across by gaps. One function for all of them, so an edge and a link cannot
/// end up saying "not decided yet" in two different ways.
///
/// `parent` is what a graph edge hangs its strands off — its `Edge` root. A
/// link passes `None`, for the reason `spawn_link_ribbon` gives just above.
#[allow(clippy::too_many_arguments)]
fn spawn_pending_ribbon(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials_edge: &mut Assets<edge::EdgeMaterial>,
    from: Vec3,
    to: Vec3,
    start: edge::RibbonEnd,
    end: edge::RibbonEnd,
    parent: Option<Entity>,
    opacity: edge::StrandOpacity,
) {
    let curve = edge::EdgeCurve::from_endpoints(from, to);
    let (mesh, arc_total) = edge::build_tapered_ribbon_mesh(&curve, &start, &end);
    // Through the same call the coloured strands go through, of the same type
    // the grey anchor bodies are drawn from, so a band and the two cells it
    // joins cannot come apart. Bound once and used at both ends: an undecided
    // strand is undecided along its whole length, and two greys read from two
    // places could drift.
    let grey = render::strand_color(&infer::EType::Pending).to_linear();
    let mut spawned = commands.spawn((
        Mesh3d(meshes.add(mesh)),
        MeshMaterial3d(materials_edge.add(edge::EdgeMaterial {
            band_color_start: grey,
            band_color_end: grey,
            time: 0.0,
            line_mode_start: start.line_mode,
            line_half_thickness: edge::RIBBON_LINE_HALF_THICKNESS_UV,
            line_mode_end: end.line_mode,
            height_start: start.height(),
            height_end: end.height(),
            arc_total,
            dash_period: edge::RIBBON_DASH_PERIOD,
            dash_duty: edge::RIBBON_DASH_DUTY,
            opacity_start: opacity.start,
            opacity_end: opacity.end,
        })),
        SceneEntity,
    ));
    if let Some(parent) = parent {
        spawned.insert(ChildOf(parent));
    }
}

/// A ribbon end that takes a whole leaf row as a band: what a strand wears
/// where nothing narrower has been said about it.
///
/// The row an undecided anchor offers is its own — `plain_anchor_body` draws
/// exactly one, a full `STRAND_BAND_HEIGHT` tall — so a pending band meets it
/// by claiming all of it.
fn whole_row_end(row_center_y: f32, as_line: bool) -> edge::RibbonEnd {
    edge::ribbon_end(row_center_y, &infer::RowSpan::FULL, as_line)
}

/// Fan a Match input's rows out onto one arm's declared-type cell: every row
/// that arm can describe gets a strand, claiming the share of the row it takes.
///
/// The Match's alone. A TypeCast used to borrow it, on the grounds that an arm
/// and a cast target make the same statement with their cell — they do not. An
/// arm **selects**, and a selection has one destination per row: the arm, or
/// nothing. A cast **converts**, and a conversion has two, the target and
/// `none`, which between them are a partition of the row. One destination
/// cannot describe two, so the cast has its own pass (`spawn_cast_links`) and
/// this one is free to say the simple thing again.
///
/// The two ways a row can end up with no coloured strand are not the same thing
/// and are not drawn the same way.
///
/// A row the arm **can never describe** gets nothing. Docking a `Bool` arm onto
/// an `Integer` band would draw the lie that it consumes it; here the gap *is*
/// the statement — the Match reads as non-exhaustive. The edge pass says the
/// same thing differently, and on purpose: a wired edge that does not fit is
/// still wired, so its strand is drawn up to the anchor's cell and stops there,
/// where an arm that does not take a row was never connected to it at all.
///
/// A cell that has **not said yet** what it describes — `declared` is `None`,
/// an arm the user has not typed — makes no such statement, and neither does a
/// row that is not there because what arrives is still `Pending`. Those get a
/// pending band: the cell is wired to the anchor either way, and only what
/// travels between them is open.
#[allow(clippy::too_many_arguments)]
fn spawn_declared_cell_links(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials_edge: &mut Assets<edge::EdgeMaterial>,
    in_pos: Vec3,
    in_rows: &[(usize, infer::EType)],
    in_value: Option<&str>,
    band_pos: Vec3,
    declared: Option<&model::r#type::EType>,
    opacity: edge::StrandOpacity,
) {
    let declared_leaf = declared.map(infer::from_model_type);
    let declared_value = declared.and_then(layout::value_of_etype);
    // Leave by the band's far face. The cell centre is the outward face, where
    // the *incoming* edge already ends.
    let from = render::anchor_body_face_world(in_pos, true);
    // The cell fills its own row whatever it declares — or fails to declare —
    // so the taper happens entirely at the anchor end.
    let cell_is_line = declared_leaf
        .as_ref()
        .is_some_and(|leaf| render::leaf_is_drawn_as_line(leaf, declared_value.as_deref()));

    // Every row the cell can take something from, not just one: an `Integer`
    // arm against a `1|2` anchor consumes both rows, and has to be seen doing
    // it or the match would read as missing an arm.
    //
    // The rows carry their own indices (`render::drawn_rows`), because a run
    // may have dropped the ones it did not take and the survivors keep the
    // places the layout gave them.
    //
    // An empty list still draws one row: an anchor whose type is undecided has
    // no leaf rows, but it still has the one its grey `plain_anchor_body` is
    // drawn on, and that is where its band leaves from.
    let rows: Vec<(usize, Option<&infer::EType>)> = if in_rows.is_empty() {
        vec![(0, None)]
    } else {
        in_rows
            .iter()
            .map(|(row, leaf)| (*row, Some(leaf)))
            .collect()
    };
    for (row, anchor_leaf) in rows {
        let row_y = in_pos.y + render::leaf_row_offset(row);
        let row_is_line =
            anchor_leaf.is_some_and(|leaf| render::leaf_is_drawn_as_line(leaf, in_value));

        // Both sides have to have spoken before the strand can carry a type:
        // what travels here is what the cell consumes, and it takes an arriving
        // type *and* a declared one to say how much of it that is.
        let (Some(anchor_leaf), Some(declared_leaf)) = (anchor_leaf, declared_leaf.as_ref()) else {
            spawn_pending_ribbon(
                commands,
                meshes,
                materials_edge,
                from,
                // A declared-type cell is drawn input-side, so its near face is
                // the cell centre — which is the face this meets.
                band_pos,
                whole_row_end(row_y, row_is_line),
                whole_row_end(band_pos.y, cell_is_line),
                None,
                opacity,
            );
            continue;
        };
        let Some(span) = infer::claimed_span(anchor_leaf, declared_leaf) else {
            continue;
        };
        spawn_link_ribbon(
            commands,
            meshes,
            materials_edge,
            anchor_leaf,
            anchor_leaf,
            from,
            band_pos,
            edge::ribbon_end(row_y, &span, row_is_line),
            whole_row_end(band_pos.y, cell_is_line),
            opacity,
        );
    }
}

/// Draw the connections a Match is made *of* rather than wired from: what
/// arrives at its input reaching each arm's band, and what each branch produces
/// reaching its output.
///
/// These are not edges. No `Edge` ever crosses a branch's volume boundary — a
/// branch reads the matched value from its own `BranchInput` instead — so the
/// edge table says nothing about them and they have to be drawn from the
/// structure itself.
///
/// What they show is a **consumption**. Each arm claims a slice of the band its
/// scrutinee arrives on (`infer::RowSpan`): a whole band for a base type, half
/// of one for `true` or `false`, and nothing at all — a line at the band's top
/// edge — for a literal of a type with infinitely many values. Claimed exactly
/// once over the anchor's whole height, the Match is exhaustive. A gap is a
/// missing arm and an overlap a redundant one, and both are left standing where
/// they can be seen rather than reported: the picture is the report, and the
/// linter that will read these same spans comes after it.
///
/// A plain `fn` and not a system: the two maps it needs are locals of
/// `spawn_graph_nodes`, and making them a resource would buy nothing but an
/// ordering constraint.
#[allow(clippy::too_many_arguments)]
fn spawn_match_links(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials_edge: &mut Assets<edge::EdgeMaterial>,
    state: &GraphState,
    flat_graph: &model::expr_graph::ExprGraph,
    known: &infer::Known,
    anchor_world_positions: &std::collections::HashMap<model::anchor::Id, Vec3>,
    anchor_opacity: &std::collections::HashMap<model::anchor::Id, f32>,
    declared_band_positions: &std::collections::HashMap<model::node::Id, Vec3>,
    grading: &lod::Lod,
) {
    let decls = &state.function_declarations;
    // `walk_all` reaches every scope with its offset already composed, and a
    // Match's Patterns always live in the same LayoutGraph the Match does
    // (`plus_match`), so a nested Match needs nothing path-aware here — it is
    // reached like any other and resolves its arms by lookup.
    for walked in state.layout_graph.walk_all() {
        // Graded with the Match where a link stays in the Match's own scope —
        // its input reaching the Patterns, which stand beside it. A leg out of
        // an arm starts two walls further in, at the branch's Output, and takes
        // that anchor's grading at its start (see below), the way an edge
        // takes each end's.
        let scope = scope_of_walk(state, &walked.context);
        if grading.hidden(scope) {
            continue;
        }
        let opacity = edge::StrandOpacity::uniform(grading.content(scope));
        let Some(model::node::ENode::Match {
            patterns,
            input_anchor,
            output_anchor,
        }) = walked
            .layout_graph
            .graph
            .nodes
            .get(&walked.layout_node.node_id)
        else {
            continue;
        };

        // ── What arrives, reaching the arms ──
        //
        // Read through the same calls the Match's own anchor is drawn from, so
        // the rows a strand aims at are the rows that are actually there — the
        // run's narrowing included, or a strand would leave a row that is no
        // longer drawn.
        let in_rows = infer::incoming_anchor_type(flat_graph, input_anchor, decls)
            .map(|t| render::drawn_rows(&t, known.at_input(flat_graph, input_anchor)))
            .unwrap_or_default();
        let in_value = infer::incoming_anchor_literal(flat_graph, input_anchor, known);
        if let Some(&in_pos) = anchor_world_positions.get(input_anchor) {
            for pattern_id in patterns {
                // An arm that declares nothing is still an arm: what reaches it
                // is undecided, not absent, and `spawn_declared_cell_links`
                // draws that as a pending band.
                let Some(model::node::ENode::Pattern {
                    r#type: arm_type, ..
                }) = flat_graph.nodes.get(pattern_id)
                else {
                    continue;
                };
                let Some(&band_pos) = declared_band_positions.get(pattern_id) else {
                    continue;
                };
                spawn_declared_cell_links(
                    commands,
                    meshes,
                    materials_edge,
                    in_pos,
                    &in_rows,
                    in_value.as_deref(),
                    band_pos,
                    arm_type.as_ref(),
                    opacity,
                );
            }
        }

        // ── What each branch produces, reaching the output ──
        //
        // The mirror image: here the branch's Output is the declared, narrow side
        // and the Match's output is the band. Several Outputs landing on one
        // output row is what sum-type normalisation looks like.
        //
        // Empty while the Match output is `Pending`, which one undecided branch
        // is enough to cause (`infer::match_output_type`). That decides which
        // *row* a strand lands on and nothing else: a branch whose own type is
        // settled still draws its strand, aimed at the anchor's own row, rather
        // than being blanked by a sibling it has nothing to do with.
        let out_rows = render::drawn_rows(
            &infer::anchor_type(flat_graph, output_anchor, decls).unwrap_or(infer::EType::Pending),
            known.at_output(flat_graph, output_anchor),
        );
        let Some(&out_pos) = anchor_world_positions.get(output_anchor) else {
            continue;
        };
        for pattern_id in patterns {
            // The whole branch resolves through the flattened graph: a Pattern
            // names its Output, an Output names its anchor, and every branch node is
            // in `flat_graph`. No layout traversal is needed for any of it.
            let Some(model::node::ENode::Pattern { output_node_id, .. }) =
                flat_graph.nodes.get(pattern_id)
            else {
                continue;
            };
            let Some(model::node::ENode::Output {
                input_anchor: output_input,
            }) = flat_graph.nodes.get(output_node_id)
            else {
                continue;
            };
            // Leaves at the branch Output's own grading and arrives at the
            // Match's, so neither anchor has the strand standing a step off it.
            // An arm the grading did not draw is still left from, fading out
            // toward it, for the reason `strand_end` gives.
            let Some((output_pos, start)) =
                strand_end(state, anchor_world_positions, anchor_opacity, output_input)
            else {
                continue;
            };
            let opacity = edge::StrandOpacity {
                start,
                end: opacity.end,
            };
            if opacity.invisible() {
                continue;
            }
            let output_value = infer::incoming_anchor_literal(flat_graph, output_input, known);
            let output_rows = infer::incoming_anchor_type(flat_graph, output_input, decls)
                .map(|t| render::drawn_rows(&t, known.at_input(flat_graph, output_input)))
                .unwrap_or_default();
            let from = render::anchor_body_face_world(output_pos, true);
            // Arrive at the output band's near face, in front of it — aiming at
            // the cell centre would run the strand through the whole band
            // before stopping at its back.
            let to = render::anchor_body_face_world(out_pos, false);

            // What travels here is what the branch produces, so the branch's
            // own Output is what is asked. Nothing wired into it, or wired and
            // itself still `Pending`, and there is a connection to draw with no
            // type to draw it in.
            if output_rows.is_empty() {
                spawn_pending_ribbon(
                    commands,
                    meshes,
                    materials_edge,
                    from,
                    to,
                    whole_row_end(output_pos.y, false),
                    whole_row_end(out_pos.y, false),
                    None,
                    opacity,
                );
                continue;
            }

            for (k, leaf) in output_rows.iter() {
                // The output has not decided what it is yet, so there is no row
                // to pick and the strand aims at the anchor's own — the same
                // fallback the edge pass uses for a leaf its target has no row
                // for. It carries the branch's own colour all the same: what
                // *this* branch produces is settled even while the union of all
                // of them is not.
                if out_rows.is_empty() {
                    let as_line = render::leaf_is_drawn_as_line(leaf, output_value.as_deref());
                    spawn_link_ribbon(
                        commands,
                        meshes,
                        materials_edge,
                        leaf,
                        leaf,
                        from,
                        to,
                        whole_row_end(output_pos.y + render::leaf_row_offset(*k), as_line),
                        // The same shape at both ends: there is nothing at the
                        // output end that could ask for a different one.
                        whole_row_end(out_pos.y, as_line),
                        opacity,
                    );
                    continue;
                }
                for (row, out_leaf) in out_rows.iter() {
                    // What this branch produces claims its share of the output
                    // row it lands on. Two branches yielding `true` and `false`
                    // cover the Bool band between them — which is why the
                    // output *is* `Bool` and not `true|false`. Two yielding `1`
                    // and `2` land on their own rows, because the output kept
                    // them apart rather than widening to `Integer`.
                    let Some(span) = infer::claimed_span(out_leaf, leaf) else {
                        continue;
                    };
                    let start = edge::ribbon_end(
                        output_pos.y + render::leaf_row_offset(*k),
                        &span,
                        render::leaf_is_drawn_as_line(leaf, output_value.as_deref()),
                    );
                    // The Match output is drawn from its type alone — deriving
                    // an extra literal for it would be constant folding — so it
                    // is a line only where its own type says so. Under a run
                    // the type *does* say so, the run having narrowed it to the
                    // value: proved rather than folded, which is the whole
                    // difference.
                    let end = edge::ribbon_end(
                        out_pos.y + render::leaf_row_offset(*row),
                        &span,
                        render::leaf_is_drawn_as_line(out_leaf, None),
                    );
                    spawn_link_ribbon(
                        commands,
                        meshes,
                        materials_edge,
                        leaf,
                        leaf,
                        from,
                        to,
                        start,
                        end,
                        opacity,
                    );
                }
            }
        }
    }
}

/// Draw the connections a TypeCast is made of: what arrives at its input
/// reaching its target cell, and what cannot get there reaching the `none` its
/// output carries.
///
/// These are not edges. No `Edge` ever runs between a cast's own cells — the
/// node *is* the connection — so the edge table says nothing about them and
/// they have to be drawn from the structure itself, the way a Match's are.
///
/// What they show is a **partition**. One input row leaves in two pieces and
/// the two pieces are the whole of it: the share that converts goes to the
/// target cell, the share that cannot goes past the cell to `none`. Past it,
/// not through it — a cast that fails never reaches its target. Which share is
/// which is `infer::cast_row_split`'s answer and nothing here re-decides it;
/// this places geometry and no more.
///
/// That both pieces come out of one call, in one pass over the row, is the
/// point and not an accident of style. They used to be worked out in two
/// places — the target leg through `spawn_declared_cell_links`, the `none` leg
/// here — and two places agreeing by convention is exactly how a `String`
/// cast to `Integer` came to be drawn twice at full height, once into the
/// target and once into `none`, as though the same values did both.
///
/// The third leg is the reverse one a Match has: target cell → output anchor,
/// the path taken when the cast succeeds. It is drawn when the output has a
/// `none` row **and** at least one input row actually arrived at the cell, and
/// both halves of that condition earn their place.
///
/// A **total** cast does without it because its target cell and its output say
/// the same thing one cell apart, and a strand between them would only spell
/// it twice. The moment a `none` row appears that stops being true: the output
/// is two rows now, no longer one statement repeated, and without this leg the
/// only strand arriving anywhere on it is the one reaching `none` — a cast
/// that could perfectly well succeed, drawn as a cast that always fails.
///
/// And a cast nothing can get through — `none` alone arriving at a cast to
/// `Integer` — has a `none` row all the same, so the first half would draw a
/// leg out of a cell that nothing ever reaches. `reaches_target` is set by the
/// loop that draws the strands rather than worked out a second time, so the
/// condition *is* the drawing and the two cannot drift apart.
///
/// A plain `fn` and not a system, for the reason `spawn_match_links` gives.
#[allow(clippy::too_many_arguments)]
fn spawn_cast_links(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials_edge: &mut Assets<edge::EdgeMaterial>,
    state: &GraphState,
    flat_graph: &model::expr_graph::ExprGraph,
    known: &infer::Known,
    anchor_world_positions: &std::collections::HashMap<model::anchor::Id, Vec3>,
    declared_band_positions: &std::collections::HashMap<model::node::Id, Vec3>,
    grading: &lod::Lod,
) {
    let decls = &state.function_declarations;
    for walked in state.layout_graph.walk_all() {
        // Graded with the cast, the same way a Match grades the legs that stay
        // in its scope — and every leg of a cast does: its cells are its own.
        let scope = scope_of_walk(state, &walked.context);
        if grading.hidden(scope) {
            continue;
        }
        let opacity = edge::StrandOpacity::uniform(grading.content(scope));
        let node_id = &walked.layout_node.node_id;
        let Some(model::node::ENode::TypeCast {
            r#type,
            input_anchor,
            output_anchor,
        }) = walked.layout_graph.graph.nodes.get(node_id)
        else {
            continue;
        };
        let Some(&in_pos) = anchor_world_positions.get(input_anchor) else {
            continue;
        };
        let Some(&band_pos) = declared_band_positions.get(node_id) else {
            continue;
        };
        // Read through the same call the cast's own input anchor is drawn from,
        // so the rows a strand aims at are the rows that are actually there.
        let in_rows = infer::incoming_anchor_type(flat_graph, input_anchor, decls)
            .map(|t| render::drawn_rows(&t, known.at_input(flat_graph, input_anchor)))
            .unwrap_or_default();
        let in_value = infer::incoming_anchor_literal(flat_graph, input_anchor, known);

        let target_leaf = r#type.as_ref().map(infer::from_model_type);
        let target_value = r#type.as_ref().and_then(layout::value_of_etype);
        // The cell fills its own row whatever it declares — or fails to
        // declare — so the taper happens entirely at the anchor end.
        let cell_is_line = target_leaf
            .as_ref()
            .is_some_and(|leaf| render::leaf_is_drawn_as_line(leaf, target_value.as_deref()));

        // Held as options rather than behind a `continue`: a total cast has no
        // `none` row and still has strands to draw, and an output that has not
        // been placed must not take the target leg down with it.
        let out_pos = anchor_world_positions.get(output_anchor).copied();
        let out_rows = render::drawn_rows(
            &infer::anchor_type(flat_graph, output_anchor, decls).unwrap_or(infer::EType::Pending),
            known.at_output(flat_graph, output_anchor),
        );
        let out_value = infer::anchor_literal(flat_graph, output_anchor, known);
        // The row index the `none` still owns, not where it sits in the list: a
        // run that took the happy path leaves no `none` row at all, and then
        // the sad leg has nowhere to arrive and is not drawn.
        let none_row = out_rows
            .iter()
            .find(|(_, leaf)| matches!(leaf, infer::EType::None))
            .map(|(row, _)| *row);

        // Leave by the band's far face. The cell centre is the outward face,
        // where the *incoming* edge already ends.
        let from = render::anchor_body_face_world(in_pos, true);
        let mut reaches_target = false;

        // The rows carry their own indices, for the reason
        // `spawn_declared_cell_links` gives: a run drops the rows it did not
        // take and the survivors keep their places.
        //
        // An empty list still draws one row: an anchor whose type is undecided
        // has no leaf rows, but it still has the one its grey
        // `plain_anchor_body` is drawn on, and that is where its band leaves
        // from.
        let rows: Vec<(usize, Option<&infer::EType>)> = if in_rows.is_empty() {
            vec![(0, None)]
        } else {
            in_rows
                .iter()
                .map(|(row, leaf)| (*row, Some(leaf)))
                .collect()
        };
        for (row, anchor_leaf) in rows {
            let row_y = in_pos.y + render::leaf_row_offset(row);
            let row_is_line = anchor_leaf
                .is_some_and(|leaf| render::leaf_is_drawn_as_line(leaf, in_value.as_deref()));

            // Both sides have to have spoken before the row can be divided:
            // nothing arriving, or no target chosen, and there is a connection
            // to draw with nothing yet to say about what travels along it.
            let (Some(anchor_leaf), Some(target_leaf)) = (anchor_leaf, target_leaf.as_ref()) else {
                spawn_pending_ribbon(
                    commands,
                    meshes,
                    materials_edge,
                    from,
                    // A declared-type cell is drawn input-side, so its near
                    // face is the cell centre — which is the face this meets.
                    band_pos,
                    whole_row_end(row_y, row_is_line),
                    whole_row_end(band_pos.y, cell_is_line),
                    None,
                    opacity,
                );
                continue;
            };
            let (to_target, to_none) = infer::cast_row_split(anchor_leaf, target_leaf);

            // ── The share that converts, reaching the target cell ──
            if let Some(span) = to_target {
                reaches_target = true;
                spawn_link_ribbon(
                    commands,
                    meshes,
                    materials_edge,
                    anchor_leaf,
                    target_leaf,
                    from,
                    band_pos,
                    edge::ribbon_end(row_y, &span, row_is_line),
                    whole_row_end(band_pos.y, cell_is_line),
                    opacity,
                );
            }

            // ── The share that cannot, reaching the `none` ──
            //
            // There is no `none` row to reach when the cast is total, and then
            // there is no share to send there either — the two are the same
            // fact, stated once by `cast_row_split` and once by
            // `infer::type_cast_output_type`, which reads the same function.
            let (Some(span), Some(none_row), Some(out_pos)) = (to_none, none_row, out_pos) else {
                continue;
            };
            spawn_link_ribbon(
                commands,
                meshes,
                materials_edge,
                // It leaves as the value it was and arrives as the absence of
                // one. The strand used to be `none` along its whole length,
                // on the grounds that the colour should say where a strand
                // ends up; it can say both now, and what it shows is the
                // conversion rather than the destination claimed from the
                // start.
                anchor_leaf,
                &infer::EType::None,
                from,
                // Arrive at the output band's near face, in front of it.
                render::anchor_body_face_world(out_pos, false),
                edge::ribbon_end(row_y, &span, row_is_line),
                // `none` is always a line, so the strand tapers into one
                // however much of the band it left with.
                edge::ribbon_end(
                    out_pos.y + render::leaf_row_offset(none_row),
                    &infer::RowSpan::FULL,
                    true,
                ),
                opacity,
            );
        }

        // ── What the target does take, reaching the output ──
        if none_row.is_none() || !reaches_target {
            continue;
        }
        let Some(out_pos) = out_pos else {
            continue;
        };
        // `reaches_target` cannot be set without a target, so this holds
        // wherever the two guards above did — asked outright rather than
        // unwrapped, because a picture is not worth a panic.
        let Some(target_leaf) = target_leaf.as_ref() else {
            continue;
        };
        // Leave by the band's far face and arrive at the output's near one,
        // the way every leg between two cells is drawn here.
        let from = render::anchor_body_face_world(band_pos, true);
        let to = render::anchor_body_face_world(out_pos, false);
        for (row, out_leaf) in out_rows.iter() {
            // Every row but the sad one: what the target produces may itself
            // be more than a single leaf, and each of those rows is reached on
            // success.
            if matches!(out_leaf, infer::EType::None) {
                continue;
            }
            spawn_link_ribbon(
                commands,
                meshes,
                materials_edge,
                // The same type at both ends in practice, and passed twice
                // all the same: if the output ever grows a row the target
                // does not name, the leg should show it rather than assert
                // the target's colour over it.
                target_leaf,
                out_leaf,
                from,
                to,
                whole_row_end(band_pos.y, cell_is_line),
                whole_row_end(
                    out_pos.y + render::leaf_row_offset(*row),
                    render::leaf_is_drawn_as_line(out_leaf, out_value.as_deref()),
                ),
                opacity,
            );
        }
    }
}

/// Spawn a UI text label that tracks a world position.

/// Spawn one stack of strands: per leaf, the band and its type letter, or the
/// line and its value when that leaf carries a literal.
///
/// Shared by the per-anchor stacks and the node-level ones a Pattern uses, so a
/// Pattern's band is built exactly like an anchor's.
fn spawn_anchor_strands(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    font: &Handle<Font>,
    strands: Vec<render::RenderStrand>,
    opacity: f32,
) {
    for strand in strands {
        let render::RenderStrand {
            band,
            band_label,
            line,
            line_label,
        } = strand;
        // Exactly one of the two shapes stands per strand, but nothing here
        // needs to know which: each is spawned if it is there.
        for shape in [band, line].into_iter().flatten() {
            commands.spawn((
                Mesh3d(meshes.add(shape.mesh)),
                MeshMaterial3d(materials.add(lod::faded(shape.material, opacity))),
                shape.transform,
                SceneEntity,
            ));
        }
        for text in [band_label, line_label].into_iter().flatten() {
            spawn_world_label(commands, font, text, SceneEntity, opacity);
        }
    }
}
fn spawn_world_label(
    commands: &mut Commands,
    font: &Handle<Font>,
    render_label: render::RenderLabel,
    marker: impl Bundle,
    opacity: f32,
) -> Entity {
    commands
        .spawn((
            Text::new(render_label.text),
            text_font(font, render_label.font_size),
            TextColor(lod::faded_color(render_label.color, opacity)),
            Node {
                position_type: PositionType::Absolute,
                ..default()
            },
            Visibility::Hidden,
            WorldLabel {
                world_pos: render_label.world_pos,
                offset: render_label.offset,
                align: render_label.align,
            },
            marker,
        ))
        .id()
}

/// Each frame, project world positions → screen and reposition the text.
fn update_world_labels(
    camera_q: Query<(&Camera, &GlobalTransform), With<camera::OrbitCameraTag>>,
    mut label_q: Query<(&WorldLabel, &mut Node, &mut Visibility, &ComputedNode)>,
) {
    let Ok((camera, cam_gt)) = camera_q.single() else {
        return;
    };

    for (label, mut node, mut vis, computed) in label_q.iter_mut() {
        // The orthographic view box reaches behind the camera on purpose (see
        // `camera::oblique_projection`), so a point behind it still projects to a
        // perfectly plausible screen position instead of being rejected. Ask
        // which side of the camera it is on directly.
        let offset = label.world_pos - cam_gt.translation();
        let in_front = cam_gt.forward().dot(offset) > 0.0;
        let screen = camera.world_to_viewport(cam_gt, label.world_pos);
        if let (true, Ok(screen_pos)) = (in_front, screen) {
            let size = computed.size();
            // Y hangs the box's middle on the point; X hangs whichever edge
            // the label asked for, so that words meant to stack start
            // together instead of each spreading about its own centre.
            let x = match label.align {
                render::LabelAlign::Centered => screen_pos.x - size.x / 2.0,
                render::LabelAlign::LeftEdge => screen_pos.x,
            };
            node.left = Val::Px(x + label.offset.x);
            node.top = Val::Px(screen_pos.y - size.y / 2.0 + label.offset.y);
            *vis = Visibility::Visible;
        } else {
            *vis = Visibility::Hidden;
        }
    }
}

/// How far from the cursor the hovered address sits, in logical pixels. Clear
/// of the pointer itself without drifting off the thing it names.
const HOVER_ADDRESS_OFFSET: Vec2 = Vec2::new(16.0, 16.0);

/// The address of the cell under the pointer, set down beside the cursor.
///
/// The grey outline says which cell is meant, but a box standing several cells
/// deep in a volume looks much like the same box one cell nearer — and the
/// wheel makes exactly that difference reachable. The three numbers are what
/// tell them apart.
///
/// Beside the cursor rather than beside the cell: under a projection whose rays
/// are near enough parallel, stepping along one barely moves where it lands on
/// screen, so a label anchored to the cell would sit still while saying
/// something new. Anchored to the hand, it is always where the eye already is.
#[derive(Component)]
struct HoverAddress;

fn spawn_hover_address(mut commands: Commands, ui_font: Res<UiFont>) {
    commands.spawn((
        Text::new(""),
        text_font(&ui_font.0, 12.0),
        // The same ink the panel's own `Absolute:` line is written in, because
        // it is the same fact, read off the pointer instead of off the caret.
        TextColor(Color::srgb(0.85, 0.85, 0.9)),
        BackgroundColor(Color::srgba(0.06, 0.06, 0.12, 0.95)),
        Node {
            position_type: PositionType::Absolute,
            padding: UiRect::axes(Val::Px(6.0), Val::Px(3.0)),
            ..default()
        },
        Visibility::Hidden,
        HoverAddress,
    ));
}

/// Follow the cursor with the hovered cell's address.
///
/// Flipped to the other side of the cursor where it would otherwise run off the
/// window, so the one place it is most needed — the far edge of a wide volume —
/// is not the one place it is cut off.
fn update_hover_address(
    pick: Res<PickState>,
    screenshot: Res<ScreenshotMode>,
    windows: Query<&Window>,
    mut label_q: Query<(&mut Text, &mut Node, &mut Visibility, &ComputedNode), With<HoverAddress>>,
) {
    let Ok((mut text, mut node, mut visibility, computed)) = label_q.single_mut() else {
        return;
    };
    let cell = if screenshot.active() {
        None
    } else {
        pick.active().map(|candidate| candidate.cell)
    };
    let cursor = windows
        .single()
        .ok()
        .and_then(|window| window.cursor_position().map(|at| (window, at)));

    let (Some(cell), Some((window, at))) = (cell, cursor) else {
        if *visibility != Visibility::Hidden {
            *visibility = Visibility::Hidden;
        }
        return;
    };

    // Only on a change, for the reason `update_address_lines` gives: a `Text`
    // written every frame is a `Text` changed every frame, and the layout is
    // recomputed for it.
    let next = cell_text(cell);
    if text.0 != next {
        text.0 = next;
    }

    // `ComputedNode` measures in physical pixels; the cursor and `Node` are in
    // logical ones, so the two only compare through the scale factor.
    let size = computed.size() * computed.inverse_scale_factor;
    let mut left = at.x + HOVER_ADDRESS_OFFSET.x;
    if left + size.x > window.width() {
        left = at.x - HOVER_ADDRESS_OFFSET.x - size.x;
    }
    let mut top = at.y + HOVER_ADDRESS_OFFSET.y;
    if top + size.y > window.height() {
        top = at.y - HOVER_ADDRESS_OFFSET.y - size.y;
    }

    let (left, top) = (Val::Px(left.max(0.0)), Val::Px(top.max(0.0)));
    if node.left != left {
        node.left = left;
    }
    if node.top != top {
        node.top = top;
    }
    if *visibility != Visibility::Visible {
        *visibility = Visibility::Visible;
    }
}

fn spawn_fps_display(mut commands: Commands, ui_font: Res<UiFont>) {
    commands.spawn((
        Text::new("--"),
        text_font(&ui_font.0, 12.0),
        TextColor(Color::srgba(0.5, 0.5, 0.6, 0.8)),
        Node {
            position_type: PositionType::Absolute,
            top: Val::Px(8.0),
            right: Val::Px(12.0),
            ..default()
        },
        FpsDisplay,
    ));
}

fn update_fps_display(
    diagnostics: Res<DiagnosticsStore>,
    screenshot: Res<ScreenshotMode>,
    mut text_q: Query<(&mut Text, &mut Node), With<FpsDisplay>>,
) {
    let Ok((mut text, mut node)) = text_q.single_mut() else {
        return;
    };
    // The one readout that stays lit behind the start menu — a frame rate is
    // true of the program whoever is looking at it. A screenshot is the one
    // case where it is not wanted, so this writes its own `display` rather
    // than wearing `EditorChrome` and answering to every reason at once.
    let desired = if screenshot.active() {
        Display::None
    } else {
        Display::Flex
    };
    if node.display != desired {
        node.display = desired;
    }
    let fps = diagnostics
        .get(&FrameTimeDiagnosticsPlugin::FPS)
        .and_then(|d| d.smoothed());
    // Current (non-smoothed) frame time in ms — reveals stutter that
    // the smoothed FPS number hides.
    let ms = diagnostics
        .get(&FrameTimeDiagnosticsPlugin::FRAME_TIME)
        .and_then(|d| d.value());
    text.0 = match (fps, ms) {
        (Some(f), Some(t)) => format!("{f:.0} fps · {t:.1}ms"),
        (Some(f), None) => format!("{f:.0} fps"),
        _ => "-- fps".into(),
    };
}

/// How many diagnostic rows are on screen at once.
///
/// The list is sorted worst-first, so a plain prefix window shows the rows
/// worth reading first — unlike the prompt's window, which has a highlight to
/// keep in view and so has to slide. What does not fit is *stated*, never
/// clipped, for the reason `spawn_prompt_rows` states it: a list that silently
/// ends reads as a list that finished.
const DIAGNOSTIC_ROWS: usize = 6;

/// Everything wrong with the graph as it stands, recomputed whenever it moves.
#[derive(Resource, Default)]
struct Diagnostics(Vec<lint::Diagnostic>);

impl Diagnostics {
    fn count(&self, severity: lint::Severity) -> usize {
        self.0.iter().filter(|d| d.severity == severity).count()
    }

    /// Whether a run may start. The definition of `Error` and nothing more.
    fn blocking(&self) -> bool {
        self.count(lint::Severity::Error) > 0
    }
}

/// Whether the list is unfolded. Not derived from whether there is anything to
/// show: a fold the editor opened and closed behind the user's back is a fold
/// that cannot be trusted. Pressing `▶` on a graph that will not run opens it —
/// that is the one place anything but a click writes it.
#[derive(Resource)]
struct DiagnosticsOpen(bool);

impl Default for DiagnosticsOpen {
    fn default() -> Self {
        Self(true)
    }
}

#[derive(Component)]
struct DiagnosticsPanel;

/// A start that the graph's errors refused, being said.
///
/// `▶` needs no such thing: the press lands a hand's width below the list,
/// and the list unfolding is in plain sight of it. A key is struck with the
/// eyes on the caret, anywhere on the screen, and the mode control's EVALUATE
/// stands at the bottom centre, a screen's width from the list — and a refusal
/// that only unfolds a panel in the corner, or unfolds nothing because it
/// already was, is a press that seemed to do nothing. So the list blinks, and
/// with it the EVALUATE the press asked for (`sync_mode_toggles`): one says
/// *why*, the other *what* was refused, and both on the same beat.
///
/// `None` while quiet; otherwise when the refusal was. A second refusal
/// restarts it rather than being lost inside the first.
#[derive(Resource, Default)]
struct DiagnosticsAlarm {
    since: Option<f32>,
}

/// Things the editor has to say that are not keys and not errors: a press that
/// was refused for a reason no other press gets past.
///
/// They used to stand in the key bar as rows with `blocked` in the key column.
/// But the bar is a table of keys, and a row in it says *this key does that*;
/// a row that names no key is a sentence in the wrong form. Nor are they
/// diagnostics — nothing about the graph is wrong, it simply has no room.
///
/// Said as lines on the run panel's roof, the newest at the bottom pushing the
/// older ones up, each going by itself (`NOTICE_LIFETIME_SECONDS`). Nothing
/// has to be dismissed: what a notice reports is over by the time it is read.
#[derive(Resource, Default)]
struct Notices {
    entries: Vec<Notice>,
    next_id: u64,
}

struct Notice {
    id: u64,
    text: String,
    /// How many times in a row it was said. A shove held against a wall says
    /// the same thing on every repeat, and a stack of identical lines would
    /// push everything else off for nothing.
    count: u32,
    /// When it was first shown, stamped by `sync_notices` on the frame it
    /// appears — so a writer needs no clock, and a repeat restarts it.
    since: Option<f32>,
}

impl Notices {
    fn push(&mut self, text: String) {
        if let Some(last) = self.entries.last_mut() {
            if last.text == text {
                last.count += 1;
                last.since = None;
                return;
            }
        }
        self.entries.push(Notice {
            id: self.next_id,
            text,
            count: 1,
            since: None,
        });
        self.next_id += 1;
        // The oldest go first: past a handful the stack would climb into the
        // key bar, and a notice that old is not news.
        if self.entries.len() > NOTICE_MAX {
            let excess = self.entries.len() - NOTICE_MAX;
            self.entries.drain(..excess);
        }
    }
}

/// How long a notice stands, all told, and how much of that is its fade.
const NOTICE_LIFETIME_SECONDS: f32 = 20.0;
const NOTICE_FADE_SECONDS: f32 = 6.0;
/// How many stand at once.
const NOTICE_MAX: usize = 5;
/// The space between the lowest notice and the run panel's top edge.
const NOTICE_GAP: f32 = 6.0;

/// The column the notices stand in, on the run panel's roof.
#[derive(Component)]
struct NoticeStack;

/// One notice on screen, by the id of the entry it shows.
#[derive(Component)]
struct NoticeLine(u64);

/// What a shove the volume refused says, by why.
fn blocked_notice(reason: layout::Blocked) -> String {
    match reason {
        layout::Blocked::Volume => {
            "Shove blocked at the volume edge \u{2014} open room in INSERT".to_string()
        }
        layout::Blocked::Room => {
            "Shove blocked: no room \u{2014} what it pushes cannot give way".to_string()
        }
    }
}

/// How opaque a notice of this age is: whole until its fade, then down to
/// nothing at the end of its lifetime.
fn notice_alpha(age: f32) -> f32 {
    ((NOTICE_LIFETIME_SECONDS - age) / NOTICE_FADE_SECONDS).clamp(0.0, 1.0)
}

/// The notices' only writer: stamps the new ones, lets the old ones go, and
/// fades each by its age. A line is spawned once per notice and only its
/// colour and text change after that, so a quiet stack costs a few
/// comparisons a frame.
fn sync_notices(
    mut commands: Commands,
    time: Res<Time>,
    ui_font: Res<UiFont>,
    mut notices: ResMut<Notices>,
    stack_q: Query<Entity, With<NoticeStack>>,
    mut line_q: Query<(Entity, &NoticeLine, &mut BackgroundColor, &Children)>,
    mut text_q: Query<(&mut Text, &mut TextColor)>,
) {
    let now = time.elapsed_secs();
    if notices.entries.iter().any(|n| n.since.is_none()) {
        for notice in notices.entries.iter_mut() {
            notice.since.get_or_insert(now);
        }
    }
    if notices.entries.iter().any(|n| {
        n.since
            .is_some_and(|since| now - since >= NOTICE_LIFETIME_SECONDS)
    }) {
        notices.entries.retain(|n| {
            n.since
                .is_none_or(|since| now - since < NOTICE_LIFETIME_SECONDS)
        });
    }

    let mut shown = std::collections::HashSet::new();
    for (entity, line, mut bg, children) in line_q.iter_mut() {
        let Some(notice) = notices.entries.iter().find(|n| n.id == line.0) else {
            commands.entity(entity).despawn();
            continue;
        };
        shown.insert(line.0);
        let alpha = notice_alpha(now - notice.since.unwrap_or(now));
        let fill = NOTICE_FILL.with_alpha(NOTICE_FILL.alpha() * alpha);
        if bg.0 != fill {
            bg.0 = fill;
        }
        let Ok((mut text, mut color)) = text_q.get_mut(children[0]) else {
            continue;
        };
        let wanted = notice_text(notice);
        if text.0 != wanted {
            text.0 = wanted;
        }
        let tint = INK_BRIGHT.with_alpha(alpha);
        if color.0 != tint {
            color.0 = tint;
        }
    }

    let Ok(stack) = stack_q.single() else {
        return;
    };
    // Appended in the order they were said, and the column is packed to its
    // foot — so the newest stands lowest, and each one pushes the rest up.
    for notice in notices.entries.iter().filter(|n| !shown.contains(&n.id)) {
        commands.entity(stack).with_children(|column| {
            column
                .spawn((
                    Node {
                        padding: UiRect::axes(Val::Px(10.0), Val::Px(5.0)),
                        border_radius: BorderRadius::all(Val::Px(4.0)),
                        ..default()
                    },
                    BackgroundColor(NOTICE_FILL),
                    NoticeLine(notice.id),
                ))
                .with_children(|line| {
                    line.spawn((
                        Text::new(notice_text(notice)),
                        text_font(&ui_font.0, 13.0),
                        TextColor(INK_BRIGHT),
                    ));
                });
        });
    }
}

/// The fill behind one notice: the run panel's own, so the notices read as
/// belonging to it.
const NOTICE_FILL: Color = Color::srgba(0.10, 0.10, 0.16, 0.9);

/// A notice's line, with the count when it was said more than once.
fn notice_text(notice: &Notice) -> String {
    if notice.count > 1 {
        format!("{} (\u{00d7}{})", notice.text, notice.count)
    } else {
        notice.text.clone()
    }
}

/// How many times the list blinks, and how long one blink is, on and off.
/// Three quick ones: enough to catch the eye from across the screen, over
/// before it turns into a light that has to be waited out.
const ALARM_BLINKS: u32 = 3;
const ALARM_PERIOD_SECONDS: f32 = 0.3;

/// Whether a start asked for now would be refused for the graph's errors.
/// Asked *before* asking, because a refusal leaves no trace in the phase —
/// `begin_evaluation` returns and the graph stays Idle, as it was.
fn start_refused(eval: &EvalState, diagnostics: &Diagnostics) -> bool {
    matches!(eval.phase, EvalPhase::Idle) && diagnostics.blocking()
}

/// Whether the alarm is on the lit half of a blink at `now`. Stated once
/// because two things blink on it and they have to blink *together*.
fn alarm_lit(since: Option<f32>, now: f32) -> bool {
    match since {
        None => false,
        Some(since) => {
            let t = now - since;
            t < ALARM_BLINKS as f32 * ALARM_PERIOD_SECONDS
                && (t % ALARM_PERIOD_SECONDS) < ALARM_PERIOD_SECONDS / 2.0
        }
    }
}

/// The alarm's only writer of the box's border and the list's fill: lit in
/// the error red for the first half of each period, back to rest after the
/// last. Written only when the answer changes, so a quiet alarm costs a
/// comparison a frame.
fn paint_diagnostics_alarm(
    time: Res<Time>,
    mut alarm: ResMut<DiagnosticsAlarm>,
    mut border_q: Query<&mut BorderColor, With<RunPanel>>,
    mut fill_q: Query<&mut BackgroundColor, With<DiagnosticsPanel>>,
) {
    let now = time.elapsed_secs();
    let lit = alarm_lit(alarm.since, now);
    if alarm
        .since
        .is_some_and(|since| now - since >= ALARM_BLINKS as f32 * ALARM_PERIOD_SECONDS)
    {
        alarm.since = None;
    }
    let red = severity_color(lint::Severity::Error);
    let (border, fill) = if lit {
        (BorderColor::all(red), red.with_alpha(0.22))
    } else {
        (BorderColor::all(RUN_PANEL_BORDER), Color::NONE)
    };
    for mut b in border_q.iter_mut() {
        if *b != border {
            *b = border;
        }
    }
    for mut f in fill_q.iter_mut() {
        if f.0 != fill {
            f.0 = fill;
        }
    }
}

/// On every row and heading the panel rebuilds, so the sweep that clears them
/// cannot reach the other panels' rows. Same reason `EditorPanelEntity` exists.
#[derive(Component)]
struct DiagnosticsEntity;

#[derive(Component)]
struct DiagnosticsHeader;

/// The cell a row points at. Only rows that have one carry it, so a row about
/// the graph as a whole is not a button that goes nowhere.
#[derive(Component)]
struct DiagnosticTarget(IVec3);

#[derive(Default, PartialEq, Eq, Clone)]
struct DiagnosticsFingerprint {
    rows: Vec<(lint::Diagnostic, Option<IVec3>)>,
    open: bool,
}

/// The cell a node stands on, in the coordinates the caret is addressed in.
///
/// The same three steps the click-to-select path takes in `pick_cells`: the
/// owner path, the node's position inside that scope, and the scope's own
/// offset. A node the layout does not hold has no cell, which is why this is an
/// `Option` rather than an assertion.
fn cell_of_node(state: &GraphState, id: &model::node::Id) -> Option<IVec3> {
    let root = state.root_graph();
    let context = root.context_of_node(id)?;
    let local = root.resolve_context(&context).layout_nodes.get(id)?.pos;
    Some(local + root.scope_offset(&context))
}

/// Ask the graph what is wrong with it, once per change.
///
/// Keyed on the graph and not on the rebuild: what the linter reads is the
/// program, and a caret move rebuilds the scene without changing a thing about
/// it. `lod` is the other way round — it grades by where the caret stands — and
/// that is why the two are computed in different places.
fn recompute_diagnostics(state: Res<GraphState>, mut diagnostics: ResMut<Diagnostics>) {
    if !state.is_changed() {
        return;
    }
    diagnostics.0 = lint::check(state.root_graph(), &state.function_declarations);
}

/// The colour a severity is drawn in.
///
/// The error red is the one the modal already uses. The warning amber is new
/// and deliberately outside the type palette — a row that reads as a type would
/// be a row saying something about the value rather than about the graph.
fn severity_color(severity: lint::Severity) -> Color {
    match severity {
        lint::Severity::Error => Color::srgb(0.95, 0.30, 0.30),
        lint::Severity::Warning => Color::srgb(0.95, 0.70, 0.25),
        lint::Severity::Note => Color::srgb(0.55, 0.55, 0.65),
    }
}

/// The tallies the heading shows, worst first, leaving out what is not there.
///
/// Each carries its own severity so the heading can paint it: the glyph is what
/// says *which* count this is once the list is folded away and the rows that
/// would have explained it are gone. Without it a folded heading reads "2, 1".
fn diagnostics_tallies(diagnostics: &Diagnostics) -> Vec<(lint::Severity, String)> {
    [
        (lint::Severity::Error, "error"),
        (lint::Severity::Warning, "warning"),
        (lint::Severity::Note, "note"),
    ]
    .into_iter()
    .filter_map(|(severity, noun)| {
        let count = diagnostics.count(severity);
        (count > 0).then(|| {
            (
                severity,
                format!(
                    "{} {} {}{}",
                    severity.glyph(),
                    count,
                    noun,
                    if count == 1 { "" } else { "s" }
                ),
            )
        })
    })
    .collect()
}

fn sync_diagnostics_ui(
    mut commands: Commands,
    diagnostics: Res<Diagnostics>,
    open: Res<DiagnosticsOpen>,
    state: Res<GraphState>,
    ui_font: Res<UiFont>,
    panel_q: Query<Entity, With<DiagnosticsPanel>>,
    children_q: Query<Entity, With<DiagnosticsEntity>>,
    mut cache: Local<DiagnosticsFingerprint>,
) {
    let rows: Vec<(lint::Diagnostic, Option<IVec3>)> = diagnostics
        .0
        .iter()
        .map(|d| {
            let cell = d.node.as_ref().and_then(|id| cell_of_node(&state, id));
            (d.clone(), cell)
        })
        .collect();
    let fp = DiagnosticsFingerprint {
        rows: rows.clone(),
        open: open.0,
    };
    if *cache == fp {
        return;
    }
    *cache = fp;

    for e in children_q.iter() {
        commands.entity(e).despawn();
    }
    let Ok(panel_entity) = panel_q.single() else {
        return;
    };

    let font = &ui_font.0;
    let tallies = diagnostics_tallies(&diagnostics);
    let shown = if open.0 {
        rows.len().min(DIAGNOSTIC_ROWS)
    } else {
        0
    };
    commands.entity(panel_entity).with_children(|panel| {
        // The heading stands whether or not there is anything under it. A zone
        // that came and went would take the frame's proportions with it, and
        // "nothing is wrong" is worth saying once the reader has learnt to look
        // here for what is.
        let mut heading = panel.spawn((
            Text::new(if tallies.is_empty() {
                "No problems found".to_string()
            } else if open.0 {
                "▾ ".to_string()
            } else {
                "▸ ".to_string()
            }),
            text_font(font, 13.0),
            TextColor(if tallies.is_empty() {
                Color::srgb(0.45, 0.45, 0.55)
            } else {
                Color::srgb(0.75, 0.75, 0.9)
            }),
            Node {
                // The same 4 px of side padding the rows below carry, so the
                // lit heading and a lit row stand on the same two edges. It
                // had none while it was only text: a highlight is a shape, and
                // a shape that ended at the glyph would read as a misprint.
                padding: UiRect::axes(Val::Px(4.0), Val::Px(2.0)),
                border_radius: BorderRadius::all(Val::Px(3.0)),
                ..default()
            },
            BackgroundColor(FILL_NONE),
            DiagnosticsEntity,
        ));
        // Only foldable when there is something to fold. An empty heading that
        // answered to a click would offer to hide nothing — and so it is also
        // the one heading that stays dark under the pointer.
        if !tallies.is_empty() {
            heading.insert((
                Button,
                DiagnosticsHeader,
                HoverFill {
                    rest: FILL_NONE,
                    hot: ROW_HOT,
                },
            ));
        }
        // One span per tally, in its own colour, so the glyph and the count it
        // belongs to are one statement. A span carries its own font: it
        // inherits nothing from the root but its place in the line.
        heading.with_children(|line| {
            for (index, (severity, text)) in tallies.iter().enumerate() {
                if index > 0 {
                    line.spawn((
                        TextSpan::new("  "),
                        text_font(font, 13.0),
                        TextColor(Color::srgb(0.75, 0.75, 0.9)),
                    ));
                }
                line.spawn((
                    TextSpan::new(text.clone()),
                    text_font(font, 13.0),
                    TextColor(severity_color(*severity)),
                ));
            }
        });

        for (diagnostic, cell) in rows.iter().take(shown) {
            let mut row = panel.spawn((
                Node {
                    flex_direction: FlexDirection::Row,
                    column_gap: Val::Px(8.0),
                    padding: UiRect::axes(Val::Px(4.0), Val::Px(2.0)),
                    border_radius: BorderRadius::all(Val::Px(3.0)),
                    ..default()
                },
                BackgroundColor(FILL_NONE),
                DiagnosticsEntity,
            ));
            // Only a row with somewhere to go is a button, and only a button
            // lights up: a row that highlighted under the pointer and then did
            // nothing would be promising a jump it has no address for. No
            // `HoverInk` — the glyph carries its severity and the message its
            // own ink, and a painter that levelled the two would be saying
            // less than the row already says.
            if let Some(cell) = cell {
                row.insert((
                    Button,
                    DiagnosticTarget(*cell),
                    HoverFill {
                        rest: FILL_NONE,
                        hot: ROW_HOT,
                    },
                ));
            }
            row.with_children(|row| {
                row.spawn((
                    Text::new(match cell {
                        Some(cell) => format!(
                            "{} ({}, {}, {})",
                            diagnostic.severity.glyph(),
                            cell.x,
                            cell.y,
                            cell.z
                        ),
                        None => diagnostic.severity.glyph().to_string(),
                    }),
                    text_font(font, 13.0),
                    TextColor(severity_color(diagnostic.severity)),
                    Node {
                        width: Val::Px(96.0),
                        flex_shrink: 0.0,
                        ..default()
                    },
                ));
                // No marker on either: `despawn` takes descendants with it, so
                // the sweep only ever names what hangs directly off the panel.
                // Marking these too would have it despawn them a second time.
                row.spawn((
                    Text::new(diagnostic.message.clone()),
                    text_font(font, 13.0),
                    TextColor(Color::srgb(0.85, 0.85, 0.9)),
                ));
            });
        }

        if open.0 && rows.len() > shown {
            panel.spawn((
                Text::new(format!("… {} more", rows.len() - shown)),
                text_font(font, 12.0),
                TextColor(Color::srgb(0.35, 0.35, 0.4)),
                Node {
                    padding: UiRect::axes(Val::Px(4.0), Val::Px(2.0)),
                    ..default()
                },
                DiagnosticsEntity,
            ));
        }
    });
}

/// The heading folds the list; a row goes to the cell it is about.
///
/// The camera is not moved here. `trigger_camera_focus_on_selection_change`
/// watches `selected_pos` and tweens on its own, so writing the caret is the
/// whole of what a row has to do — and the rebuild is asked for because the
/// caret is a scene entity like any other.
fn handle_diagnostics_click(
    header_q: Query<&Interaction, (Changed<Interaction>, With<DiagnosticsHeader>)>,
    row_q: Query<(&Interaction, &DiagnosticTarget), Changed<Interaction>>,
    mut open: ResMut<DiagnosticsOpen>,
    mut pick: ResMut<PickState>,
    state: Res<GraphState>,
    mut rebuild: ResMut<NeedsRebuild>,
) {
    for interaction in header_q.iter() {
        if *interaction == Interaction::Pressed {
            open.0 = !open.0;
        }
    }
    for (interaction, target) in row_q.iter() {
        if *interaction != Interaction::Pressed {
            continue;
        }
        let wanted = state.root_graph().clamp_to_volume(target.0);
        if pick.selected_pos != wanted {
            pick.selected_pos = wanted;
            rebuild.0 = true;
        }
    }
}

/// The gap every bottom-anchored surface keeps from the bottom edge.
const BOTTOM_CHROME_MARGIN: f32 = 12.0;

/// The editing mode, centred on the bottom edge — a control, not a readout.
///
/// It spent a while inside a bar along that edge, beside the list of what the
/// keys mean. The list has moved to a panel on the right that folds away, and
/// the mode could not go with it: a control that disappears when a readout is
/// folded is a control the user has to unfold something to reach.
///
/// A row spanning the window with its content centred, so what stands in it
/// can change width without anything being measured. The three segments sit
/// flush and only the outer two are rounded, on their outer edge, so the row
/// reads as one widget with three states rather than as three buttons. No rule
/// between them: one segment is always on, and the fill it carries draws the
/// seam.
///
/// `EditorChrome` goes on the row and stays off the four inside it —
/// `sync_mode_toggles` is the only writer of their `display`, and two writers
/// flicker on the frame they disagree.
fn spawn_mode_display(mut commands: Commands, ui_font: Res<UiFont>) {
    const RADIUS: Val = Val::Px(6.0);
    let segment = |radius: BorderRadius, display: Display| Node {
        padding: UiRect::axes(Val::Px(14.0), Val::Px(8.0)),
        border_radius: radius,
        display,
        ..default()
    };
    commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                left: Val::Px(0.0),
                right: Val::Px(0.0),
                bottom: Val::Px(16.0),
                flex_direction: FlexDirection::Row,
                justify_content: JustifyContent::Center,
                ..default()
            },
            EditorChrome,
        ))
        .with_children(|row| {
            for (mode, label, radius) in [
                (EditorMode::Normal, "NORMAL", BorderRadius::left(RADIUS)),
                (EditorMode::Insert, "INSERT", BorderRadius::ZERO),
                (
                    EditorMode::Evaluate,
                    "EVALUATE",
                    BorderRadius::right(RADIUS),
                ),
            ] {
                row.spawn((
                    Button,
                    segment(radius, Display::Flex),
                    BackgroundColor(CONTROL_REST),
                    ModeToggle(mode),
                ))
                .with_children(|half| {
                    half.spawn((
                        Text::new(label),
                        text_font(&ui_font.0, 14.0),
                        TextColor(Color::srgb(0.6, 0.6, 0.7)),
                    ));
                });
            }
            // What stands in the same place while the camera explores, alone
            // and rounded all round. A bare `Button` for the reason the panels
            // carry one: it is what `pick_cells`' `over_ui` test sees, so a
            // click that lands on it doesn't reach the cell behind it.
            row.spawn((
                Button,
                segment(BorderRadius::all(RADIUS), Display::None),
                BackgroundColor(CONTROL_REST),
                ExploreModeLabel,
            ))
            .with_children(|panel| {
                panel.spawn((
                    Text::new("EXPLORE"),
                    text_font(&ui_font.0, 14.0),
                    TextColor(Color::srgb(0.85, 0.85, 0.9)),
                ));
            });
        });
}

/// Where the panel's top edge sits: the height of the `Relative:` line
/// opposite it, which is also clear of the FPS readout standing at y=8.
const WHICH_KEY_TOP: f32 = 56.0;

/// Wider than the run panel below it, and deliberately so. Two columns of key
/// and sentence do not fit in that panel's 420: after the key column there
/// would be fifteen characters left for the sentence, and nothing worth saying
/// is fifteen characters long. 560 leaves 264 per column.
const WHICH_KEY_WIDTH: f32 = 560.0;

/// The air kept between this panel and the run panel below, so the two read as
/// two surfaces rather than one seam.
const WHICH_KEY_GAP: f32 = 12.0;

/// One *line* of text: 12px on the default 1.2 line height, plus the air to
/// the next. Slightly over the 14.4 a line really takes, and deliberately —
/// every estimate below rounds against itself, so a page holds a little less
/// than it could rather than a little more than it can.
///
/// A row is one of these or two. It was forced to one for a while, with the
/// overflow clipped, and that is exactly how a sentence a character too long
/// came to be cut in half: the row would not grow and the text had nowhere to
/// go. Rows are measured now and left to wrap.
const WHICH_KEY_ROW_HEIGHT: f32 = 17.0;

/// How many lines a sentence takes in the column beside its key.
///
/// Counted in characters, while the text engine breaks on words — so this is
/// an estimate, and it can be one line out on a sentence that breaks early.
/// That is affordable because nothing depends on it being exact any more: it
/// decides how much goes on a page, not how much is drawn, and a row that
/// needs the space takes it.
fn which_key_lines(says: &str) -> usize {
    let per_line = (WHICH_KEY_SAYS_WIDTH / WHICH_KEY_CHAR_WIDTH) as usize;
    says.chars().count().div_ceil(per_line.max(1)).max(1)
}

/// Break a column into pages of at most `lines` text lines each.
///
/// Whole rows only: a key on one page and its sentence on the next would be
/// two halves of a statement, and neither half says anything. A row longer
/// than a whole page therefore gets a page of its own and overruns it, which
/// is the honest failure — the alternative is cutting it, and that is the bug
/// this replaced.
fn which_key_pages(
    rows: &[(&'static str, &'static str)],
    lines: usize,
) -> Vec<Vec<(&'static str, &'static str)>> {
    let mut pages: Vec<Vec<(&'static str, &'static str)>> = Vec::new();
    let mut page: Vec<(&'static str, &'static str)> = Vec::new();
    let mut used = 0;
    for row in rows {
        let height = which_key_lines(row.1);
        if used + height > lines && !page.is_empty() {
            pages.push(std::mem::take(&mut page));
            used = 0;
        }
        used += height;
        page.push(*row);
    }
    // The empty page is the one a column with nothing to say still needs, so
    // that `tick % pages.len()` has something to divide by.
    if !page.is_empty() || pages.is_empty() {
        pages.push(page);
    }
    pages
}

/// The key column. `Alt+Shift+jk ↑↓` is the longest entry and measures 108px
/// at 12px in JetBrains Mono — the arrows every vim letter also answers to are
/// part of the binding and belong beside it.
const WHICH_KEY_KEY_WIDTH: f32 = 112.0;

/// One column of the two, derived rather than stated so it cannot disagree
/// with the panel it is half of.
const WHICH_KEY_COLUMN_WIDTH: f32 = (WHICH_KEY_WIDTH - 20.0 - 12.0) / 2.0;

/// JetBrains Mono sets every glyph on 0.6em, which at 12px is this.
const WHICH_KEY_CHAR_WIDTH: f32 = 7.2;

/// What is left for the sentence beside the key, after the gap between them
/// and the row's own left padding.
const WHICH_KEY_SAYS_WIDTH: f32 = WHICH_KEY_COLUMN_WIDTH - WHICH_KEY_KEY_WIDTH - 6.0 - 4.0;

/// What the panel spends on itself before the first row: the padding top and
/// bottom, the header, the gap under it, and each column's own heading.
const WHICH_KEY_CHROME_HEIGHT: f32 = 20.0 + 17.0 + 6.0 + 17.0;

/// How long a page stands before the next one comes.
const WHICH_KEY_PAGE_SECONDS: f32 = 5.0;

/// Marker for the panel itself — the one node that stands, and the parent the
/// rest is rebuilt under.
#[derive(Component)]
struct WhichKeyPanel;

/// Sweep marker, on direct children of the panel only. `despawn` takes
/// descendants, so anything deeper goes with its parent.
#[derive(Component)]
struct WhichKeyEntity;

/// The header, which is also the fold.
#[derive(Component)]
struct WhichKeyHeader;

/// Whether the list is unfolded.
///
/// Open to begin with, for the reason the diagnostics list is: what it says is
/// for the hand that does not know the keys yet, and that hand is not the one
/// that would go looking for a way to show it. Nothing but a click on the
/// header writes it — a fold the editor opened and closed behind the user's
/// back is a fold that cannot be trusted.
#[derive(Resource)]
struct WhichKeyOpen(bool);

impl Default for WhichKeyOpen {
    fn default() -> Self {
        Self(true)
    }
}

/// Which page this moment shows.
///
/// Free-running and stateless, so a rebuild does not restart the rhythm — the
/// same reason `caret_blink_lit` takes its phase from the wall clock rather
/// than from a timer that would have to be kept somewhere.
fn which_key_page(now: f32) -> usize {
    (now / WHICH_KEY_PAGE_SECONDS) as usize
}

/// The drawn view, so a rebuild happens when what is on screen would differ
/// and at no other time.
///
/// The rows as drawn rather than the `keymap::Context` they came from, for the
/// reason `EditorPanelFingerprint` gives. The page numbers are in here too:
/// the rows either side of a turn are different rows, but the *heading* counts
/// them, and a heading that went stale would say 1/2 on the second page.
#[derive(Default, PartialEq, Eq)]
struct WhichKeyFingerprint {
    mode: &'static str,
    place: &'static str,
    keys: Vec<(&'static str, &'static str)>,
    mouse: Vec<(&'static str, &'static str)>,
    open: bool,
    /// Page and page count, keys first and mouse second.
    pages: (usize, usize, usize, usize),
}

/// The right-hand column's upper half: what the keys mean where the caret is
/// standing.
///
/// It folds like the problems list below it, and takes whatever height is left
/// between the two — so folding the problems away gives this more to say. That
/// is the one thing here that is measured rather than stated, and the comment
/// in `sync_which_key` says what it costs.
fn spawn_which_key(mut commands: Commands) {
    commands.spawn((
        Node {
            position_type: PositionType::Absolute,
            top: Val::Px(WHICH_KEY_TOP),
            right: Val::Px(12.0),
            width: Val::Px(WHICH_KEY_WIDTH),
            flex_direction: FlexDirection::Column,
            align_items: AlignItems::Stretch,
            padding: UiRect::all(Val::Px(10.0)),
            row_gap: Val::Px(6.0),
            border_radius: BorderRadius::all(Val::Px(6.0)),
            border: UiRect::all(Val::Px(1.0)),
            ..default()
        },
        BackgroundColor(Color::srgba(0.10, 0.10, 0.16, 0.9)),
        BorderColor::all(Color::srgb(0.25, 0.25, 0.4)),
        // Above the run panel, which is spawned later and would otherwise
        // cover it. Lifted above the modals while one stands, by
        // `sync_which_key_frame`.
        GlobalZIndex(WHICH_KEY_Z),
        // Carried with no handler, so a click on the panel does not fall
        // through and move the caret to whatever cell is behind it.
        Button,
        WhichKeyPanel,
        // Not `EditorChrome`: the chrome steps aside for a modal, and this is
        // the one piece of it that has something to say about a modal — its
        // keys. `sync_which_key_frame` writes its `display` instead.
    ));
}

/// The panel's layer at rest: above the run panel, below the modals' 50.
const WHICH_KEY_Z: i32 = 10;

/// The panel's layer while a modal stands: above the modal's backdrop, so the
/// dialog's keys are read in the place every other key is read.
const WHICH_KEY_OVER_MODAL_Z: i32 = 51;

/// Sole writer of the which-key panel's `display` and `GlobalZIndex`.
///
/// It used to wear `EditorChrome` and go with the rest of the chrome whenever
/// a modal opened, which was right while a modal's keys were not in the table:
/// the panel had nothing to say about one. Now it has, so a modal lifts it
/// over the backdrop instead of taking it away. Screenshot mode still takes it
/// away, for the reason it takes every other piece of the chrome.
fn sync_which_key_frame(
    eval: Res<EvalState>,
    screenshot: Res<ScreenshotMode>,
    mut panel_q: Query<(&mut Node, &mut GlobalZIndex), With<WhichKeyPanel>>,
    mut last: Local<Option<(bool, bool)>>,
) {
    let now = (screenshot.active(), modal_is_open(&eval));
    if *last == Some(now) {
        return;
    }
    let Ok((mut node, mut z)) = panel_q.single_mut() else {
        return;
    };
    *last = Some(now);
    let (hidden, over_modal) = now;
    node.display = if hidden { Display::None } else { Display::Flex };
    z.0 = if over_modal {
        WHICH_KEY_OVER_MODAL_Z
    } else {
        WHICH_KEY_Z
    };
}

/// The header folds the list. The rows answer to nothing — they are a readout.
fn handle_which_key_click(
    header_q: Query<&Interaction, (Changed<Interaction>, With<WhichKeyHeader>)>,
    mut open: ResMut<WhichKeyOpen>,
) {
    for interaction in header_q.iter() {
        if *interaction == Interaction::Pressed {
            open.0 = !open.0;
        }
    }
}

/// Write what the keys mean here, in as many rows as there is room for.
///
/// The height is taken rather than given: the run panel is anchored to the
/// bottom and sized by its content, so what is free between the two is the
/// window less that panel, less this panel's own top. `ComputedNode` measures
/// it, which costs a frame — the panel catches up with a fold of the problems
/// list one frame after it happens. That is affordable precisely because both
/// folds are clicks and neither is a caret step.
///
/// What will not fit is not clipped but turned: each column pages on its own,
/// so the mouse column with three entries stands still while the keyboard
/// column with twelve turns. Paging them together would leave the mouse column
/// empty on page two, with nothing to say and no reason to be blank.
#[allow(clippy::too_many_arguments)]
fn sync_which_key(
    mut commands: Commands,
    // One parameter for the two, because a system takes sixteen and this one
    // had them all already. They are one question anyway: `mode_now`'s.
    (mode, eval): (Res<EditorMode>, Res<EvalState>),
    state: Res<GraphState>,
    pick: Res<PickState>,
    prompt: Res<InsertPrompt>,
    draft: Res<DraftState>,
    keys: Res<ButtonInput<KeyCode>>,
    orbit: Res<camera::OrbitCamera>,
    open: Res<WhichKeyOpen>,
    time: Res<Time>,
    ui_font: Res<UiFont>,
    windows: Query<&Window>,
    (run_q, notice_q): (
        Query<&ComputedNode, With<RunPanel>>,
        Query<&ComputedNode, With<NoticeStack>>,
    ),
    panel_q: Query<Entity, With<WhichKeyPanel>>,
    content_q: Query<Entity, With<WhichKeyEntity>>,
    mut cache: Local<WhichKeyFingerprint>,
) {
    let mode = mode_now(*mode, &eval);
    let context = keymap::context(
        mode,
        modal_kind(&eval.phase),
        &state,
        &pick,
        &prompt,
        &draft,
        alt_held(&keys),
        exploring(&orbit),
    );
    let mode_word = match mode {
        EditorMode::Normal => "NORMAL",
        EditorMode::Insert => "INSERT",
        EditorMode::Evaluate => "EVALUATE",
    };
    let place = keymap::place(&context);

    // `ComputedNode` measures in physical pixels; `Window` and `Node` are in
    // logical ones, so the two only compare through the scale factor. The same
    // conversion `update_hover_address` makes for the cursor.
    let window_height = windows
        .single()
        .map(|window| window.height())
        .unwrap_or(1080.0);
    let run_height = run_q
        .single()
        .map(|computed| computed.size().y * computed.inverse_scale_factor)
        .unwrap_or(0.0);
    // The notices stand on the run panel's roof, in the space this panel would
    // otherwise reach down into. Their own gap is not counted: the panel keeps
    // `WHICH_KEY_GAP` to whatever stands below it, notices or the box.
    let notices_height = notice_q
        .single()
        .map(|computed| computed.size().y * computed.inverse_scale_factor - NOTICE_GAP)
        .unwrap_or(0.0)
        .max(0.0);
    let free = window_height
        - BOTTOM_CHROME_MARGIN
        - run_height
        - notices_height
        - WHICH_KEY_GAP
        - WHICH_KEY_TOP;
    // At least one line, whatever the window does. A panel that resolved to
    // zero would fold itself without being asked, and a negative `free` on a
    // window dragged very short would otherwise reach the cast below.
    let lines_per_page = ((free - WHICH_KEY_CHROME_HEIGHT) / WHICH_KEY_ROW_HEIGHT)
        .floor()
        .max(1.0) as usize;

    let (mouse_all, keys_all): (Vec<_>, Vec<_>) = keymap::live(&context)
        .map(|binding| (binding.keys, binding.says, binding.group))
        .partition(|(_, _, group)| *group == keymap::Group::Pointer);
    let strip = |rows: Vec<(&'static str, &'static str, keymap::Group)>| {
        rows.into_iter()
            .map(|(key, says, _)| (key, says))
            .collect::<Vec<_>>()
    };
    let (mouse_all, keys_all) = (strip(mouse_all), strip(keys_all));

    let tick = which_key_page(time.elapsed_secs());
    let paged = |rows: &[(&'static str, &'static str)]| {
        let pages = which_key_pages(rows, lines_per_page);
        let page = tick % pages.len();
        let count = pages.len();
        (pages.into_iter().nth(page).unwrap_or_default(), page, count)
    };
    let (keys_shown, keys_page, keys_pages) = paged(&keys_all);
    let (mouse_shown, mouse_page, mouse_pages) = paged(&mouse_all);

    let fingerprint = WhichKeyFingerprint {
        mode: mode_word,
        place,
        keys: if open.0 { keys_shown } else { Vec::new() },
        mouse: if open.0 { mouse_shown } else { Vec::new() },
        open: open.0,
        pages: (keys_page, keys_pages, mouse_page, mouse_pages),
    };
    if *cache == fingerprint {
        return;
    }
    // The panel is asked for before the latch is written, so a frame in which
    // it is somehow not there yet is a frame to try again on rather than the
    // one frame that was going to draw it.
    let Ok(panel) = panel_q.single() else {
        return;
    };
    for entity in content_q.iter() {
        commands.entity(entity).despawn();
    }

    let font = ui_font.0.clone();
    let heading = |label: &str, page: usize, pages: usize| {
        if pages > 1 {
            format!("{label}  {}/{}", page + 1, pages)
        } else {
            label.to_string()
        }
    };
    let header = if place.is_empty() {
        format!("{} {mode_word}", if open.0 { "▾" } else { "▸" })
    } else {
        format!("{} {mode_word} · {place}", if open.0 { "▾" } else { "▸" })
    };
    let columns = [
        (
            heading("Keys", keys_page, keys_pages),
            fingerprint.keys.clone(),
        ),
        (
            heading("Mouse", mouse_page, mouse_pages),
            fingerprint.mouse.clone(),
        ),
    ];
    *cache = fingerprint;

    commands.entity(panel).with_children(|panel| {
        panel.spawn((
            Text::new(header),
            text_font(&font, 13.0),
            TextColor(Color::srgb(0.75, 0.75, 0.9)),
            Node {
                // The same side padding the rows carry, so the lit header and
                // a row stand on the same two edges.
                padding: UiRect::axes(Val::Px(4.0), Val::Px(2.0)),
                border_radius: BorderRadius::all(Val::Px(3.0)),
                ..default()
            },
            BackgroundColor(FILL_NONE),
            Button,
            WhichKeyHeader,
            HoverFill {
                rest: FILL_NONE,
                hot: ROW_HOT,
            },
            WhichKeyEntity,
        ));
        if !open.0 {
            return;
        }
        panel
            .spawn((
                Node {
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::FlexStart,
                    column_gap: Val::Px(12.0),
                    ..default()
                },
                WhichKeyEntity,
            ))
            .with_children(|body| {
                for (label, rows) in columns {
                    body.spawn(Node {
                        flex_direction: FlexDirection::Column,
                        row_gap: Val::Px(3.0),
                        // Equal halves, whatever either one holds: a column
                        // sized by its longest sentence would move the other
                        // every time the caret found a different place.
                        flex_basis: Val::Px(0.0),
                        flex_grow: 1.0,
                        min_width: Val::Px(0.0),
                        ..default()
                    })
                    .with_children(|column| {
                        column.spawn((
                            Text::new(label),
                            text_font(&font, 12.0),
                            TextColor(INK_OFF),
                            Node {
                                height: Val::Px(WHICH_KEY_ROW_HEIGHT),
                                padding: UiRect::left(Val::Px(4.0)),
                                ..default()
                            },
                        ));
                        for (key, says) in rows {
                            column
                                .spawn(Node {
                                    flex_direction: FlexDirection::Row,
                                    // Top-aligned, not centred: where the
                                    // sentence takes two lines the key belongs
                                    // beside the first of them.
                                    align_items: AlignItems::FlexStart,
                                    column_gap: Val::Px(6.0),
                                    // A floor and not a ceiling. A one-line
                                    // row stands as tall as the rest; a
                                    // two-line row takes what it needs.
                                    min_height: Val::Px(WHICH_KEY_ROW_HEIGHT),
                                    padding: UiRect::left(Val::Px(4.0)),
                                    ..default()
                                })
                                .with_children(|row| {
                                    row.spawn((
                                        Text::new(key),
                                        text_font(&font, 12.0),
                                        // The key column's ink, the same the
                                        // Controls modal printed bindings in.
                                        TextColor(Color::srgb(0.9, 0.9, 0.7)),
                                        Node {
                                            width: Val::Px(WHICH_KEY_KEY_WIDTH),
                                            flex_shrink: 0.0,
                                            ..default()
                                        },
                                    ));
                                    row.spawn((
                                        Text::new(says),
                                        text_font(&font, 12.0),
                                        TextColor(INK_DIM),
                                        // Stated rather than grown into, so
                                        // the text wraps exactly where
                                        // `which_key_lines` counted on it to.
                                        Node {
                                            width: Val::Px(WHICH_KEY_SAYS_WIDTH),
                                            ..default()
                                        },
                                    ));
                                });
                        }
                    });
                }
            });
    });
}

/// Which half of the blink the given moment falls in.
///
/// Wall-clock and stated once, because more than one thing blinks and they
/// have to blink *together*: the INSERT caret and the draft edge do it by
/// being hidden and shown, and the strand a hop is reaching along does it by
/// changing colour where it stands. Two clocks would have the editor winking
/// at itself.
fn caret_blink_lit(now: f32) -> bool {
    (now / CARET_BLINK_SECONDS) as i64 % 2 == 0
}

/// Blink the INSERT-mode caret on a fixed wall-clock cycle, so it keeps its
/// rhythm across scene rebuilds instead of restarting on every caret move.
fn blink_caret(time: Res<Time>, mut caret_q: Query<&mut Visibility, With<CaretBlink>>) {
    let desired = if caret_blink_lit(time.elapsed_secs()) {
        Visibility::Inherited
    } else {
        Visibility::Hidden
    };
    for mut visibility in caret_q.iter_mut() {
        if *visibility != desired {
            *visibility = desired;
        }
    }
}

/// Paint the strand the caret is reaching along, and put every other one back.
///
/// The strand itself changes colour rather than a white one being laid over
/// it. Two ribbons built from the same curve are coplanar, and two coplanar
/// surfaces have no settled order — the mark would have flickered against the
/// thing it was marking. What is seen is the same picture either way: the
/// strand wears the caret's white on the lit half of the blink and its own
/// type's colour on the other, so the type it carries is never hidden for
/// longer than a caret is.
///
/// Asked afresh every frame of every strand, rather than remembered. That is
/// what makes it survive a rebuild: the entities are respawned with their own
/// colours and this simply paints again. It is also why `EdgeStrand` carries
/// the colour to go back to — there is no "before" to restore, only what the
/// strand says it is.
fn paint_edge_hop(
    time: Res<Time>,
    hop: Res<EdgeHop>,
    mut materials_edge: ResMut<Assets<edge::EdgeMaterial>>,
    edges: Query<(&Edge, &Children)>,
    strands: Query<(&EdgeStrand, &MeshMaterial3d<edge::EdgeMaterial>)>,
) {
    let lit = caret_blink_lit(time.elapsed_secs());
    // The caret's own white, so that what the caret addresses and what it is
    // reaching along are said in one colour. `DISPLAY_WHITE` overdrives the
    // tonemapper to a true #FFFFFF; only the RGB is read here, since the
    // strand cuts fragments away rather than blending them.
    let white = LinearRgba::rgb(
        render::DISPLAY_WHITE,
        render::DISPLAY_WHITE,
        render::DISPLAY_WHITE,
    );
    for (edge, children) in &edges {
        // A grip names its two ends without saying which way round the edge
        // records them, so both orders are asked. Which one answers decides
        // which of a strand's two row numbers the grip's row is compared
        // against: the caret stands at one end, and a strand leaves one row
        // and lands on another.
        let at_source = hop.held().is_some_and(|(from, to)| {
            from == &edge.source_anchor_id && to == &edge.target_anchor_id
        });
        let at_target = hop.held().is_some_and(|(from, to)| {
            from == &edge.target_anchor_id && to == &edge.source_anchor_id
        });
        for child in children.iter() {
            let Ok((strand, material)) = strands.get(child) else {
                continue;
            };
            let marked = lit
                && ((at_source && strand.source_row == hop.row)
                    || (at_target && strand.target_row == Some(hop.row)));
            let wanted = if marked { white } else { strand.color };
            let Some(material) = materials_edge.get_mut(&material.0) else {
                continue;
            };
            if material.band_color_start != wanted {
                material.band_color_start = wanted;
                material.band_color_end = wanted;
            }
        }
    }
}

/// The mode control's only writer: which segment is on, which one the mouse
/// is over, and whether any is offered at all.
///
/// Green stays the colour that means INSERT — it only moves from the word into
/// the segment the word stands in. EVALUATE is the yellow the run's values are
/// written in (`VALUE_LABEL_COLOR`), so the segment and the labels in the scene
/// say "this is the run" in one colour. The segment that is already on does
/// not answer to hover: a click on it does nothing, and a control that lights
/// up under the cursor promises that it would. Nor does INSERT while a run is
/// on screen, for the same reason — `handle_mode_toggle` does not answer it.
///
/// Nothing about the camera here any more. The free camera does suspend the
/// guarantees the bound one gives, and this used to say so — but the view
/// control now names the view outright, and it stands in the same row a hand's
/// width to the left. Two sentences about one fact read as two facts.
fn sync_mode_toggles(
    mode: Res<EditorMode>,
    eval: Res<EvalState>,
    mut toggle_q: Query<
        (
            &ModeToggle,
            &Interaction,
            &mut Node,
            &mut BackgroundColor,
            &Children,
        ),
        Without<ExploreModeLabel>,
    >,
    mut explore_label_q: Query<&mut Node, With<ExploreModeLabel>>,
    mut text_color_q: Query<&mut TextColor>,
    orbit: Res<camera::OrbitCamera>,
    (alarm, time): (Res<DiagnosticsAlarm>, Res<Time>),
) {
    // Exploring takes the mode away — the graph is read-only, so there is no
    // mode to be in — and says so in the control's place.
    let explore = exploring(&orbit);
    // A refused start blinks the EVALUATE it asked for, on the list's beat
    // and in the list's red (`DiagnosticsAlarm`). It wins over hover: the
    // cursor may well be resting on the segment that was just pressed.
    let alarmed = alarm_lit(alarm.since, time.elapsed_secs());
    let segments = if explore {
        Display::None
    } else {
        Display::Flex
    };
    let now = mode_now(*mode, &eval);
    for (toggle, interaction, mut node, mut bg, children) in toggle_q.iter_mut() {
        if node.display != segments {
            node.display = segments;
        }
        let Ok(mut text_color) = text_color_q.get_mut(children[0]) else {
            continue;
        };
        let offered = !(now == EditorMode::Evaluate && toggle.0 == EditorMode::Insert);
        let (fill, tint) = if alarmed && toggle.0 == EditorMode::Evaluate {
            (
                severity_color(lint::Severity::Error).with_alpha(0.45),
                INK_BRIGHT,
            )
        } else if toggle.0 == now {
            match toggle.0 {
                EditorMode::Normal => (
                    Color::srgba(0.28, 0.28, 0.36, 0.95),
                    Color::srgb(0.85, 0.85, 0.9),
                ),
                // Brighter than NORMAL: INSERT is the state that changes the
                // graph, so it should be the one that catches the eye.
                EditorMode::Insert => (
                    Color::srgba(0.16, 0.34, 0.22, 0.95),
                    Color::srgb(0.35, 0.85, 0.55),
                ),
                EditorMode::Evaluate => (Color::srgba(0.34, 0.31, 0.10, 0.95), VALUE_LABEL_COLOR),
            }
        } else if !offered {
            (CONTROL_REST, INK_DIM.with_alpha(0.4))
        } else {
            match *interaction {
                Interaction::Hovered | Interaction::Pressed => (CONTROL_HOT, INK_BRIGHT),
                Interaction::None => (CONTROL_REST, INK_DIM),
            }
        };
        bg.0 = fill;
        *text_color = TextColor(tint);
    }
    let label = if explore {
        Display::Flex
    } else {
        Display::None
    };
    for mut node in explore_label_q.iter_mut() {
        if node.display != label {
            node.display = label;
        }
    }
}

/// A grid address as the two lines above the panel write one.
fn cell_text(v: IVec3) -> String {
    format!("({},{},{})", v.x, v.y, v.z)
}

/// The way to the caret, written as the chain of offsets it is.
///
/// Each segment names the frame its numbers are measured in, and the numbers
/// are the step from that frame's origin to the next one — the last segment
/// steps to the caret itself. So the segments sum to the absolute address, and
/// that is the property worth having: the line can be checked by adding it up.
///
/// A nesting level becomes *two* segments, because the way into a branch goes
/// past a node that `scope.path` does not mention. The path holds only the
/// Pattern, so its frame is entered as `Match(…)` — the step from the Match
/// node to the branch's origin — after the enclosing frame has stepped to the
/// Match node itself. `Root(a) > Match(b) > Branch(c)` therefore reads: `a` to
/// the Match, `b` on into the branch, `c` to the caret.
///
/// A step that is not shaped like that — a path element that is no Pattern, a
/// Match with no layout position — is written as one segment carrying the
/// whole offset instead of two. The sum still holds; only the detail is lost.
fn relative_path_text(state: &GraphState, scope: &CaretScope) -> String {
    let root = state.root_graph();
    let mut parts: Vec<String> = Vec::new();
    for i in 0..scope.path.len() {
        // Frames alternate: the outermost is the root scope, every one after
        // it is the branch the previous step led into.
        let frame = if i == 0 { "Root" } else { "Branch" };
        let parent = root.resolve_context(&scope.path[..i]);
        let into_branch =
            root.scope_offset(&scope.path[..=i]) - root.scope_offset(&scope.path[..i]);
        let to_match = match parent.graph.nodes.get(&scope.path[i]) {
            Some(model::node::ENode::Pattern { parent_match, .. }) => {
                parent.layout_nodes.get(parent_match).map(|ln| ln.pos)
            }
            _ => None,
        };
        match to_match {
            Some(to_match) => {
                parts.push(format!("{}{}", frame, cell_text(to_match)));
                parts.push(format!("Match{}", cell_text(into_branch - to_match)));
            }
            None => parts.push(format!("{}{}", frame, cell_text(into_branch))),
        }
    }
    let innermost = if scope.path.is_empty() {
        "Root"
    } else {
        "Branch"
    };
    parts.push(format!("{}{}", innermost, cell_text(scope.local)));
    parts.join(" > ")
}

/// Write both lines from one walk of the path.
///
/// Only on a change: a `Text` written every frame is a `Text` changed every
/// frame, and the layout is recomputed for it.
fn update_address_lines(
    pick: Res<PickState>,
    state: Res<GraphState>,
    mut line_q: Query<(&mut Text, &AddressLine)>,
) {
    let scope = state.scope_of_caret(&pick);
    for (mut text, line) in line_q.iter_mut() {
        let next = match line {
            // A caret inside no scope volume at all has no path to write —
            // its absolute address is still a fact, and stays below.
            AddressLine::Relative => match &scope {
                Some(scope) => format!("Relative: {}", relative_path_text(&state, scope)),
                None => "Relative: —".to_string(),
            },
            AddressLine::Absolute => format!("Absolute: {}", cell_text(pick.selected_pos)),
        };
        if text.0 != next {
            text.0 = next;
        }
    }
}

/// What the pointer is on, as an ordered list of cells rather than a single hit.
///
/// The ray is walked cell by cell through the volumes that were drawn, and the
/// list it yields is the whole answer: the frontmost cell something stands on
/// is what the pointer means, and the wheel steps back along the same list into
/// whatever is behind it — empty cells included, which is the one thing a
/// raycast against the meshes could never offer, there being nothing there to
/// hit.
///
/// `PickIndex` is what makes "drawn" and "addressable" the same statement; this
/// only reads it. Note it is written at the tail of the rebuild chain and read
/// at the head of this one, so on the frame after a rebuild the pointer answers
/// against the previous layout. That is exactly what the old node query did —
/// its transforms were a deferred flush behind too — and one frame of it is not
/// worth a reorder.
fn pick_cells(
    camera_q: Query<(&Camera, &GlobalTransform), With<camera::OrbitCameraTag>>,
    windows: Query<&Window>,
    mouse: Res<ButtonInput<MouseButton>>,
    keys: Res<ButtonInput<KeyCode>>,
    mut wheel: MessageReader<MouseWheel>,
    mut pick: ResMut<PickState>,
    index: Res<PickIndex>,
    eval: Res<EvalState>,
    orbit: Res<camera::OrbitCamera>,
    ui_interactions: Query<&Interaction, With<Button>>,
    mut rebuild: ResMut<NeedsRebuild>,
    mut last_cursor: Local<Option<Vec2>>,
    mut wheel_acc: Local<f32>,
) {
    // Always drained, whether or not it will be spent — the same reason
    // `camera::orbit_input` drains unconditionally, so a queue does not hand
    // over a stale gesture later. Scaled the way the camera scales it: a
    // trackpad sends `Pixel` in swarms, and one step per event would fly
    // through thirty cells on a flick.
    let mut scrolled = 0.0;
    for ev in wheel.read() {
        scrolled += match ev.unit {
            bevy::input::mouse::MouseScrollUnit::Line => ev.y * 1.2,
            bevy::input::mouse::MouseScrollUnit::Pixel => ev.y * 0.01,
        };
    }
    // The wheel is the camera's under Ctrl, and in `Explore` outright — there
    // it zooms with no modifier, so stepping the pick would be two answers to
    // one turn. Dropping the accumulator rather than keeping it means a zoom
    // does not leave a step behind to be taken later.
    let camera_has_wheel = exploring(&orbit)
        || keys.pressed(KeyCode::ControlLeft)
        || keys.pressed(KeyCode::ControlRight);
    if camera_has_wheel {
        *wheel_acc = 0.0;
    } else {
        *wheel_acc += scrolled;
    }

    // A modal owns the screen, and what was hovered or half-pressed under it is
    // not what the user will be looking at when it closes.
    if modal_is_open(&eval) {
        pick.forget_candidates();
        pick.press_cursor = None;
        pick.press_over_ui = false;
        return;
    }
    let Ok((camera, cam_gt)) = camera_q.single() else {
        return;
    };
    let Ok(window) = windows.single() else {
        return;
    };
    let Some(cursor) = window.cursor_position() else {
        pick.forget_candidates();
        return;
    };

    // Cursor sitting over any UI element (button, dropdown, input, checkbox, or
    // the editor panel background) suppresses hover and click-to-select. The
    // one gate for it: the anchor pass used to keep a second copy.
    let over_ui = ui_interactions
        .iter()
        .any(|i| matches!(*i, Interaction::Hovered | Interaction::Pressed));

    // Moving the mouse is a new question, so the wheel's answer to the old one
    // is dropped. Half a pixel, so a cursor that has not actually moved does
    // not undo a step through floating-point noise.
    if last_cursor.is_none_or(|last| last.distance(cursor) > 0.5) {
        pick.wheel_offset = 0;
        *wheel_acc = 0.0;
    }
    *last_cursor = Some(cursor);

    // Whole steps only; the remainder stays for the next frame.
    let steps = *wheel_acc as i32;
    if steps != 0 {
        *wheel_acc -= steps as f32;
        // Scrolling away from the user goes deeper into the picture.
        pick.wheel_offset += steps;
    }

    if over_ui {
        pick.forget_candidates();
    } else {
        let candidates = camera
            .viewport_to_world(cam_gt, cursor)
            .ok()
            .map(|ray| ray_candidates(&ray, &index))
            .unwrap_or_default();
        pick.default_index = candidates.iter().position(|c| c.kind.is_hit());
        pick.candidates = candidates;
        // After the list, not before: what the offset may be depends on how
        // long the list turned out.
        pick.clamp_wheel();
    }

    const CLICK_MOVE_THRESHOLD: f32 = 5.0;
    if mouse.just_pressed(MouseButton::Left) {
        pick.press_cursor = Some(cursor);
        pick.press_over_ui = over_ui;
    }
    if mouse.just_released(MouseButton::Left) {
        let is_click = pick
            .press_cursor
            .map(|p| (cursor - p).length() < CLICK_MOVE_THRESHOLD)
            .unwrap_or(false);
        let press_over_ui = pick.press_over_ui;
        pick.press_cursor = None;
        pick.press_over_ui = false;
        if is_click && !press_over_ui && !over_ui {
            // The cell that was pointed at, and not the origin cell of whatever
            // stands on it. A click used to lift a node hit back to the node's
            // own address, which put the caret somewhere the user had not
            // clicked whenever a node spanned more than one cell. A cell names
            // at most one property — that is what `role_at` says — so the cell
            // under the pointer is the whole of what a click can mean.
            //
            // No clamp: every candidate is inside a volume that was drawn, so
            // it is inside the root volume already.
            // Read out before the write: an `if let` holds its scrutinee's
            // borrow across the whole block, and `active` borrows `pick`.
            let clicked = pick.active().map(|candidate| candidate.cell);
            if let Some(cell) = clicked {
                if pick.selected_pos != cell {
                    pick.selected_pos = cell;
                    rebuild.0 = true;
                }
            }
        }
    }
}

/// The ordered candidate list for one ray: the walk for order and for the empty
/// cells, the plane tests for which of them a tile addresses.
fn ray_candidates(ray: &bevy::math::Ray3d, index: &PickIndex) -> Vec<PickCandidate> {
    let Some(bounds) = index.bounds() else {
        return Vec::new();
    };
    let origin = render::world_to_layout(ray.origin);
    // A direction converted the same way as a point: `LAYOUT_SCALE` is a sign
    // flip on two axes and nothing else, so ray parameters carry over exactly.
    let direction = render::world_to_layout(*ray.direction);

    let Some((enter, exit)) = ray_box_span(
        origin,
        direction,
        bounds.min.as_vec3(),
        bounds.max.as_vec3() + Vec3::ONE,
    ) else {
        return Vec::new();
    };
    if exit < 0.0 {
        return Vec::new();
    }

    // Which cells a tile addresses is a question about the cell, not about when
    // the ray got there. Gathered as a set first, and deliberately not carried
    // as a flag on the ordered stream: a ray looking down at a floor enters
    // that last row from above and crosses the floor plane on its way *out*, so
    // the walk reaches the cell first and the plane hit second. Letting the
    // earlier of the two decide would have that tile read as empty space.
    let surfaces: std::collections::HashSet<IVec3> = index
        .volumes
        .iter()
        .flat_map(|volume| ray_surface_hits(origin, direction, volume))
        .collect();

    // The walk alone orders the list, which is all it was ever needed for: a
    // plane crossing inside the bounds is a point on the ray, so the cell it
    // falls in is a cell the walk goes through anyway.
    let mut seen = std::collections::HashSet::<IVec3>::new();
    let mut out = Vec::new();
    for (_, cell) in ray_cell_walk(origin, direction, enter.max(0.0), exit) {
        // A cell inside a branch is inside its parent too, so a nested volume
        // can hand the same address over twice.
        if !seen.insert(cell) {
            continue;
        }
        if index.is_blocked(cell) {
            continue;
        }
        let kind = match index.occupants.get(&cell) {
            Some(kind) => kind.clone(),
            None if surfaces.contains(&cell) => PickKind::Surface,
            // An empty cell is only worth offering where a volume was drawn
            // around it. Outside every one of them there is no cell, only
            // space.
            None if index.is_drawn(cell) => PickKind::Empty,
            None => continue,
        };
        out.push(PickCandidate { cell, kind });
    }
    out
}

/// Lift the node the caret stands on out of the picture.
///
/// Selection only. What the *pointer* is on is said by the grey caret standing
/// on that cell and by nothing else — one mark for one question, where there
/// used to be a node glow, a shader wash on the floor, and nothing at all for
/// the two walls and the far face.
fn highlight_selected(
    pick: Res<PickState>,
    state: Res<GraphState>,
    node_q: Query<(&NodeEntity, &MeshMaterial3d<StandardMaterial>)>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let selected_node = state
        .caret_graph(&pick)
        .and_then(|(layout, local)| layout.node_at(local));
    for (node_ent, mat_handle) in node_q.iter() {
        let Some(mat) = materials.get_mut(&mat_handle.0) else {
            continue;
        };

        let base = render::emissive_color(mat.base_color);
        let is_selected = selected_node.as_ref() == Some(&node_ent.node_id);

        let intensity = if is_selected { 2.5 } else { 1.0 };

        mat.emissive = LinearRgba::new(
            base.red * intensity,
            base.green * intensity,
            base.blue * intensity,
            1.0,
        );
    }
}

fn update_grid_material(
    pick: Res<PickState>,
    state: Res<GraphState>,
    screenshot: Res<ScreenshotMode>,
    grid_q: Query<(&ScopeGridEntity, &MeshMaterial3d<grid::GridMaterial>)>,
    mut materials: ResMut<Assets<grid::GridMaterial>>,
) {
    // The same rule the spawn pass bakes in, so the two cannot disagree; this
    // only keeps it in step between rebuilds. The border says where something
    // *is* rather than what the program does, so in screenshot mode — nothing
    // on screen to point at — it marks nothing.
    //
    // Scope surfaces only: a Match's volume carries no `ScopeGridEntity`, so its
    // outline is the one the spawn baked in — and every caret move and every
    // switch in or out of screenshot mode rebuilds the scene anyway.
    let marking = !screenshot.active();
    let caret_path = state.scope_of_caret(&pick).map(|s| s.path);
    let standing_in = graded_caret_path(&state, &pick);
    for (scope_grid, mat_handle) in grid_q.iter() {
        let focus = SurfaceFocus::of(
            &scope_grid.context,
            caret_path.as_deref(),
            standing_in.as_deref(),
            marking,
        );
        let Some(mat) = materials.get_mut(&mat_handle.0) else {
            continue;
        };
        mat.lines_active = focus.lines_active;
        mat.border_active = focus.border_active;
    }
}

fn update_cursor(
    pick: Res<PickState>,
    mut commands: Commands,
    windows: Query<Entity, With<Window>>,
) {
    use bevy::window::CursorIcon;
    use bevy::window::SystemCursorIcon;
    let Ok(entity) = windows.single() else {
        return;
    };
    commands
        .entity(entity)
        // The same line the grey caret is drawn on, so the icon and the
        // outline cannot say different things: a pointer where something was
        // drawn, and nothing where the ray is only passing through.
        .insert(
            if pick
                .active()
                .is_some_and(|candidate| candidate.kind.is_hit())
            {
                CursorIcon::System(SystemCursorIcon::Pointer)
            } else {
                CursorIcon::System(SystemCursorIcon::Default)
            },
        );
}

fn text_input_focus(
    mut input_q: Query<
        (
            &Interaction,
            &mut TextInput,
            &mut BorderColor,
            Option<&ModalEntity>,
        ),
        With<TextInputBox>,
    >,
    mouse: Res<ButtonInput<MouseButton>>,
    mut key_events: MessageReader<KeyboardInput>,
    eval: Res<EvalState>,
) {
    let clicked_outside = mouse.just_pressed(MouseButton::Left);
    let evaluating = is_evaluating(&eval);
    // By the layout's reckoning, not the key's position — see
    // `handle_editor_keys`.
    //
    // Enter counts as well as Escape: both mean "done here", and a field that
    // keeps focus keeps `keyboard_captured` true, which would leave the graph
    // deaf to `hjkl` until something was clicked. In a modal Enter does not
    // unfocus — it answers the modal, and that is `handle_modal_keys`'.
    let finished = key_events
        .read()
        .filter(|ev| ev.state == bevy::input::ButtonState::Pressed)
        .fold((false, false), |(esc, enter), ev| {
            (
                esc || matches!(ev.logical_key, bevy::input::keyboard::Key::Escape),
                enter || matches!(ev.logical_key, bevy::input::keyboard::Key::Enter),
            )
        });

    for (interaction, mut input, mut border, modal_tag) in input_q.iter_mut() {
        // During evaluation only modal inputs may take focus.
        if evaluating && modal_tag.is_none() {
            input.focused = false;
            *border = BorderColor::all(Color::srgb(0.12, 0.12, 0.24));
            continue;
        }
        if *interaction == Interaction::Pressed {
            input.focused = true;
        } else if clicked_outside && *interaction == Interaction::None {
            input.focused = false;
        }

        let (escaped, entered) = finished;
        if escaped || (entered && modal_tag.is_none()) {
            input.focused = false;
        }

        // Visual feedback
        *border = BorderColor::all(if input.focused {
            Color::srgb(0.133, 0.827, 0.933) // cyan when focused
        } else {
            Color::srgb(0.12, 0.12, 0.24)
        });
    }
}

/// Keeps the prompt standing on the property the caret addresses: entering
/// INSERT on a cell that already holds something opens on what it holds, so
/// changing a value starts from the value instead of from nothing.
///
/// And where the caret has moved *off* a node that was still owing its one
/// mandatory property, it unmakes that node — the mouse's half of what Escape
/// does for the keyboard. The two jobs are one system because they are one
/// question asked once: what does the caret address now, and what did it
/// address before.
///
/// Re-seeds when the mode or the target changes and at no other time. A
/// keystroke changes neither, so typing is safe from it; a mouse click can move
/// the caret under INSERT, which is exactly the case a one-shot seed at the `i`
/// keypress would miss — and the only way to walk away from an unfinished node,
/// since INSERT takes the arrow keys away.
///
/// It stands where the Input name field's focus projection used to. That field
/// is gone — every property is typed into the one prompt now — so what has to
/// be projected from the mode is no longer a focus but the text itself.
fn sync_prompt_seed(
    mode: Res<EditorMode>,
    mut state: ResMut<GraphState>,
    mut pick: ResMut<PickState>,
    mut prompt: ResMut<InsertPrompt>,
    mut pending: ResMut<PendingNode>,
    mut rebuild: ResMut<NeedsRebuild>,
    mut draft: ResMut<DraftState>,
    clipping: Res<lod::Clipping>,
    orbit: Res<camera::OrbitCamera>,
    mut last: Local<Option<(EditorMode, InsertTarget)>>,
) {
    let mut target = insert_target(&state, &pick);
    if last.as_ref() == Some(&(*mode, target.clone())) {
        return;
    }

    // A node is only unfinished while the caret is still standing on it, and
    // leaving it is the same act as cancelling it: an insert that was walked
    // away from leaves no placeholder behind, exactly as an Escape leaves
    // none. Only the caret differs — Escape puts it back where the insert
    // started, while a click is itself a statement about where it should be,
    // so it stays where it was put.
    //
    // A click is the only way to get here, since INSERT takes the arrow keys
    // away. That is why this is not the same rule said twice: Escape is what
    // the keyboard has, this is what the mouse has, and they agree.
    //
    // "Still standing on it" asks after the node and not after its property
    // cell: a pending node may have cells that name nothing — an anchor, a gap
    // — and stepping onto one of those is not walking away from anything.
    let pending_here = match &pending.0 {
        Some(edit) => addressed_cell(&state, &pick).is_some_and(|(id, _)| id == edit.node),
        None => false,
    };
    // Not while the graph is read-only. This is the one mutation in the whole
    // editor that no input asks for — it follows a caret move, and the caret
    // still moves in `Explore`. The switch itself resolves a placeholder
    // standing at the time (`leave_insert_mode`), so what this guard covers is
    // one arriving afterwards: none, by construction, and this is what keeps
    // it so.
    if !pending_here && !exploring(&orbit) {
        if let Some(edit) = pending.0.take() {
            if remove_node(&mut state, &edit.node) {
                rebuild.0 = true;
                // Removing a node re-settles the layout, so what the caret
                // addresses has to be asked again before the prompt opens on
                // it.
                target = insert_target(&state, &pick);
            }
        }
    }
    *last = Some((*mode, target.clone()));

    // A draft the caret was aiming ends here, for the reason a half-built node
    // does: the cell it was about is not the cell the caret stands on any more.
    // Only the caret's own — a draft the pointer is aiming belongs to the
    // button still held down, and the caret move that got here may well be the
    // click that started it.
    //
    // "Not the cell it was about" is the whole of the change: the caret travels
    // with the aim now, so its own steps have to be told apart from a step
    // somebody else took. `draft_holds_caret` is that telling apart, and it is
    // also what keeps the arm below from re-seeding a draft from the anchor the
    // caret has merely arrived at.
    let holds_caret = draft_holds_caret(&state, &pick, &draft);
    if !holds_caret
        && matches!(&draft.active, Some(aimed) if !matches!(aimed.aim, DraftAim::Pointer))
    {
        draft.active = None;
        rebuild.0 = true;
    }

    match (*mode, &target) {
        (EditorMode::Insert, InsertTarget::Edit(id, edit)) => {
            // A node that was built a keystroke ago has nothing to open on, and
            // this needs no special case to know it: the property it is being
            // asked for is exactly the one it does not carry, and
            // `property_text` spells an absent property as the empty string.
            prompt.set_text(property_text(&state, id, edit));
            reselect(&mut prompt, &state, &pick);
        }
        // An anchor opens a draft rather than a prompt. Opened here and nowhere
        // else, because this is the one place that knows the caret has arrived
        // somewhere new. The guard is what tells the two kinds of arrival
        // apart: the caret walking to the far end of the aim it is already
        // holding is not an arrival at a new anchor, however much the addressed
        // cell has changed.
        (EditorMode::Insert, InsertTarget::Connect(anchor)) if !holds_caret => {
            prompt.clear();
            let grading = caret_grading(&state, &pick, &clipping);
            draft.active = open_caret_draft(&state, &grading, anchor, pick.selected_pos);
            // Onto the far end straight away, so the first nav key moves the
            // aim by one and not by two — and so the rule is the plain one it
            // reads as: while an edge is being aimed, the caret is its far end.
            if let Some(aimed) = draft.active.as_ref() {
                follow_draft_target(&state, &mut pick, aimed);
            }
            rebuild.0 = true;
        }
        // A create prompt has nothing to open on, and NORMAL has no prompt at
        // all — both start from empty.
        _ => prompt.clear(),
    }
}

fn text_input_keyboard(
    mut input_q: Query<(&mut TextInput, &Children), With<TextInputBox>>,
    mut text_q: Query<&mut Text, With<TextInputDisplay>>,
    mut key_events: MessageReader<KeyboardInput>,
) {
    // Read once, outside the loop over the fields. Two reasons, and the first
    // is a bug the inner `read()` used to hide: with nothing focused the
    // reader was never touched, so the batch stood until the next frame — and
    // the key that *gave* a field its focus then got typed into it. The second
    // is that the first focused field used to drain the batch, starving any
    // other.
    let pressed: Vec<&KeyboardInput> = key_events
        .read()
        .filter(|ev| ev.state == bevy::input::ButtonState::Pressed)
        .collect();

    for (mut input, children) in input_q.iter_mut() {
        if input.focused {
            for ev in &pressed {
                let input_cursor = input.cursor;

                match &ev.logical_key {
                    bevy::input::keyboard::Key::Character(s) => {
                        input.value.insert_str(input_cursor, s.as_str());
                        input.cursor += s.len();
                    }
                    bevy::input::keyboard::Key::Space => {
                        input.value.insert(input_cursor, ' ');
                        input.cursor += 1;
                    }
                    bevy::input::keyboard::Key::Backspace => {
                        if input.cursor > 0 {
                            let prev = input.value[..input.cursor]
                                .char_indices()
                                .last()
                                .map(|(i, _)| i)
                                .unwrap_or(0);
                            input.value.remove(prev);
                            input.cursor = prev;
                        }
                    }
                    bevy::input::keyboard::Key::Delete => {
                        if input.cursor < input.value.len() {
                            input.value.remove(input_cursor);
                        }
                    }
                    bevy::input::keyboard::Key::ArrowLeft => {
                        if input.cursor > 0 {
                            input.cursor = input.value[..input.cursor]
                                .char_indices()
                                .last()
                                .map(|(i, _)| i)
                                .unwrap_or(0);
                        }
                    }
                    bevy::input::keyboard::Key::ArrowRight => {
                        if input.cursor < input.value.len() {
                            input.cursor += input.value[input.cursor..]
                                .chars()
                                .next()
                                .map(|c| c.len_utf8())
                                .unwrap_or(0);
                        }
                    }
                    bevy::input::keyboard::Key::Home => {
                        input.cursor = 0;
                    }
                    bevy::input::keyboard::Key::End => {
                        input.cursor = input.value.len();
                    }
                    _ => {}
                }
            }
        }

        // Outside the focus test on purpose: a field that just lost focus has
        // to lose its cursor bar with it, and only this writes the text.
        // Guarded on inequality, because writing it unconditionally would
        // dirty every text node in the UI every frame.
        if let Ok(mut text) = text_q.get_mut(children[0]) {
            let (before, after) = input.value.split_at(input.cursor);
            let wanted = if input.focused {
                format!("{}|{}", before, after)
            } else {
                input.value.clone()
            };
            if text.0 != wanted {
                text.0 = wanted;
            }
        }
    }
}

/// Detect a change in `PickState::selected_pos` and start a camera
/// auto-focus tween toward the new position.
///
/// The first observation (fresh `Local`) only records where the caret stands.
/// There is nothing to travel to: `setup_scene` has already put the camera on
/// that cell, so startup is a view that is right rather than one that arrives.
fn trigger_camera_focus_on_selection_change(
    pick: Res<PickState>,
    orbit: Res<camera::OrbitCamera>,
    mut tween: ResMut<camera::CameraTween>,
    mut last_selection: Local<Option<IVec3>>,
) {
    let current = pick.selected_pos;
    if *last_selection != Some(current) {
        if last_selection.is_some() {
            // The caret is already a global address, so it converts to world
            // space directly.
            tween.focus_on(&orbit, render::cell_center_world(current));
        }
        *last_selection = Some(current);
    }
}

/// True while something other than the graph owns the keyboard: a modal's text
/// field, or a modal. Mode switching and the INSERT-mode inserts stay out of
/// the way then — otherwise `i` would both type an `i` and change the mode.
///
/// A running evaluation is no longer in here. It used to be, and the keyboard
/// went dead for as long as a run was on screen; a run is a mode now,
/// EVALUATE, and what it lets through is the table's to say (`keymap`), the
/// way it is for NORMAL and INSERT.
///
/// The editor itself never appears here any more: its one text field was the
/// Input's name, and that is typed into the prompt now, which is deliberately
/// not a `TextInput` precisely so it does not capture.
fn keyboard_captured(text_inputs: &Query<&TextInput>, eval: &EvalState) -> bool {
    modal_is_open(eval) || text_inputs.iter().any(|input| input.focused)
}

/// Whether `Alt` is down, and with it whether the six navigation keys read the
/// wiring instead of walking the grid.
///
/// Asked by the three systems that divide the keyboard between them and by the
/// bar that says which of them owns it. It was written out four times before,
/// which is three places for the left key to be remembered and the right one
/// forgotten.
fn alt_held(keys: &ButtonInput<KeyCode>) -> bool {
    keys.pressed(KeyCode::AltLeft) || keys.pressed(KeyCode::AltRight)
}

/// Apply an insert that makes room and let the caret ride it, so it keeps
/// addressing whatever it pointed at. An insert the layout refuses — it would
/// have to cut a node in half — leaves the graph untouched, which is what the
/// `None` stands for.
fn apply_room_insert(
    state: &mut GraphState,
    pick: &mut PickState,
    make: impl FnOnce(&layout::LayoutGraph, &CaretScope) -> Option<layout::LayoutGraph>,
    delta: IVec3,
) -> bool {
    let Some(scope) = state.scope_of_caret(pick) else {
        return false;
    };
    let scope_graph = state.root_graph().resolve_context(&scope.path);
    let Some(new_layout) = make(scope_graph, &scope) else {
        return false;
    };
    if let Some(target) = state.root_graph_mut().resolve_context_mut(&scope.path) {
        *target = new_layout;
    }
    state.resettle();
    pick.selected_pos = state
        .root_graph()
        .clamp_to_volume(pick.selected_pos + delta);
    true
}

/// Everything the keyboard means to the editor itself, in one pass over the
/// batch: the mode switch, the room-makers, the draft being aimed, and the
/// prompt.
///
/// It no longer decides *which* key means any of that. `keymap::resolve` does,
/// out of the one table the bar along the bottom edge reads to say what the
/// keys mean here — so the arms below are reachable only through an `Action`,
/// and an `Action` comes only from a row that the same predicate put on
/// screen. What the editor claims and what it does are one statement now. They
/// were two, and they had already drifted — the list of the controls was hand
/// written and stood behind a button nobody pressed twice.
///
/// So what is left here is what each action *does*, which is graph work and
/// belongs nowhere else. Where a row is alive — that the room-makers want an
/// empty create prompt, that `Return` goes to the list the moment a row stands
/// lit, that an anchor's INSERT is the six directions and nothing else — is
/// `keymap`'s, written once beside the line that says it on screen.
///
/// Mode switch and prompt have to be **one** system: the key that enters
/// INSERT is consumed at the very point that flips the mode, so it cannot also
/// be typed into the prompt. Two systems could only approximate that by
/// throwing away a whole frame's batch, losing the first real keystroke
/// whenever a hitch queues it together with the `i`.
///
/// Keys are read from `logical_key`, the key the layout produced, not from
/// `KeyCode`, which names the physical position. A CapsLock remapped to Escape
/// still reports the CapsLock position, so a `KeyCode::Escape` binding would
/// never fire for it — and a command letter like `i` would sit wherever QWERTY
/// puts it, whatever the user actually types. Only Shift and Ctrl, which no
/// message carries, still come from `ButtonInput`, and they travel to the
/// table as `keymap::Mods`.
///
/// While something else owns the keyboard the batch is walked but ignored,
/// rather than left standing: a message survives two updates, so keys struck
/// under the guard would otherwise fire once it lifts — and a field's text
/// would land in the prompt. There are no exceptions left: the editor's own
/// text field is gone, so whatever owns the keyboard is a modal, which is not
/// a mode to leave. A run is not among them any more — it is EVALUATE, and the
/// table answers for it like for any other mode.
fn handle_editor_keys(
    mut key_events: MessageReader<KeyboardInput>,
    keys: Res<ButtonInput<KeyCode>>,
    text_inputs: Query<&TextInput>,
    eval: Res<EvalState>,
    mut mode: ResMut<EditorMode>,
    mut prompt: ResMut<InsertPrompt>,
    mut pending: ResMut<PendingNode>,
    mut state: ResMut<GraphState>,
    mut pick: ResMut<PickState>,
    mut rebuild: ResMut<NeedsRebuild>,
    mut draft: ResMut<DraftState>,
    clipping: Res<lod::Clipping>,
    orbit: Res<camera::OrbitCamera>,
) {
    let captured = keyboard_captured(&text_inputs, &eval);
    let mods = keymap::Mods {
        shift: keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight),
        ctrl: keys.pressed(KeyCode::ControlLeft) || keys.pressed(KeyCode::ControlRight),
    };
    // `Alt` belongs to `handle_edge_hop_keys` while it is down, and what it
    // does there is read the wiring — never change the mode and never touch
    // the graph. So the letters are walked and dropped, the way they are under
    // `captured`. Without it `Alt` and a letter would mean two things at once
    // on a layout that reports a different character under the modifier, and
    // the one it means here does not include entering INSERT.
    let aiming = alt_held(&keys);

    for ev in key_events.read() {
        if ev.state != bevy::input::ButtonState::Pressed {
            continue;
        }
        if captured || aiming {
            // Nothing in the editor takes the keyboard any more — every
            // property is typed into the prompt, which deliberately is not a
            // text field — so what is left owning it is a modal, which does
            // not belong to the editor at all. The batch is walked rather than
            // left standing, because a message survives two updates and would
            // otherwise fire once the guard lifts.
            //
            // `Alt` is the second owner and the only one inside the editor: it
            // is reading the wiring, and this pass would answer the same keys
            // with a mode change or a deletion.
            continue;
        }
        // Asked afresh for every message, and that is not an economy to make.
        // Half of what decides a key's meaning is written by the key before
        // it: `"` makes the next `Space` a character inside a string, the
        // first letter typed takes `Return` away from the room-makers and
        // gives it to the list, and `i` changes the mode for everything
        // behind it in the same batch. A context hoisted out of this loop
        // would answer every key in a burst with the state the burst began in.
        let context = keymap::context(
            mode_now(*mode, &eval),
            modal_kind(&eval.phase),
            &state,
            &pick,
            &prompt,
            &draft,
            aiming,
            exploring(&orbit),
        );
        let Some((action, binding)) = keymap::resolve(&context, &ev.logical_key, mods) else {
            continue;
        };
        // A held key repeats. Which rows may ride the repeats is the table's
        // to say — typing does, making room does not — but only the message
        // knows whether this is one.
        if binding.once && ev.repeat {
            continue;
        }
        match action {
            keymap::Action::LeaveInsert => {
                if leave_insert_mode(
                    &mut state,
                    &mut pick,
                    &mut prompt,
                    &mut pending,
                    &mut draft,
                    &mut mode,
                    &mut rebuild,
                ) {
                    // A placeholder went with it: the rest of the batch was
                    // struck against a graph that no longer holds what those
                    // keys were about.
                    break;
                }
            }
            // The panel's rows and the caret are one address seen from two
            // sides, so walking one walks the other. Both modes, because the
            // panel stands in both; in INSERT what was typed and not committed
            // falls away with the move, the same as on `Escape`, and
            // `sync_prompt_seed` opens the row it arrives on.
            keymap::Action::PanelStep => {
                let Some(subject) = panel_subject(&state, &pick) else {
                    continue;
                };
                let here = caret_row_address(&state, &pick);
                let Some(cell) = tab_step(&subject, &here, mods.shift) else {
                    continue;
                };
                let wanted = state.root_graph().clamp_to_volume(cell);
                if wanted != pick.selected_pos {
                    pick.selected_pos = wanted;
                    // The caret is a scene entity, so where it stands is drawn
                    // rather than moved.
                    rebuild.0 = true;
                    // The rest of the batch was struck against the cell the
                    // caret was standing on.
                    break;
                }
            }
            // No `break`, and the table says so by leaving this row off
            // `once`: the mode is flipped and the batch goes on, so the very
            // next message is resolved against the INSERT this just made. Two
            // systems, or a break here, would throw the rest of the batch away
            // and lose the first real keystroke whenever a hitch queued it
            // together with the `i`.
            keymap::Action::EnterInsert => {
                prompt.clear();
                *mode = EditorMode::Insert;
                rebuild.0 = true;
            }
            // Deleting is the one edit NORMAL makes itself. In INSERT the same
            // key is the prompt's forward delete, an arm below.
            keymap::Action::DeleteNode => {
                if delete_node_at_caret(&mut state, &pick) {
                    rebuild.0 = true;
                    // The rest of the batch was struck against a graph that no
                    // longer holds what those keys were about.
                    break;
                }
            }
            // Whether anything was made or not, the anchor has had its answer
            // and there is no second property behind it to go on to — the same
            // conclusion `commit_outcome` reaches when a node has nothing left
            // to say.
            keymap::Action::CommitDraft => {
                if let Some(info) = draft.active.take() {
                    commit_draft(&mut state, &info);
                    // Back to the anchor the edge began at. The caret went out
                    // to the far end to aim, and what was just wired is where
                    // the next thing is done — not wherever the aim happened
                    // to come to rest.
                    //
                    // The *anchor*, not the cell it stood on: a new edge can
                    // grow the anchor it lands on, and the re-settle that
                    // follows may have pushed the source along. The remembered
                    // cell is only the fallback for an anchor the commit took
                    // out of the layout, which nothing currently does.
                    if let DraftAim::Caret { caret_before } = info.aim {
                        let home = state
                            .root_graph()
                            .anchor_cell(&info.source_anchor_id)
                            .unwrap_or(caret_before);
                        pick.selected_pos = state.root_graph().clamp_to_volume(home);
                    }
                }
                *mode = EditorMode::Normal;
                rebuild.0 = true;
                break;
            }
            // Which way is `caret_delta`'s, as it is for the caret itself: an
            // anchor cell's INSERT is the six directions meaning the wiring
            // instead of the grid, and two tables would let the two disagree
            // about which way is up.
            keymap::Action::AimDraft => {
                let Some(direction) =
                    nav_letter(&ev.logical_key).and_then(|dir| caret_delta(dir, mods.shift))
                else {
                    continue;
                };
                let grading = caret_grading(&state, &pick, &clipping);
                let Some(info) = draft.active.as_mut() else {
                    continue;
                };
                let candidates = draft_candidates(
                    &state,
                    &grading,
                    &info.source_anchor_id,
                    info.source_is_output,
                );
                // From the far end, or from the anchor itself while the draft
                // is aimed at nothing — which is only the case when there was
                // nothing to aim at.
                let Some(from) = info
                    .target_anchor_id
                    .as_ref()
                    .and_then(|id| state.root_graph().anchor_cell(id))
                    .or_else(|| info.source_cells.first().copied())
                else {
                    continue;
                };
                if let Some(next) = step_draft_target(&candidates, from, direction) {
                    info.target_anchor_id = Some(next);
                    // The caret goes with it: the far end is what the key
                    // moved, and the caret is what says where the far end is.
                    follow_draft_target(&state, &mut pick, info);
                    rebuild.0 = true;
                    // The rest of the batch was struck against a different aim.
                    break;
                }
            }
            // One action for two keys: a character, and the space bar wherever
            // the table has decided it is a character rather than a room-maker
            // — on a property cell, and inside a quote that has not closed.
            // `Key::Space` is its own variant, so the character arm never sees
            // one and a string could otherwise not hold a space at all.
            keymap::Action::PromptWrite => {
                let written = match &ev.logical_key {
                    bevy::input::keyboard::Key::Space => " ",
                    bevy::input::keyboard::Key::Character(s) => s.as_str(),
                    _ => continue,
                };
                prompt.insert_str(written);
                reselect(&mut prompt, &state, &pick);
            }
            // Deleting back to an empty text drops the highlight with it,
            // which on a create prompt is the other way out of the list:
            // `Return` goes back to opening a column.
            keymap::Action::PromptBackspace => {
                if let Some(prev) = prompt.prev_boundary() {
                    prompt.text.remove(prev);
                    prompt.cursor = prev;
                    reselect(&mut prompt, &state, &pick);
                }
            }
            // Deletes forward, so the cursor does not move.
            keymap::Action::PromptDelete => {
                if prompt.next_boundary().is_some() {
                    let at = prompt.cursor;
                    prompt.text.remove(at);
                    reselect(&mut prompt, &state, &pick);
                }
            }
            // The list claims Up and Down; Left and Right are the text's,
            // which is what makes the prompt usable when it opens on a value
            // that is already there.
            keymap::Action::PromptLeft => {
                if let Some(prev) = prompt.prev_boundary() {
                    prompt.cursor = prev;
                }
            }
            keymap::Action::PromptRight => {
                if let Some(next) = prompt.next_boundary() {
                    prompt.cursor = next;
                }
            }
            keymap::Action::PromptHome => prompt.cursor = 0,
            keymap::Action::PromptEnd => prompt.cursor = prompt.text.len(),
            keymap::Action::PromptStep(delta) => {
                let candidates = prompt_candidates(&state, &pick, &prompt.text);
                prompt.selected = step_selection(&candidates, prompt.selected, delta);
            }
            // The room-makers belong to the prompt that builds: where the
            // prompt edits a property of a node that already stands there,
            // making room is not an answer to anything. Which cells they are
            // allowed in is the table's, and it is the only place that says so
            // now.
            keymap::Action::OpenCell => {
                if apply_room_insert(
                    &mut state,
                    &mut pick,
                    |graph, scope| graph.plus_empty_cell(scope.local),
                    IVec3::Z,
                ) {
                    rebuild.0 = true;
                }
                break;
            }
            keymap::Action::OpenColumn => {
                if apply_room_insert(
                    &mut state,
                    &mut pick,
                    |graph, scope| graph.plus_empty_slab(layout::Axis::X, scope.local.x),
                    IVec3::X,
                ) {
                    rebuild.0 = true;
                }
                break;
            }
            keymap::Action::OpenRow => {
                if apply_room_insert(
                    &mut state,
                    &mut pick,
                    // Inside a Match a row belongs to the arm stack: it opens
                    // between two arms and the scope keeps its height, because
                    // the space is the Match's own and grows its footprint
                    // rather than the volume. Outside one, the row is the
                    // scope's and every node behind it steps back.
                    |graph, scope| match graph.match_containing(scope.local) {
                        Some(match_id) => graph.plus_arm_row(&match_id, scope.local.y),
                        None => graph.plus_empty_slab(layout::Axis::Y, scope.local.y),
                    },
                    IVec3::Y,
                ) {
                    rebuild.0 = true;
                }
                break;
            }
            // Only where a row stands lit, which is what `committable` says
            // and what the bar shows. A prompt nothing answers has not been
            // answered yet, and there is no second meaning for the key to fall
            // back on the way the create prompt has its column.
            //
            // What the commit leaves behind — whether INSERT goes on and
            // whether a node is owed a property — is `commit_outcome`'s,
            // because the mouse path has to reach the same conclusion.
            keymap::Action::CommitRow => {
                let candidates = prompt_candidates(&state, &pick, &prompt.text);
                if let Some(choice) = clamped_selection(&candidates, prompt.selected)
                    .and_then(|selected| candidates.get(selected))
                    .filter(|suggestion| suggestion.allowed)
                    .map(|suggestion| suggestion.action.clone())
                {
                    if let Some(outcome) = apply_prompt_action(&mut state, &mut pick, &choice) {
                        commit_outcome(
                            &state,
                            &mut pick,
                            outcome,
                            &mut prompt,
                            &mut pending,
                            &mut mode,
                            &mut rebuild,
                        );
                    }
                }
                break;
            }
            // NORMAL's own six keys, and the `Alt` layer's. They resolve here
            // because the table is one table, and they are answered by
            // `handle_arrow_keys` and `handle_edge_hop_keys` — which read the
            // same messages on cursors of their own. Falling through rather
            // than breaking: nothing was touched, so the rest of the batch is
            // still about the graph it was struck against.
            keymap::Action::CaretStep | keymap::Action::ShoveNode | keymap::Action::Hop => {}
            // EVALUATE's keys, and the two in NORMAL that lead into it. They
            // are `handle_eval_keys`', which holds the run and runs after this;
            // this system holds the editing, and borrowing the run here as well
            // would give it more parameters than a system may take.
            //
            // The steps fall through, for the reason the row above does:
            // nothing of the graph or the mode was touched. The three that
            // change the mode break, because the rest of the batch was struck
            // against the mode they leave — an `i` behind an `e` must not open
            // INSERT under the run the `e` is about to begin.
            keymap::Action::StepNext | keymap::Action::StepBack | keymap::Action::StepToStart => {}
            keymap::Action::EnterEvaluate
            | keymap::Action::RunToEnd
            | keymap::Action::LeaveEvaluate => break,
            // A dialog's keys, which `handle_modal_keys` answers. Unreachable
            // from here twice over: `captured` skips the batch while a dialog
            // stands, and without one no dialog row is alive to resolve to.
            keymap::Action::FieldStep
            | keymap::Action::SubmitValues
            | keymap::Action::CloseModal
            | keymap::Action::DiscardGraph
            | keymap::Action::ExampleStep(_)
            | keymap::Action::LoadExample => {}
        }
    }
}

/// EVALUATE's keys, and the two that lead into it from NORMAL — the run's half
/// of the table, answered on a cursor of its own the way `handle_arrow_keys`
/// answers the caret's.
///
/// Every arm calls what the matching button calls, so a key and the control
/// beside it cannot come to mean two different things: `begin_evaluation` for
/// `e` and `▶`, `request_run_to_end` for `Shift+e`, `Ctrl+Shift+l` and `▶▌`,
/// and the step functions for `◀`, `▶` and `■`.
///
/// The context is asked afresh per message, as `handle_editor_keys` asks it:
/// the `e` at the head of a burst turns the rest of it into EVALUATE's keys.
///
/// One thing the keys do that the buttons do not: a start the graph's errors
/// refuse sets the list blinking (`DiagnosticsAlarm` says why only here).
#[allow(clippy::too_many_arguments)]
fn handle_eval_keys(
    mut key_events: MessageReader<KeyboardInput>,
    keys: Res<ButtonInput<KeyCode>>,
    text_inputs: Query<&TextInput>,
    mut eval: ResMut<EvalState>,
    mode: Res<EditorMode>,
    state: Res<GraphState>,
    pick: Res<PickState>,
    prompt: Res<InsertPrompt>,
    draft: Res<DraftState>,
    orbit: Res<camera::OrbitCamera>,
    diagnostics: Res<Diagnostics>,
    mut open: ResMut<DiagnosticsOpen>,
    mut alarm: ResMut<DiagnosticsAlarm>,
    time: Res<Time>,
) {
    let mods = keymap::Mods {
        shift: keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight),
        ctrl: keys.pressed(KeyCode::ControlLeft) || keys.pressed(KeyCode::ControlRight),
    };
    let aiming = alt_held(&keys);
    for ev in key_events.read() {
        if ev.state != bevy::input::ButtonState::Pressed {
            continue;
        }
        // Inside the loop, unlike `handle_editor_keys`' guard: a step that
        // fails opens the error modal, and the keys behind it in the batch
        // belong to that modal from then on.
        if keyboard_captured(&text_inputs, &eval) {
            continue;
        }
        let context = keymap::context(
            mode_now(*mode, &eval),
            modal_kind(&eval.phase),
            &state,
            &pick,
            &prompt,
            &draft,
            aiming,
            exploring(&orbit),
        );
        let Some((action, binding)) = keymap::resolve(&context, &ev.logical_key, mods) else {
            continue;
        };
        if binding.once && ev.repeat {
            continue;
        }
        match action {
            keymap::Action::EnterEvaluate | keymap::Action::RunToEnd => {
                if start_refused(&eval, &diagnostics) {
                    alarm.since = Some(time.elapsed_secs());
                }
                if action == keymap::Action::EnterEvaluate {
                    begin_evaluation(&mut eval, &state, &diagnostics, &mut open);
                } else {
                    request_run_to_end(&mut eval, &state, &diagnostics, &mut open);
                }
            }
            keymap::Action::StepNext => step_next(&mut eval, &state),
            keymap::Action::StepBack => step_back(&mut eval),
            keymap::Action::StepToStart => step_to_start(&mut eval),
            keymap::Action::LeaveEvaluate => leave_evaluation(&mut eval),
            // Everything else is the editor's, the caret's or the wiring's.
            _ => {}
        }
    }
}

/// A run started from INSERT leaves INSERT first — the same leaving `Escape`
/// does, so a half-built node goes and an edge being aimed is let go.
///
/// Reactive rather than written into each way of starting a run, because there
/// are five of them — `e`, `Shift+e`, `▶`, `▶▌` and the control's EVALUATE
/// half — and the buttons are pressable in INSERT. It is what keeps
/// `EditorMode`'s promise that the resource holds NORMAL while a run is on
/// screen, which is the mode the run hands back.
///
/// The values modal counts as on the way: the graph has to stand still while
/// its Inputs are being answered for, not change under the modal the moment
/// it closes.
#[allow(clippy::too_many_arguments)]
fn yield_insert_to_run(
    eval: Res<EvalState>,
    mut state: ResMut<GraphState>,
    mut pick: ResMut<PickState>,
    mut prompt: ResMut<InsertPrompt>,
    mut pending: ResMut<PendingNode>,
    mut draft: ResMut<DraftState>,
    mut mode: ResMut<EditorMode>,
    mut rebuild: ResMut<NeedsRebuild>,
) {
    if *mode != EditorMode::Insert
        || !matches!(
            eval.phase,
            EvalPhase::InputPrompt { .. } | EvalPhase::Running { .. }
        )
    {
        return;
    }
    leave_insert_mode(
        &mut state,
        &mut pick,
        &mut prompt,
        &mut pending,
        &mut draft,
        &mut mode,
        &mut rebuild,
    );
}

/// What a keyboard draft opens on, and what it may reach.
///
/// An input that already carries an edge opens on that edge's own source, so
/// the first thing a nav key does is re-point something that is already there
/// rather than propose something new. That is what makes INSERT on an anchor
/// one act and not two: creating an edge and changing one are the same act seen
/// at two different anchors, and the key that starts them is the same key.
///
/// An anchor with nothing on it opens on the nearest thing it could reach.
/// Nearest by address, because the caret navigates by address — measuring in
/// pixels here would make the proposal depend on where the camera happens to be
/// standing, and the keyboard is the hand that does not look.
fn open_caret_draft(
    state: &GraphState,
    grading: &lod::Lod,
    anchor: &model::anchor::Id,
    caret_before: IVec3,
) -> Option<EdgeDraft> {
    let root = state.root_graph();
    let layout_anchor = root.try_layout_anchor(anchor)?;
    let source_is_output = matches!(layout_anchor.anchor, model::anchor::EAnchor::Output);
    let source_cells = root.anchor_cells_of(anchor)?;
    let candidates = draft_candidates(state, grading, anchor, source_is_output);
    // The edge already arriving here, if this anchor is where one arrives. Only
    // offered as the opening proposal when it is something the rule would offer
    // anyway — an edge wired before a node moved may now cross a boundary that
    // is no longer allowed, and opening on it would propose a wiring that
    // `commit_draft` then refuses.
    let standing = infer::source_anchor_for_input(&root.graph, anchor)
        .filter(|from| candidates.iter().any(|(id, _)| id == from));
    let target = standing.or_else(|| {
        let from = *source_cells.first()?;
        candidates
            .iter()
            .min_by_key(|(_, cell)| (*cell - from).length_squared())
            .map(|(id, _)| id.clone())
    });
    Some(EdgeDraft {
        source_anchor_id: anchor.clone(),
        source_is_output,
        source_cells,
        target_anchor_id: target,
        aim: DraftAim::Caret { caret_before },
    })
}

/// Put the caret on the draft's far end.
///
/// The caret marks what is being aimed at, so where the edge would land is read
/// the way every other address in the editor is read — and so the camera goes
/// there, which is the only way to aim at something standing outside the
/// screen. It is also what makes the return to the source on commit mean
/// anything: the caret has somewhere to come back from.
///
/// It stays where it is when the far end stands somewhere the caret may not —
/// the same volume test caret navigation goes through, asked of the program
/// and not of one scope.
///
/// A Tunnel's input reads as such an end and is not one. It hangs outside the
/// scope it belongs to, at node-local `(0, 0, -1)`, which is what keeps it out
/// of every shape — but the cell it hangs on is a cell of the scope around it
/// and as much part of the program's volume as any other, so the caret follows
/// the aim onto it like anywhere else. The same standing is what lets INSERT
/// open a draft there rather than offer to build a node
/// (`LayoutGraph::tunnel_input_at`).
fn follow_draft_target(state: &GraphState, pick: &mut PickState, draft: &EdgeDraft) {
    let Some(cell) = draft
        .target_anchor_id
        .as_ref()
        .and_then(|id| state.root_graph().anchor_cell(id))
    else {
        return;
    };
    if state.root_graph().clamp_to_volume(cell) == cell {
        pick.selected_pos = cell;
    }
}

/// Whether the caret is standing somewhere the draft put it.
///
/// The question `sync_prompt_seed` has to ask before it tears a caret draft
/// down. A caret move used to be reason enough — the caret leaving a cell is
/// what unmakes what was open on it — but the caret now travels *with* the
/// draft, so its own steps would end it on the first one.
///
/// Either end counts. The far end is where the caret usually stands, and the
/// anchor the draft began at is where it stands when the far end has no
/// address to offer — or when there was nothing to aim at in the first place.
/// Anywhere else is a move the draft did not make, which is a click somewhere
/// else, which is the statement the teardown is for.
fn draft_holds_caret(state: &GraphState, pick: &PickState, draft: &DraftState) -> bool {
    let Some(aimed) = draft.active.as_ref() else {
        return false;
    };
    if !matches!(aimed.aim, DraftAim::Caret { .. }) {
        return false;
    }
    if aimed.source_cells.contains(&pick.selected_pos) {
        return true;
    }
    aimed
        .target_anchor_id
        .as_ref()
        .and_then(|id| state.root_graph().anchor_cells_of(id))
        .is_some_and(|cells| cells.contains(&pick.selected_pos))
}

/// The next anchor in a direction: the nearest one whose way lies that way.
///
/// "That way" is a 90° cone about the axis, and a right angle is exactly what
/// makes six keys reach everything. Each candidate is handed to the direction
/// its offset leans furthest along — the axis whose component is the largest —
/// so the six cones tile the whole of the space with no gap and nothing left
/// out. A cone of any other angle would either overlap into ambiguity or leave
/// the diagonals unreachable, and a diagonal is where half the graph is.
///
/// A candidate exactly on a boundary belongs to both cones it lies between,
/// deliberately: it is equally that way and this way, and which key gets there
/// first is then a question of distance rather than of a tie-break nobody
/// could see.
///
/// Measured from the **current target**, not from the source. The far end is
/// what moves, so a step is a step taken by it; measured from the anchor the
/// draft began at, every direction would answer with the same nearest
/// candidate over and over.
///
/// Integers throughout, so a tie is a tie in fact and not in floating point.
/// There is no wrap — nothing that way is no move, which is the same answer the
/// caret gives when it is walked against a face of its volume.
fn step_draft_target(
    candidates: &[(model::anchor::Id, IVec3)],
    from: IVec3,
    direction: IVec3,
) -> Option<model::anchor::Id> {
    candidates
        .iter()
        .filter_map(|(id, cell)| {
            let delta = *cell - from;
            // `direction` is a unit axis, so this is the offset's component
            // along it — positive when the candidate lies the way the key
            // points, and equal to that component's magnitude.
            let along = delta.dot(direction);
            if along <= 0 || along < delta.abs().max_element() {
                return None;
            }
            // Nearest outright, and the more aligned of two equally near ones.
            // Both are wanted: a step should land on what is closest, and where
            // two are as close the one straighter ahead is the one the key was
            // pointing at.
            let sideways = (delta - direction * along).length_squared();
            Some((delta.length_squared(), sideways, id))
        })
        // `min_by_key` keeps the first of equal minima and `draft_candidates`
        // hands the list over in address order, so two candidates as near and
        // as straight ahead as each other resolve the same way every time
        // rather than swapping places between frames.
        .min_by_key(|(distance, sideways, _)| (*distance, *sideways))
        .map(|(_, _, id)| id.clone())
}

/// Direction of each key in layout coordinates, named by its vim letter — the
/// arrows carry the same four names. Layout `+Y` renders downward and `+Z` runs
/// Input-to-Output, so both are inverted relative to the pre-flip bindings — the
/// keys still move the caret the same way on screen.
///
/// Out here rather than inside `handle_arrow_keys` because a draft edge is
/// aimed with the same six directions. Which way is up must be one answer: two
/// tables would let the caret and the draft disagree about it, and the user
/// would be holding two keyboards.
fn caret_delta(dir: char, shift: bool) -> Option<IVec3> {
    match (dir, shift) {
        ('k', false) => Some(IVec3::new(-1, 0, 0)),
        ('k', true) => Some(IVec3::new(0, -1, 0)),
        ('j', false) => Some(IVec3::new(1, 0, 0)),
        ('j', true) => Some(IVec3::new(0, 1, 0)),
        ('h', false) => Some(IVec3::new(0, 0, -1)),
        ('l', false) => Some(IVec3::new(0, 0, 1)),
        _ => None,
    }
}

/// The vim letter a key stands for, whichever of its two names was struck.
///
/// `hjkl` is read from the character the layout produced rather than from the
/// key's position, so the binding follows the letter on a Dvorak or a Neo
/// keyboard instead of following QWERTY's geometry. The arrows fold onto the
/// same four, which is what makes them the same four directions under two
/// names rather than two sets of bindings.
fn nav_letter(key: &bevy::input::keyboard::Key) -> Option<char> {
    match key {
        bevy::input::keyboard::Key::ArrowUp => Some('k'),
        bevy::input::keyboard::Key::ArrowDown => Some('j'),
        bevy::input::keyboard::Key::ArrowLeft => Some('h'),
        bevy::input::keyboard::Key::ArrowRight => Some('l'),
        bevy::input::keyboard::Key::Character(s) => {
            let mut chars = s.chars();
            // Shift reports the uppercase character; the shifted meaning comes
            // from the modifier, as it does for the arrows.
            let c = chars.next()?.to_ascii_lowercase();
            (chars.next().is_none() && matches!(c, 'h' | 'j' | 'k' | 'l')).then_some(c)
        }
        _ => None,
    }
}

/// Let go of an armed shove on every key that is not one of the six under
/// `Ctrl` (see `ArmedShove`).
///
/// Those six are `handle_arrow_keys`' to answer, since only it knows whether
/// the key is the same shove again. `Ctrl` and `Shift` on their own are not a
/// keystroke in this sense: they are how the second press is made, and `Shift`
/// is part of a shove along Y. `Alt` is, because it hands the six keys to the
/// wiring.
fn disarm_shove(
    keys: Res<ButtonInput<KeyCode>>,
    mut key_events: MessageReader<KeyboardInput>,
    mut pick: ResMut<PickState>,
) {
    if pick.armed_shove.is_none() {
        key_events.clear();
        return;
    }
    let ctrl = keys.pressed(KeyCode::ControlLeft) || keys.pressed(KeyCode::ControlRight);
    let other = key_events
        .read()
        .filter(|ev| ev.state == bevy::input::ButtonState::Pressed && !ev.repeat)
        .any(|ev| match &ev.logical_key {
            bevy::input::keyboard::Key::Control | bevy::input::keyboard::Key::Shift => false,
            key => !(ctrl && !alt_held(&keys) && nav_letter(key).is_some()),
        });
    if other {
        pick.armed_shove = None;
    }
}

/// Caret navigation in NORMAL: the arrow keys and the vim letters `hjkl`,
/// which are the same four directions under two names.
///
/// Whether the six keys may act here is `keymap::resolve`'s, as it is for
/// every other system that reads the keyboard — so a direction the bar does
/// not list is a direction the caret does not take, and `Ctrl` shoving a node
/// rather than moving the caret is one row in the table rather than an `if`
/// buried here.
///
/// *Which way* each key points stays `caret_delta`'s, and deliberately: the
/// caret and a draft edge are aimed with the same six directions, and two
/// tables would let them disagree about which way is up. The table says a key
/// may move something; `caret_delta` says where to.
#[allow(clippy::too_many_arguments)]
fn handle_arrow_keys(
    keys: Res<ButtonInput<KeyCode>>,
    mut key_events: MessageReader<KeyboardInput>,
    text_inputs: Query<&TextInput>,
    mut state: ResMut<GraphState>,
    mut pick: ResMut<PickState>,
    mut rebuild: ResMut<NeedsRebuild>,
    eval: Res<EvalState>,
    mode: Res<EditorMode>,
    prompt: Res<InsertPrompt>,
    draft: Res<DraftState>,
    orbit: Res<camera::OrbitCamera>,
    mut notices: ResMut<Notices>,
) {
    // INSERT mode freezes the caret: the keys belong to NORMAL and EVALUATE,
    // and moving a node (Ctrl+key) is a NORMAL operation — the table refuses
    // it in EVALUATE, where `Ctrl` steps the run. The letters are dropped
    // along with the guard, so a key struck under it doesn't fire once it
    // lifts.
    //
    // `keyboard_captured` covers the arrows here, not just the letters. It
    // used to gate only `hjkl`, and the arrows — which come from `ButtonInput`
    // rather than from the message — walked straight past it: typing in a
    // field, Left and Right moved the text cursor *and* the caret, and the
    // travelling caret pulled the panel out from under the typist.
    if *mode == EditorMode::Insert || keyboard_captured(&text_inputs, &eval) {
        key_events.clear();
        return;
    }
    // `Alt` takes the same six keys and means the wiring instead of the grid —
    // `handle_edge_hop_keys` has them, and a step of one cell taken alongside
    // a hop of a whole edge would be the caret answering two keys at once.
    //
    // No `clear()` on the way out, unlike the guard above: the messages are
    // the other system's to read, and each `MessageReader` walks the stream on
    // a cursor of its own.
    if alt_held(&keys) {
        return;
    }
    let mods = keymap::Mods {
        shift: keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight),
        ctrl: keys.pressed(KeyCode::ControlLeft) || keys.pressed(KeyCode::ControlRight),
    };

    // `hjkl` rides alongside the arrows, through the one fold `nav_letter`
    // performs for the draft as well. Repeats are dropped so a held key steps
    // once, the way `just_pressed` bounds the arrows.
    let letter = key_events
        .read()
        .filter(|ev| ev.state == bevy::input::ButtonState::Pressed && !ev.repeat)
        .find(|ev| {
            matches!(ev.logical_key, bevy::input::keyboard::Key::Character(_))
                && nav_letter(&ev.logical_key).is_some()
        })
        .map(|ev| ev.logical_key.clone());

    // The arrows come from `ButtonInput`, which carries no key to hand the
    // table — so the one the press stands for is named here. The table is
    // asked about a key either way, because a binding that held for the letter
    // and not for the arrow beside it would be two bindings wearing one row.
    let arrow = if keys.just_pressed(KeyCode::ArrowUp) {
        Some(bevy::input::keyboard::Key::ArrowUp)
    } else if keys.just_pressed(KeyCode::ArrowDown) {
        Some(bevy::input::keyboard::Key::ArrowDown)
    } else if keys.just_pressed(KeyCode::ArrowLeft) {
        Some(bevy::input::keyboard::Key::ArrowLeft)
    } else if keys.just_pressed(KeyCode::ArrowRight) {
        Some(bevy::input::keyboard::Key::ArrowRight)
    } else {
        None
    };

    let Some(struck) = arrow.or(letter) else {
        return;
    };
    // `Alt` is off by the guard above, so the context is NORMAL's or
    // EVALUATE's.
    let context = keymap::context(
        mode_now(*mode, &eval),
        modal_kind(&eval.phase),
        &state,
        &pick,
        &prompt,
        &draft,
        false,
        exploring(&orbit),
    );
    let shoving = match keymap::resolve(&context, &struck, mods) {
        Some((keymap::Action::ShoveNode, _)) => true,
        Some((keymap::Action::CaretStep, _)) => false,
        // Every other action in the table belongs to another system, and a key
        // no row claims moves nothing.
        _ => return,
    };
    // A shove that was armed is answered by this key, whatever it does: the
    // same shove forces it, anything else lets go of it.
    let armed = pick.armed_shove.take();
    let Some(delta) = nav_letter(&struck).and_then(|dir| caret_delta(dir, mods.shift)) else {
        return;
    };

    if shoving {
        // Move the node under the current selection (if any) and keep
        // the selection anchored to it — the effective position may differ
        // from `selected + delta` when the move jumped over a match.
        // The node lives in whichever scope the caret addresses.
        let Some(scope) = state.scope_of_caret(&pick) else {
            return;
        };
        let scope_graph = state.root_graph().resolve_context(&scope.path);
        if let Some(node_id) = scope_graph.node_at(scope.local) {
            let shove = ArmedShove {
                node_id: node_id.clone(),
                delta,
            };
            let force = armed.as_ref() == Some(&shove);
            let (new_layout, effective_local, blocked) =
                scope_graph.move_node_delta(node_id, delta, layout::Widening::Refused);
            // A face of the volume took the shove away before any settle could.
            // A shove is one step on one axis, so what came back is the layout
            // as it stood: there is nothing to write and nothing to settle,
            // only the reason to show.
            if let Some(reason) = blocked {
                debug!("shove refused: blocked={reason:?}, forced={force}");
                notices.push(blocked_notice(reason));
                return;
            }
            let scope_origin = state.root_graph().scope_offset(&scope.path);
            let before = state.layout_graph.clone();
            if let Some(target) = state.root_graph_mut().resolve_context_mut(&scope.path) {
                *target = new_layout;
            }
            // A move may not widen the scope, so a settle that could only finish
            // by widening it puts the move back instead — `resettle_bounded` has
            // the two ways that happens. Nor may it turn an edge backwards in Z,
            // and that is put back the same way. Nothing else changes then: not
            // the caret, not the scene, because nothing about the graph changed.
            //
            // Except that the last of the three is armed: the same key once
            // more forces the shove, pushing the consumers back. Not after a
            // forced one, which only fails where there is no room for them,
            // and a second press would fail the same way — so that is what
            // a notice says of it, as it says of the other two.
            match state.resettle_bounded(before, force) {
                Ok(()) => {}
                Err(Refusal::Flow) if !force => {
                    pick.armed_shove = Some(shove);
                    return;
                }
                Err(Refusal::Flow) => {
                    notices.push(blocked_notice(layout::Blocked::Room));
                    return;
                }
                Err(Refusal::Blocked(reason)) => {
                    notices.push(blocked_notice(reason));
                    return;
                }
            }
            // `move_node_delta` may report a different cell than
            // `local + delta` when the move jumped a match footprint.
            pick.selected_pos = effective_local + scope_origin;
            rebuild.0 = true;
        }
    } else {
        // Plain move: navigate the selection between grid crossings. The
        // caret stays inside the graph volume — its faces are where the grid
        // ends, and only an explicit action may push them outward — so a move
        // against a face is simply no move at all.
        let target = state
            .root_graph()
            .clamp_to_volume(pick.selected_pos + delta);
        if target != pick.selected_pos {
            pick.selected_pos = target;
            rebuild.0 = true;
        }
    }
}

/// The anchor the caret stands on and which of its rows, if it stands on one.
///
/// The row and not the anchor alone, because an anchor is a column — one cell
/// per leaf of the type it carries (`layout::anchor_cells`) — so which cell
/// the caret is on is which *type* it is on. Everything `Alt` does reads that:
/// a hop lands on the row at the far end that admits this one.
///
/// Found by matching the caret's cell against the anchor's own list rather
/// than by reading `CellRole`'s `leaf`. The two agree everywhere the second
/// answers, and only the first answers for a Tunnel's input — which claims no
/// cell of any shape and is resolved through `LayoutGraph::tunnel_input_at`
/// instead.
fn anchor_row_at_caret(state: &GraphState, pick: &PickState) -> Option<(model::anchor::Id, usize)> {
    let anchor = anchor_at_caret(state, pick)?;
    let cells = state.root_graph().anchor_cells_of(&anchor)?;
    Some((
        anchor,
        cells
            .iter()
            .position(|cell| *cell == pick.selected_pos)
            .unwrap_or(0),
    ))
}

/// The rows an anchor draws, each paired with the row index it owns.
///
/// The renderer's own answer — `spawn_edge_strands` asks it of both ends of
/// every edge — so that a hop lands where the strand it followed does. The
/// fallback matters as much as the question: an input that constrains nothing,
/// an Output's or a Match's or a TypeCast's, declares no type at all, and its
/// rows are the rows of whatever is wired into it.
///
/// Nothing is narrowed by a run, because `Alt` is not offered during one. What
/// a run leaves on an anchor is a row it took; the rows here are the rows the
/// graph as written has.
fn anchor_rows(
    flat_graph: &model::expr_graph::ExprGraph,
    function_declarations: &std::collections::HashMap<
        model::function_declaration::FunctionDeclarationId,
        model::function_declaration::FunctionDeclaration,
    >,
    anchor: &model::anchor::Id,
) -> Vec<(usize, infer::EType)> {
    infer::anchor_type(flat_graph, anchor, function_declarations)
        .or_else(|| infer::incoming_anchor_type(flat_graph, anchor, function_declarations))
        .map(|t| render::drawn_rows(&t, None))
        .unwrap_or_default()
}

/// The leaf type one row of an anchor carries — the type a hop from that row
/// follows.
fn row_leaf(
    flat_graph: &model::expr_graph::ExprGraph,
    function_declarations: &std::collections::HashMap<
        model::function_declaration::FunctionDeclarationId,
        model::function_declaration::FunctionDeclaration,
    >,
    anchor: &model::anchor::Id,
    row: usize,
) -> Option<infer::EType> {
    anchor_rows(flat_graph, function_declarations, anchor)
        .into_iter()
        .find(|(index, _)| *index == row)
        .map(|(_, leaf)| leaf)
}

/// Which row of `anchor` admits `leaf`, if any does.
///
/// The rule the ribbons are drawn by, read out of `spawn_edge_strands` so the
/// caret and the strand cannot answer differently. Asked as subsumption rather
/// than by kind because a row may be a literal: a `1` belongs on the `1` row
/// of a `1|2` anchor and not merely on some Integer row.
///
/// `None` is what the ribbon draws as a gap: no row accepts the strand, so it
/// stops short of the anchor and lands nowhere. The caret has to land somewhere
/// all the same, and its callers take the first row then — a jump follows the
/// caret's type where the far end has it; where it has not, the jump still
/// happens, because refusing to move would leave the key doing nothing at
/// exactly the moment the wiring is worth looking at.
fn admitting_row(
    flat_graph: &model::expr_graph::ExprGraph,
    function_declarations: &std::collections::HashMap<
        model::function_declaration::FunctionDeclarationId,
        model::function_declaration::FunctionDeclaration,
    >,
    anchor: &model::anchor::Id,
    leaf: &infer::EType,
) -> Option<usize> {
    anchor_rows(flat_graph, function_declarations, anchor)
        .into_iter()
        .find(|(_, row)| infer::subsumes(row, leaf))
        .map(|(index, _)| index)
}

/// The same rule read backwards: which row of `from` is the one whose strand
/// lands on row `row` of `to`.
///
/// Hopping against the flow — from an input back to whatever feeds it — needs
/// the inverse of `admitting_row`, and takes it by asking the forward question
/// of every row rather than by stating a second rule. There is one rule about
/// which row meets which, and it is written down once.
fn row_landing_on(
    flat_graph: &model::expr_graph::ExprGraph,
    function_declarations: &std::collections::HashMap<
        model::function_declaration::FunctionDeclarationId,
        model::function_declaration::FunctionDeclaration,
    >,
    from: &model::anchor::Id,
    to: &model::anchor::Id,
    row: usize,
) -> usize {
    anchor_rows(flat_graph, function_declarations, from)
        .into_iter()
        .find(|(_, leaf)| admitting_row(flat_graph, function_declarations, to, leaf) == Some(row))
        .map_or(0, |(index, _)| index)
}

/// Whether the scope an anchor stands in is one the grading has closed over.
///
/// A hop into a volume that is not drawn would put the caret where nothing can
/// be looked at. The same question `draft_candidates` asks of every anchor it
/// offers, asked here of one.
fn anchor_is_hidden(
    root: &layout::LayoutGraph,
    grading: &lod::Lod,
    anchor: &model::anchor::Id,
) -> bool {
    root.try_layout_anchor(anchor)
        .and_then(|layout_anchor| root.context_of_node(&layout_anchor.node_id))
        .is_none_or(|context| grading.hidden(&context))
}

/// Every anchor an edge reaches from `anchor`, with the cell it is addressed
/// by, in address order.
///
/// One list whichever end the caret is standing at, but the two ends ask the
/// table two different questions. An output may feed as many consumers as it
/// likes, so its side is a walk of every entry whose source is this anchor, and
/// the list is then the choice `Alt` offers. An input carries at most one
/// incoming edge — the table is keyed by the arriving end, so there is nowhere
/// for a second — and its side is a single lookup with nothing to choose.
///
/// Sorted for the reason `draft_candidates` is sorted, and the output side is
/// why: it walks a hash map, and a choice that reshuffled on a tie would have
/// the editor pointing at a different edge from one frame to the next while
/// nothing moved. The anchor id closes the order for good, since the ends the
/// walk yields are distinct keys.
fn hop_candidates(
    state: &GraphState,
    grading: &lod::Lod,
    anchor: &model::anchor::Id,
    is_output: bool,
) -> Vec<(model::anchor::Id, IVec3)> {
    let root = state.root_graph();
    let ends: Vec<model::anchor::Id> = if is_output {
        root.graph
            .incoming_edge
            .iter()
            .filter(|(_, from)| *from == anchor)
            .map(|(to, _)| to.clone())
            .collect()
    } else {
        infer::source_anchor_for_input(&root.graph, anchor)
            .into_iter()
            .collect()
    };
    let mut out: Vec<(model::anchor::Id, IVec3)> = ends
        .into_iter()
        .filter(|id| !anchor_is_hidden(root, grading, id))
        .filter_map(|id| root.anchor_cell(&id).map(|cell| (id, cell)))
        .collect();
    out.sort_by(|(a_id, a), (b_id, b)| (a.x, a.y, a.z, a_id).cmp(&(b.x, b.y, b.z, b_id)));
    out
}

/// Every anchor the caret could be put on, with the cell it is addressed by.
///
/// `draft_candidates` without the question of whether an edge may join them:
/// moving to an anchor proposes nothing, so every anchor that is drawn is one
/// the caret may stand on. What it is for is the caret that is standing on no
/// anchor at all, where `Alt` has no wiring to follow and reaches for the
/// nearest anchor that way instead.
fn reachable_anchors(state: &GraphState, grading: &lod::Lod) -> Vec<(model::anchor::Id, IVec3)> {
    let root = state.root_graph();
    let mut out: Vec<(model::anchor::Id, IVec3)> = Vec::new();
    for walked in root.walk_all() {
        if grading.hidden(&walked.context) {
            continue;
        }
        let Some(node) = walked
            .layout_graph
            .graph
            .nodes
            .get(&walked.layout_node.node_id)
        else {
            continue;
        };
        for (anchor_id, _) in node.anchors() {
            let Some(cell) = root.anchor_cell(&anchor_id) else {
                continue;
            };
            out.push((anchor_id, cell));
        }
    }
    out.sort_by(|(a_id, a), (b_id, b)| (a.x, a.y, a.z, a_id).cmp(&(b.x, b.y, b.z, b_id)));
    out
}

/// Put the caret on one row of an anchor.
///
/// It stays where it is when that cell lies outside the volume the caret may
/// walk — the same test every other caret move goes through, and the same
/// answer: a move against a face is no move at all. A row the anchor does not
/// have falls back to its first, which is the type rule giving up rather than
/// the hop.
fn land_caret_on(
    state: &GraphState,
    pick: &mut PickState,
    rebuild: &mut NeedsRebuild,
    anchor: &model::anchor::Id,
    row: usize,
) {
    let Some(cells) = state.root_graph().anchor_cells_of(anchor) else {
        return;
    };
    let Some(cell) = cells.get(row).or_else(|| cells.first()).copied() else {
        return;
    };
    if state.root_graph().clamp_to_volume(cell) != cell {
        return;
    }
    if pick.selected_pos != cell {
        pick.selected_pos = cell;
        rebuild.0 = true;
    }
}

/// The candidate a fresh grip opens on.
///
/// The first whose far end carries the caret's own type, and the first
/// outright where none does. "First" is the address order `hop_candidates`
/// hands the list over in, so the edge `Alt` points at the moment it is
/// pressed is the same edge every time.
fn default_hop_target(
    flat_graph: &model::expr_graph::ExprGraph,
    function_declarations: &std::collections::HashMap<
        model::function_declaration::FunctionDeclarationId,
        model::function_declaration::FunctionDeclaration,
    >,
    leaf: Option<&infer::EType>,
    candidates: &[(model::anchor::Id, IVec3)],
) -> Option<model::anchor::Id> {
    let carries = |id: &model::anchor::Id| match leaf {
        Some(leaf) => anchor_rows(flat_graph, function_declarations, id)
            .iter()
            .any(|(_, row)| infer::subsumes(row, leaf)),
        None => false,
    };
    candidates
        .iter()
        .find(|(id, _)| carries(id))
        .or_else(|| candidates.first())
        .map(|(id, _)| id.clone())
}

/// The candidate one step on from `current`, wrapping round the end.
///
/// What is left when the cone `step_draft_target` casts finds nothing that
/// way. Two consumers standing at the same X and the same Y differ only in
/// depth, and no key aims at depth while `Alt` is held — `h` and `l` are the
/// hop itself. Without a wrap they would be a choice that cannot be made.
fn wrap_hop_target(
    candidates: &[(model::anchor::Id, IVec3)],
    current: Option<&model::anchor::Id>,
    forward: bool,
) -> Option<model::anchor::Id> {
    if candidates.is_empty() {
        return None;
    }
    let at = current
        .and_then(|id| candidates.iter().position(|(other, _)| other == id))
        .unwrap_or(0);
    let len = candidates.len();
    let next = if forward {
        (at + 1) % len
    } else {
        (at + len - 1) % len
    };
    candidates.get(next).map(|(id, _)| id.clone())
}

/// Walking the wiring: `Alt` and the six nav keys move the caret along the
/// edges the graph holds, rather than across the cells it occupies.
///
/// Held alone, `Alt` says which edge the next key would take — the strand it
/// would run along wears the caret's white on the blink (`paint_edge_hop`).
/// That is the whole of what holding it does: nothing is proposed, nothing is
/// committed, and letting go leaves the graph exactly as it was.
///
/// The directions are the ones every other part of the editor uses, out of the
/// one table (`caret_delta`, `nav_letter`), but what they mean here is the
/// wiring and not the grid:
///
/// * `h`/`l` hop. Against the flow, `h` leaves an input for whatever feeds it
///   and leaves an output for its own node's input; along the flow, `l` is the
///   mirror of that. So the two keys read the same way they always did — back
///   toward the Inputs, on toward the Output — while the step they take is a
///   whole edge or a whole node instead of a cell.
/// * `k`/`j` at an input step between the inputs of one call, which stand in a
///   row along +X: exactly the axis those two keys already move on.
/// * `k`/`j` at an output, with or without `Shift`, change *which* edge is
///   pointed at. An output may feed many consumers and an input is fed by at
///   most one, so the choice exists at exactly one of the two ends and the two
///   meanings never meet.
///
/// A caret standing on no anchor has no wiring to follow, and there `Alt`
/// reaches for the nearest anchor the key points at — the same 90° cone
/// `step_draft_target` casts for a draft, over every anchor that is drawn.
#[allow(clippy::too_many_arguments)]
fn handle_edge_hop_keys(
    keys: Res<ButtonInput<KeyCode>>,
    mut key_events: MessageReader<KeyboardInput>,
    text_inputs: Query<&TextInput>,
    state: Res<GraphState>,
    mut pick: ResMut<PickState>,
    mut hop: ResMut<EdgeHop>,
    mut rebuild: ResMut<NeedsRebuild>,
    eval: Res<EvalState>,
    mode: Res<EditorMode>,
    clipping: Res<lod::Clipping>,
    prompt: Res<InsertPrompt>,
    draft: Res<DraftState>,
    orbit: Res<camera::OrbitCamera>,
) {
    // The gates the caret's own keys go through, and the key itself. INSERT
    // owns the keyboard, a modal or a focused field owns the letters — and the
    // grip goes with any of them, so nothing is left lit on a picture the user
    // has moved on from. A run is not a gate any more: following an edge
    // changes nothing, and following the data is what a run is looked at for.
    let held = alt_held(&keys);
    if !held || *mode != EditorMode::Normal || keyboard_captured(&text_inputs, &eval) {
        if hop.from.is_some() {
            hop.release();
        }
        key_events.clear();
        return;
    }
    let shift = keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight);

    // Read before anything is worked out, so the messages are drained on every
    // frame the guard above let through — a message survives two updates, and
    // one left standing would fire against a graph that has moved on.
    //
    // Repeats dropped so a held key steps once, the way `just_pressed` bounds
    // the arrows — and the arrows alongside the letters, since `Alt` plus a
    // letter reports a different character on some layouts while an arrow is
    // an arrow everywhere.
    let letter = key_events
        .read()
        .filter(|ev| ev.state == bevy::input::ButtonState::Pressed && !ev.repeat)
        .find(|ev| {
            matches!(ev.logical_key, bevy::input::keyboard::Key::Character(_))
                && nav_letter(&ev.logical_key).is_some()
        })
        .map(|ev| ev.logical_key.clone());
    let arrow = if keys.just_pressed(KeyCode::ArrowUp) {
        Some(bevy::input::keyboard::Key::ArrowUp)
    } else if keys.just_pressed(KeyCode::ArrowDown) {
        Some(bevy::input::keyboard::Key::ArrowDown)
    } else if keys.just_pressed(KeyCode::ArrowLeft) {
        Some(bevy::input::keyboard::Key::ArrowLeft)
    } else if keys.just_pressed(KeyCode::ArrowRight) {
        Some(bevy::input::keyboard::Key::ArrowRight)
    } else {
        None
    };
    // The table decides whether the keyboard is the wiring's right now, and no
    // more than that: which of the six a hop then follows, and to where, is
    // worked out below from the anchor and its rows, and cannot be said in a
    // row of a table. So every `Alt` row answers every direction, and what
    // this gate really refuses is a key no row claims at all.
    //
    // `None` is also the ordinary case — `Alt` held with nothing struck — and
    // the reach below reads it as the request for a preview that it is.
    let direction = arrow.or(letter).and_then(|struck| {
        let context = keymap::context(
            mode_now(*mode, &eval),
            modal_kind(&eval.phase),
            &state,
            &pick,
            &prompt,
            &draft,
            true,
            exploring(&orbit),
        );
        let mods = keymap::Mods { shift, ctrl: false };
        matches!(
            keymap::resolve(&context, &struck, mods),
            Some((keymap::Action::Hop, _))
        )
        .then(|| nav_letter(&struck))
        .flatten()
    });

    let here = anchor_row_at_caret(&state, &pick);
    // Which anchor is being reached from is the caret's answer and nothing
    // else's, so the grip is re-taken the moment the caret comes to rest
    // somewhere else — including after a hop of its own. Only `to` is allowed
    // to be something the user chose, which is why it is the one field a step
    // between candidates writes.
    let (anchor, row) = match &here {
        Some((anchor, row)) => (Some(anchor.clone()), *row),
        None => (None, 0),
    };
    let regrip = hop.from != anchor || hop.row != row;
    // A frame in which the caret has not moved and no key was struck has
    // nothing to decide. The grip already says what is lit, and it says it
    // until one of those two things happens.
    if !regrip && direction.is_none() {
        return;
    }

    let flat_graph = state.root_graph().flattened_graph();
    let function_declarations = &state.function_declarations;
    let grading = caret_grading(&state, &pick, &clipping);

    if regrip {
        let is_output = anchor.as_ref().is_some_and(|id| {
            matches!(
                flat_graph.anchors.get(id),
                Some(model::anchor::EAnchor::Output)
            )
        });
        let candidates = anchor
            .as_ref()
            .map(|id| hop_candidates(&state, &grading, id, is_output))
            .unwrap_or_default();
        let leaf = anchor
            .as_ref()
            .and_then(|id| row_leaf(&flat_graph, function_declarations, id, row));
        hop.to = default_hop_target(
            &flat_graph,
            function_declarations,
            leaf.as_ref(),
            &candidates,
        );
        hop.from = anchor;
        hop.row = row;
    }

    let Some(direction) = direction else {
        return;
    };

    // Nothing under the caret to follow: reach for the nearest anchor the key
    // points at. All six directions here, because there is no flow to be along
    // or against — only a graph to get back into.
    let Some((anchor, row)) = here else {
        let Some(delta) = caret_delta(direction, shift) else {
            return;
        };
        let anchors = reachable_anchors(&state, &grading);
        if let Some(target) = step_draft_target(&anchors, pick.selected_pos, delta) {
            land_caret_on(&state, &mut pick, &mut rebuild, &target, 0);
        }
        return;
    };

    let is_output = matches!(
        flat_graph.anchors.get(&anchor),
        Some(model::anchor::EAnchor::Output)
    );
    let leaf = row_leaf(&flat_graph, function_declarations, &anchor, row);

    match direction {
        // Along the wiring. Which of the two a key means depends on which end
        // of a node the caret is at: from an output, going on means crossing
        // an edge and going back means the node's own input; from an input it
        // is the other way round. `Shift` names the Y axis everywhere else and
        // names nothing here, so it is refused rather than ignored.
        'h' | 'l' if !shift => {
            let onward = direction == 'l';
            if onward == is_output {
                // Across the edge that is pointed at.
                let Some(target) = hop.to.clone() else {
                    return;
                };
                let landing = if is_output {
                    admitting_row(
                        &flat_graph,
                        function_declarations,
                        &target,
                        leaf.as_ref().unwrap_or(&infer::EType::Pending),
                    )
                    .unwrap_or(0)
                } else {
                    // Back along the strand: which row of the producer is the
                    // one that lands here.
                    row_landing_on(&flat_graph, function_declarations, &target, &anchor, row)
                };
                land_caret_on(&state, &mut pick, &mut rebuild, &target, landing);
            } else {
                // Through the node, to its anchor at the other end. A call has
                // several inputs and only one output, so only the way in has a
                // choice to make — and it is made by type, the way every other
                // choice under `Alt` is.
                let Some(node_id) = flat_graph.anchor_to_node.get(&anchor) else {
                    return;
                };
                let Some(node) = flat_graph.nodes.get(node_id) else {
                    return;
                };
                let target = if is_output {
                    let inputs = node.input_anchors();
                    leaf.as_ref()
                        .and_then(|leaf| {
                            inputs.iter().find(|(id, _)| {
                                anchor_rows(&flat_graph, function_declarations, id)
                                    .iter()
                                    .any(|(_, offered)| infer::subsumes(offered, leaf))
                            })
                        })
                        .or_else(|| inputs.first())
                        .map(|(id, _)| id.clone())
                } else {
                    node.anchors()
                        .into_iter()
                        .find(|(_, kind)| matches!(kind, model::anchor::EAnchor::Output))
                        .map(|(id, _)| id)
                };
                let Some(target) = target else {
                    return;
                };
                let landing = admitting_row(
                    &flat_graph,
                    function_declarations,
                    &target,
                    leaf.as_ref().unwrap_or(&infer::EType::Pending),
                )
                .unwrap_or(0);
                land_caret_on(&state, &mut pick, &mut rebuild, &target, landing);
            }
        }
        // Across the wiring, at whichever end has something to go across.
        'k' | 'j' => {
            if is_output {
                // Which edge of the several leaving here is pointed at. The
                // caret does not move: what changes is the promise about where
                // it would go, and the strand wearing white says so.
                let candidates = hop_candidates(&state, &grading, &anchor, true);
                if candidates.len() < 2 {
                    return;
                }
                let Some(delta) = caret_delta(direction, shift) else {
                    return;
                };
                let stepped = hop
                    .to
                    .as_ref()
                    .and_then(|id| state.root_graph().anchor_cell(id))
                    .and_then(|cell| step_draft_target(&candidates, cell, delta))
                    .or_else(|| wrap_hop_target(&candidates, hop.to.as_ref(), direction == 'j'));
                if stepped.is_some() {
                    hop.to = stepped;
                }
            } else if !shift {
                // Between the inputs of one call, which stand in a row along
                // +X in the order the function declares its parameters.
                let Some(node_id) = flat_graph.anchor_to_node.get(&anchor) else {
                    return;
                };
                let Some(node) = flat_graph.nodes.get(node_id) else {
                    return;
                };
                let inputs = node.input_anchors();
                let Some(at) = inputs.iter().position(|(id, _)| *id == anchor) else {
                    return;
                };
                let next = if direction == 'j' {
                    at + 1
                } else {
                    at.wrapping_sub(1)
                };
                let Some((target, _)) = inputs.get(next) else {
                    return;
                };
                let landing = admitting_row(
                    &flat_graph,
                    function_declarations,
                    target,
                    leaf.as_ref().unwrap_or(&infer::EType::Pending),
                )
                .unwrap_or(0);
                let target = target.clone();
                land_caret_on(&state, &mut pick, &mut rebuild, &target, landing);
            }
        }
        _ => {}
    }
}

/// Mark the anchor the pointer is on, for `drag_start_system` to open a draft
/// from.
///
/// Read straight off the cell pick, where it used to be a separate search for
/// the nearest anchor within 25 screen pixels. The grey caret is what forced
/// the change: while nothing marked the hovered anchor, a press drafting from
/// an anchor one cell over was a disagreement nobody could see. Now the outline
/// stands on a cell, and a press has to mean that cell or the editor is
/// breaking a promise it just made on screen.
///
/// Exactness costs less reach here than it sounds. An anchor owns whole cells —
/// `anchor_cells_of` answers with a column, one cell per type row — and
/// `MIN_CELL_PIXELS` bounds how small a cell gets in the bound camera. Where a
/// cell really is too small to aim at, the wheel is the way in, and it is a
/// better way than whichever anchor happened to project nearest.
///
/// Two patches go with the old method. The `over_ui` guard is gone because the
/// picker holds that gate now, in one place; and so is the behind-the-camera
/// dot test, which existed only because an orthographic projection still
/// projects a point standing behind the viewer. A ray walk has no such case.
fn anchor_hover_system(
    mut commands: Commands,
    pick: Res<PickState>,
    anchors: Query<(Entity, &EAnchor)>,
    existing_hovers: Query<Entity, With<AnchorHovered>>,
) {
    for e in &existing_hovers {
        commands.entity(e).remove::<AnchorHovered>();
    }

    let Some(PickKind::Anchor(hovered_id)) = pick.active().map(|candidate| &candidate.kind) else {
        return;
    };
    for (entity, anchor) in &anchors {
        if anchor.id() == *hovered_id {
            commands.entity(entity).insert(AnchorHovered);
            return;
        }
    }
}

/// Whether an edge may be offered between these two anchors at all — every
/// refusal the editor has, asked in one place.
///
/// Six questions and they are not interchangeable. The first three are about
/// this pair: an anchor is not its own counterpart, a producer only meets a
/// consumer, and the two ends must belong to two nodes. The last three are about
/// the program's shape and speak of producer → consumer — so the pair is turned
/// into that direction before they are asked. `connection_allowed` is the
/// fourth. Left the other way round, a draft begun at a Tunnel's input and
/// aimed at an Input would read as a connection *out* of a branch and be
/// refused.
///
/// The fifth is the cycle: an edge whose producer already needs its consumer
/// (`ExprGraph::closes_cycle`). `LayoutGraph::plus_edge` refuses it at the door
/// whatever is asked here; it is asked here as well so that it is never
/// *offered* — a refusal the user sees as an anchor that does not light up,
/// rather than as a press that does nothing. `flat` is the root's flattened
/// graph, handed in rather than built here because the pointer asks this of
/// every anchor on screen, every frame, and the flattening is the same for all
/// of them.
///
/// The sixth is the Z order, for the same reason and with the same door behind
/// it: an edge whose consumer does not stand behind its producer
/// (`LayoutGraph::edge_runs_forward`) would draw an evaluation order the
/// program does not have. Not offering it is the whole of the feedback for
/// now — the user moves the consumer back, and the anchor lights up.
///
/// The third is the one that is easy to leave out, because the kinds it catches
/// are the ones that have both an input and an output: a TypeCast, a Match, a
/// FunctionCall. Wiring such a node's output back onto its own input is a cycle
/// of length one — `infer::anchor_type_guarded` meets it as `Pending` and no
/// run ever gets a value out of it — but it is refused for the plainer reason
/// that it is never what was meant. The two anchors of a node are its two ends;
/// they are where a value arrives and where it leaves, not two places to join
/// to each other. A Tunnel is caught by the scope rule anyway, since its input
/// may only be fed from one scope out.
///
/// A pair that is **already joined** is deliberately not refused here. That
/// question belongs to the commit, which is where `anchors_already_connected`
/// says what it is for — whether there is anything to do. Asked here it would
/// take the standing edge out of the candidate list, and then an input opened
/// on the edge it already carries could be stepped away from but never stepped
/// back to. What the picture does about it is `spawn_graph_nodes`'s: the draft
/// stands in for the edge it duplicates rather than being drawn on top of it.
///
/// One function because both hands use it: the pointer asks it of every anchor
/// on screen, the caret of every anchor in the program, and the commit asks it
/// again — a rebuild can sit between the aim and the press.
fn connection_offered(
    root: &layout::LayoutGraph,
    flat: &model::expr_graph::ExprGraph,
    source: &model::anchor::Id,
    source_is_output: bool,
    target: &model::anchor::Id,
    target_is_output: bool,
) -> bool {
    if source == target || target_is_output == source_is_output {
        return false;
    }
    let node_of = |anchor: &model::anchor::Id| root.try_layout_anchor(anchor).map(|a| a.node_id);
    let (Some(source_node), Some(target_node)) = (node_of(source), node_of(target)) else {
        // An anchor no layout holds is an anchor nothing can be drawn to, which
        // `connection_allowed` would answer the same way a step later.
        return false;
    };
    if source_node == target_node {
        return false;
    }
    let (from, to) = if source_is_output {
        (source, target)
    } else {
        (target, source)
    };
    connection_allowed(root, from, to)
        && !flat.closes_cycle(from, to)
        && root.edge_runs_forward(from, to)
}

/// Every anchor a draft from `source` may reach, with the cell each stands on.
///
/// Walked from the model rather than from the spawned entities, because the
/// caret aims at addresses and an address is a fact about the layout, not about
/// what happens to be on screen. What *is* taken from the screen is the bound:
/// a scope the level of detail has closed over draws none of its anchors
/// (`spawn_graph_nodes` skips it whole), and an anchor that is not drawn is not
/// something to aim at — a draft would land on it invisibly.
fn draft_candidates(
    state: &GraphState,
    grading: &lod::Lod,
    source: &model::anchor::Id,
    source_is_output: bool,
) -> Vec<(model::anchor::Id, IVec3)> {
    let root = state.root_graph();
    let flat = root.flattened_graph();
    let mut out: Vec<(model::anchor::Id, IVec3)> = Vec::new();
    for walked in root.walk_all() {
        if grading.hidden(&walked.context) {
            continue;
        }
        let Some(node) = walked
            .layout_graph
            .graph
            .nodes
            .get(&walked.layout_node.node_id)
        else {
            continue;
        };
        for (anchor_id, anchor) in node.anchors() {
            let is_output = matches!(anchor, model::anchor::EAnchor::Output);
            if !connection_offered(root, &flat, source, source_is_output, &anchor_id, is_output) {
                continue;
            }
            let Some(cell) = root.anchor_cell(&anchor_id) else {
                continue;
            };
            out.push((anchor_id, cell));
        }
    }
    // Ordered by address so the nearest-candidate answers below are the same
    // from one frame to the next: `walk_all` reads out of hash maps, and a
    // proposal that reshuffled on a tie would flicker between two anchors
    // while nothing moved.
    out.sort_by(|(a_id, a), (b_id, b)| (a.x, a.y, a.z, a_id).cmp(&(b.x, b.y, b.z, b_id)));
    out
}

/// The grading the scene was last drawn with, so the candidate walk and the
/// spawn pass agree about which scopes exist.
///
/// Both read it from the caret and the clipping flag, and they have to read the
/// same answer — an anchor the walk offers but the pass does not draw would be
/// a target that cannot be seen. The label pass asks the same, for the same
/// reason, so this is the one place a `Lod` is built.
fn caret_grading(state: &GraphState, pick: &PickState, clipping: &lod::Clipping) -> lod::Lod {
    lod::Lod::new(
        graded_caret_path(state, pick),
        clipping.0,
        state.root_graph().arm_matches(),
    )
}

/// The volume the grading measures from: the caret's scope, and inside it the
/// Match whose envelope the caret stands in, if it stands in one.
///
/// A Match is drawn as a volume and counted as a wall (`lod::Lod`), so stepping
/// into its envelope — onto its input band, a pattern, the rows between two
/// arms — is stepping into a volume, and the picture has to say so then and
/// not only one wall later, on entering an arm. The scope path alone could not:
/// the cells of an envelope that no arm holds are the scope's own, so it names
/// the scope around the Match there.
///
/// Only the grading reads this. What the caret *addresses* is still the scope's
/// cell (`GraphState::scope_of_caret`), and so are its grid lines and outline.
fn graded_caret_path(state: &GraphState, pick: &PickState) -> Option<Vec<model::node::Id>> {
    let scope = state.scope_of_caret(pick)?;
    let mut path = scope.path;
    if let Some(match_id) = state
        .root_graph()
        .resolve_context(&path)
        .match_containing(scope.local)
    {
        path.push(match_id);
    }
    Some(path)
}

/// Make the edge the draft stands for. Returns whether the graph changed, so
/// the caller knows whether to flag a rebuild. See `connect_anchors`.
fn commit_draft(state: &mut GraphState, draft: &EdgeDraft) -> bool {
    let Some(target_id) = draft.target_anchor_id.clone() else {
        return false;
    };
    connect_anchors(
        state,
        &draft.source_anchor_id,
        draft.source_is_output,
        target_id,
    )
}

/// Join `source` to `target`, the two ends in either order. Returns whether the
/// graph changed.
///
/// The one door, for the pointer, the caret and the examples alike — and the
/// door is what makes the stored direction true. Edges are always recorded
/// output → input: `edge::EdgeCurve::from_endpoints` derives its tangents from
/// that direction and the renderer stacks the leaves by source and target. The
/// edge table is keyed by the arriving end but cannot check which end that is,
/// both being an `anchor::Id`, so the orientation below is the whole of what
/// keeps it.
///
/// Every condition is asked again here even though nothing is offered that
/// would fail them. A rebuild can land between the aim and the press, and a
/// self-edge collapses the curve into a loop at one anchor — an invariant worth
/// nailing down at the door rather than trusting the way in.
fn connect_anchors(
    state: &mut GraphState,
    source: &model::anchor::Id,
    source_is_output: bool,
    target_id: model::anchor::Id,
) -> bool {
    let Some(target) = state.root_graph().try_layout_anchor(&target_id) else {
        return false;
    };
    let target_is_output = matches!(target.anchor, model::anchor::EAnchor::Output);
    if !connection_offered(
        state.root_graph(),
        &state.root_graph().flattened_graph(),
        source,
        source_is_output,
        &target_id,
        target_is_output,
    ) {
        return false;
    }
    // Turned into the direction edges are stored before anything is asked about
    // it. `connection_offered` above has already refused a pair of two outputs
    // or two inputs, so exactly one of these two is the producer.
    let (from, to) = if source_is_output {
        (source.clone(), target_id)
    } else {
        (target_id, source.clone())
    };
    // Nothing to do, and saying so is the point: an input opened on the edge it
    // already carries proposes that edge back, and confirming it must leave the
    // graph exactly as it was. Dropping the edge and putting the identical one
    // back would re-settle the layout and flicker the whole scene in exchange
    // for nothing.
    if anchors_already_connected(state.root_graph(), &from, &to) {
        return false;
    }
    // Asked again by the door itself, which is the one that holds: the check
    // above only keeps the refusal from being offered.
    let Some(updated) = state.root_graph().plus_edge(from, to) else {
        return false;
    };
    *state.root_graph_mut() = updated;
    // A new edge can grow the target's anchor, which changes its footprint.
    state.resettle();
    true
}

/// Whether the cursor's ray passes through one of the cells the draft began on.
///
/// A slab test in layout space rather than a radius in pixels, because the
/// question is about a cell and a cell is a thing in the world. Everything goes
/// through `render::world_to_layout` for the reason `pick_cells` gives: only
/// that conversion knows `LAYOUT_SCALE` negates Y and Z, and doing the division
/// by hand here would mirror the test against the picture.
fn ray_meets_cells(ray: &bevy::math::Ray3d, cells: &[IVec3]) -> bool {
    cells.iter().any(|cell| ray_meets_cell(ray, *cell))
}

fn ray_meets_cell(ray: &bevy::math::Ray3d, cell: IVec3) -> bool {
    let origin = render::world_to_layout(ray.origin);
    let direction = render::world_to_layout(*ray.direction);
    ray_box_span(
        origin,
        direction,
        cell.as_vec3(),
        cell.as_vec3() + Vec3::ONE,
    )
    .is_some_and(|(near, far)| far >= near.max(0.0))
}

/// How many cells one ray may be walked through before the walk gives up.
///
/// Not a budget — a graph that deep is not a thing — but a backstop. A
/// direction that degenerates under the projection would otherwise step
/// forever, and a hung frame is a worse answer than a short list.
const MAX_WALK_STEPS: usize = 512;

/// Every cell the ray crosses between `t0` and `t1`, front to back, each with
/// the parameter it is entered at. Layout space throughout, where a cell is the
/// unit box standing at its own address.
///
/// Amanatides–Woo, and not a raycast against the meshes, for a reason that is
/// about the feature and not about speed: the cells that matter most here are
/// the ones nothing was drawn in. An empty cell has no triangle to be hit, and
/// it is exactly what the wheel steps through. That the walk is also cheaper —
/// a step per cell crossed rather than a test per object in the scene — is a
/// convenience on top.
fn ray_cell_walk(origin: Vec3, direction: Vec3, t0: f32, t1: f32) -> Vec<(f32, IVec3)> {
    let mut out = Vec::new();
    // Nudged past the face, or the first `floor` lands on whichever side of the
    // boundary the rounding happens to fall.
    let entry = origin + direction * (t0 + 1e-4);
    let mut cell = entry.floor().as_ivec3();

    let mut step = IVec3::ZERO;
    let mut t_max = Vec3::INFINITY;
    let mut t_delta = Vec3::INFINITY;
    for axis in 0..3 {
        let d = direction[axis];
        if d.abs() < 1e-9 {
            continue;
        }
        step[axis] = if d > 0.0 { 1 } else { -1 };
        t_delta[axis] = 1.0 / d.abs();
        // Distance to the face the ray leaves this cell by, on this axis.
        let boundary = if d > 0.0 {
            (cell[axis] + 1) as f32
        } else {
            cell[axis] as f32
        };
        t_max[axis] = (boundary - origin[axis]) / d;
    }

    let mut t = t0.max(0.0);
    for _ in 0..MAX_WALK_STEPS {
        if t > t1 {
            break;
        }
        out.push((t, cell));
        // Advance along whichever axis reaches its next face first.
        let axis = if t_max.x < t_max.y && t_max.x < t_max.z {
            0
        } else if t_max.y < t_max.z {
            1
        } else {
            2
        };
        if !t_max[axis].is_finite() {
            break;
        }
        t = t_max[axis];
        cell[axis] += step[axis];
        t_max[axis] += t_delta[axis];
    }
    out
}

/// Where the ray meets the bounding planes a volume actually draws, as the cell
/// each tile addresses.
///
/// Analytic, and not read off the face the walk enters a cell by. The two agree
/// where the ray *enters* a cell through the surface, and part where it leaves
/// through one — looking down on a floor from above, the ray crosses it on its
/// way out of the last row, which the walk has long since entered from
/// somewhere else. Asking the plane directly has no such case, and the planes
/// are drawn double-sided (`cull_mode = None`), so meeting one from either
/// side is a hit either way.
///
/// The four formulas mirror `spawn_volume_surfaces` exactly: each plane is a
/// face of a boundary cell, and the cell it addresses is the one standing on
/// it.
fn ray_surface_hits(origin: Vec3, direction: Vec3, volume: &PickVolume) -> Vec<IVec3> {
    let mut out = Vec::new();
    // The volume spans [min, max+1] as a solid; a tile's two free coordinates
    // have to land inside that.
    let lo = volume.min.as_vec3();
    let hi = volume.max.as_vec3() + Vec3::ONE;
    // A hit exactly on the far edge floors to one past the last cell.
    let clamp_cell = |v: f32, min: i32, max: i32| (v.floor() as i32).clamp(min, max);

    // (axis the plane is pinned on, its coordinate, the cell coordinate on that
    // axis) — floor, back wall, near Z face, far Z face.
    let planes = [
        (1usize, (volume.max.y + 1) as f32, volume.max.y),
        (0usize, volume.min.x as f32, volume.min.x),
        (2usize, volume.min.z as f32, volume.min.z),
        (2usize, (volume.max.z + 1) as f32, volume.max.z),
    ];
    for (axis, plane, pinned) in planes {
        let d = direction[axis];
        if d.abs() < 1e-6 {
            continue;
        }
        let t = (plane - origin[axis]) / d;
        if t <= 0.0 {
            continue;
        }
        let hit = origin + direction * t;
        let mut cell = IVec3::ZERO;
        cell[axis] = pinned;
        let mut inside = true;
        for other in 0..3 {
            if other == axis {
                continue;
            }
            if hit[other] < lo[other] || hit[other] > hi[other] {
                inside = false;
                break;
            }
            cell[other] = clamp_cell(hit[other], volume.min[other], volume.max[other]);
        }
        if inside {
            out.push(cell);
        }
    }
    out
}

/// The span of ray parameters over which the ray is inside the box, in layout
/// space. `None` where it never is.
///
/// Both ends may come back negative. Clamping to the half-line in front of the
/// origin is left to the caller because the two callers want different things:
/// a draft asks whether a cell is on the ray at all, and the walk asks where to
/// start stepping.
fn ray_box_span(origin: Vec3, direction: Vec3, min: Vec3, max: Vec3) -> Option<(f32, f32)> {
    let mut near = f32::NEG_INFINITY;
    let mut far = f32::INFINITY;
    for axis in 0..3 {
        let o = origin[axis];
        let d = direction[axis];
        if d.abs() < 1e-6 {
            // Parallel to this pair of faces: either always between them or
            // never, and no `t` to be had either way.
            if o < min[axis] || o > max[axis] {
                return None;
            }
            continue;
        }
        let t0 = (min[axis] - o) / d;
        let t1 = (max[axis] - o) / d;
        near = near.max(t0.min(t1));
        far = far.min(t0.max(t1));
    }
    if far < near {
        return None;
    }
    Some((near, far))
}

/// A press on an anchor opens a draft there.
///
/// It overrules a draft the caret was aiming, and takes the editor out of
/// INSERT with it. Pointing at something is a statement about where the work
/// is, and two drafts at once would be two answers to one question — the same
/// reason `sync_prompt_seed` unmakes a node the caret walked away from.
///
/// No `PendingNode` can be caught up in that: a cell that opens a draft is an
/// anchor of a node that already stands, and an unfinished node keeps the caret
/// on the property cell it owes, never on an anchor.
///
/// A modal is guarded against as well as a run. `anchor_hover_system` only
/// knows about `Button`s, and a modal's backdrop is not one — without this an
/// anchor projecting behind an open dialog would start a drag through it.
fn drag_start_system(
    mouse: Res<ButtonInput<MouseButton>>,
    hovered: Query<&EAnchor, With<AnchorHovered>>,
    mut draft: ResMut<DraftState>,
    mut mode: ResMut<EditorMode>,
    mut rebuild: ResMut<NeedsRebuild>,
    state: Res<GraphState>,
    eval: Res<EvalState>,
    orbit: Res<camera::OrbitCamera>,
) {
    if is_evaluating(&eval) || modal_is_open(&eval) || exploring(&orbit) {
        return;
    }
    if !mouse.just_pressed(MouseButton::Left) {
        return;
    }
    let Ok(anchor) = hovered.single() else {
        return;
    };
    let anchor_id = anchor.id();
    // No cells, no draft. Every anchor the layout knows has them — including a
    // Tunnel's input, which is given the address it is drawn at — so this is
    // the anchor of a node that is not laid out at all, and nothing can be
    // aimed from there.
    let Some(source_cells) = state.root_graph().anchor_cells_of(&anchor_id) else {
        return;
    };
    if *mode != EditorMode::Normal {
        *mode = EditorMode::Normal;
    }
    draft.active = Some(EdgeDraft {
        source_anchor_id: anchor_id,
        source_is_output: matches!(anchor, EAnchor::Output { .. }),
        source_cells,
        target_anchor_id: None,
        aim: DraftAim::Pointer,
    });
    rebuild.0 = true;
}

/// Aim the pointer's draft: at every moment it stands on the nearest anchor it
/// could reach, and nothing hangs off the cursor.
///
/// Nearest *on screen*, because the pointer is a thing on the screen — the
/// cursor names a direction into the scene and not a depth, so a distance in
/// the world would have the draft jumping to whatever happened to lie along the
/// ray. Without a radius, for the same reason the line no longer follows the
/// cursor: the draft is always proposing something, and the one case where it
/// proposes nothing is that there is nothing to propose.
fn drag_update_system(
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
    camera_q: Query<(&Camera, &GlobalTransform)>,
    anchors: Query<(&EAnchor, &GlobalTransform)>,
    mut draft: ResMut<DraftState>,
    mut rebuild: ResMut<NeedsRebuild>,
    eval: Res<EvalState>,
    orbit: Res<camera::OrbitCamera>,
    state: Res<GraphState>,
    pick: Res<PickState>,
    clipping: Res<lod::Clipping>,
) {
    if is_evaluating(&eval) || exploring(&orbit) {
        return;
    }
    let Some(ref mut info) = draft.active else {
        return;
    };
    if !matches!(info.aim, DraftAim::Pointer) {
        return;
    }

    let Ok(window) = windows.single() else {
        return;
    };
    let Some(cursor) = window.cursor_position() else {
        return;
    };
    let Ok((camera, cam_tf)) = camera_q.single() else {
        return;
    };
    let Ok(ray) = camera.viewport_to_world(cam_tf, cursor) else {
        return;
    };

    // Nothing is proposed while the cursor is still over the anchor the draft
    // began on. That is one rule doing two jobs: snapping starts when the
    // pointer leaves the cell, and a release back inside it aims at nothing and
    // therefore makes nothing. Asked fresh each frame rather than latched, so
    // coming back is as much a way out as never having left.
    if ray_meets_cells(&ray, &info.source_cells) {
        if info.target_anchor_id.take().is_some() {
            rebuild.0 = true;
        }
        return;
    }

    let grading = caret_grading(&state, &pick, &clipping);
    let offered: std::collections::HashSet<model::anchor::Id> = draft_candidates(
        &state,
        &grading,
        &info.source_anchor_id,
        info.source_is_output,
    )
    .into_iter()
    .map(|(id, _)| id)
    .collect();

    let mut closest: Option<(model::anchor::Id, f32)> = None;
    for (anchor, global_tf) in &anchors {
        let anchor_id = anchor.id();
        if !offered.contains(&anchor_id) {
            continue;
        }
        // Same reason as in `update_world_labels`: under the orthographic
        // projection a point behind the camera still projects, so it would
        // otherwise become a target.
        if cam_tf
            .forward()
            .dot(global_tf.translation() - cam_tf.translation())
            <= 0.0
        {
            continue;
        }
        let Ok(screen_pos) = camera.world_to_viewport(cam_tf, global_tf.translation()) else {
            continue;
        };
        let distance = cursor.distance(screen_pos);
        if closest.as_ref().map_or(true, |(_, best)| distance < *best) {
            closest = Some((anchor_id, distance));
        }
    }

    let target = closest.map(|(id, _)| id);
    // Only a change is a rebuild. The cursor moves every frame and the anchor
    // it is nearest to does not, and redrawing the scene for a proposal that
    // has not moved would cost the frame the draft was meant to make legible.
    if target != info.target_anchor_id {
        info.target_anchor_id = target;
        rebuild.0 = true;
    }
}

/// True if this edge already stands.
///
/// Not what keeps a pair from being doubled — the edge table holds one source
/// per input, so a second edge onto one is not a thing that can exist. What
/// this answers is whether there is anything *to do*: re-drafting a connection
/// that already stands would drop it and put the identical one back, and a
/// rebuild for that is a flicker in exchange for nothing.
///
/// Takes the pair already turned into the direction edges are stored, so one
/// lookup settles it. The caller has that direction to hand — `commit_draft`
/// works it out from `source_is_output` — and asking the other way round would
/// be asking after an edge that cannot have been recorded.
fn anchors_already_connected(
    layout_graph: &layout::LayoutGraph,
    from: &model::anchor::Id,
    to: &model::anchor::Id,
) -> bool {
    layout_graph.graph.incoming_edge.get(to) == Some(from)
}

/// Whether an edge may join these two anchors at all.
///
/// A value enters a sub-graph through a Tunnel or it does not enter. Within
/// one scope everything is as it was — that is the ordinary case and this says
/// nothing about it — but the moment the two ends sit in different scopes,
/// exactly one shape is admitted: an output of the immediately enclosing graph
/// reaching the **input** of a Tunnel one level in.
///
/// Everything else that crosses a boundary is refused, and the refusals are
/// the point rather than a side effect:
///
/// - onto an ordinary node of a branch, which is the hole this closes: a value
///   could be wired straight onto whatever wanted it, and nothing in the
///   branch recorded that it came from outside.
/// - out of a branch into the enclosing graph. A branch's result leaves
///   through its `Output` and the owning Match's output; an edge doing it too
///   would be a second way out that no arm accounts for.
/// - from inside a branch into that branch's own Tunnel — a value entering
///   from where it already is.
/// - past a level. A Tunnel is reachable from its parent, not from its
///   grandparent: a value that skipped a scope would cross that scope's
///   volume without appearing anywhere in it.
fn connection_allowed(
    root: &layout::LayoutGraph,
    source: &model::anchor::Id,
    target: &model::anchor::Id,
) -> bool {
    let scope_of = |anchor: &model::anchor::Id| {
        let la = root.try_layout_anchor(anchor)?;
        let path = root.context_of_node(&la.node_id)?;
        Some((path, la.node_id))
    };
    let (Some((source_path, _)), Some((target_path, target_node_id))) =
        (scope_of(source), scope_of(target))
    else {
        return false;
    };

    // Asked of the target first, because it is the target that decides which
    // of the two rules applies. A Tunnel's *input* is the only anchor in the
    // program with its own — its output faces the branch like any other
    // producer and is wired to from inside, as normal.
    let target_is_tunnel_input = matches!(
        root.find_node_graph(&target_node_id)
            .and_then(|g| g.graph.nodes.get(&target_node_id)),
        Some(model::node::ENode::Tunnel { input_anchor, .. }) if input_anchor == target
    );

    if target_is_tunnel_input {
        // Fed from exactly one scope out, and from nowhere else — not from
        // further out, which would skip a scope, and not from the branch it
        // opens into, which would be a value entering from where it already
        // is. Note this is the *only* way in, so the same-scope case below
        // must not be allowed to answer for it first.
        return target_path.len() == source_path.len() + 1
            && target_path[..source_path.len()] == source_path[..];
    }

    // Everything else stays where it is. This is the ordinary case and the
    // whole of the old behaviour; what has changed is that it is now the
    // *only* other case.
    source_path == target_path
}

/// End the pointer's draft: the release makes the edge, and the right button
/// takes the draft away.
///
/// A release inside the cell the draft began on makes nothing, and needs no
/// test of its own to make nothing. Nothing is aimed at while the cursor is
/// there — `drag_update_system` sees to that — so the draft simply has no
/// target to commit. One rule, stated once, doing both jobs.
fn drag_end_system(
    mouse: Res<ButtonInput<MouseButton>>,
    mut draft: ResMut<DraftState>,
    mut rebuild: ResMut<NeedsRebuild>,
    mut state: ResMut<GraphState>,
    eval: Res<EvalState>,
    orbit: Res<camera::OrbitCamera>,
) {
    if is_evaluating(&eval) || exploring(&orbit) {
        if draft.active.take().is_some() {
            rebuild.0 = true;
        }
        return;
    }
    if !draft.pointer_active() {
        return;
    }
    if mouse.just_pressed(MouseButton::Right) {
        draft.active = None;
        rebuild.0 = true;
        return;
    }
    if !mouse.just_released(MouseButton::Left) {
        return;
    }
    let Some(info) = draft.active.take() else {
        return;
    };
    // The draft is gone either way, so the scene has to be drawn without it.
    // A draft aimed at nothing — which is what letting go on the anchor it
    // began at means — simply takes nothing with it.
    rebuild.0 = true;
    commit_draft(&mut state, &info);
}

// ── App entry ───────────────────────────────────────────────

fn main() {
    App::new()
        .add_plugins((
            DefaultPlugins.set(WindowPlugin {
                primary_window: Some(Window {
                    title: "SemGrid Prototype".into(),
                    canvas: Some("#bevy-canvas".into()),
                    fit_canvas_to_parent: true,
                    prevent_default_event_handling: true,
                    present_mode: bevy::window::PresentMode::AutoVsync,
                    ..default()
                }),
                ..default()
            }),
            camera::OrbitCameraPlugin,
            FrameTimeDiagnosticsPlugin::default(),
        ))
        .add_plugins(grid::GridPlugin)
        .add_plugins(guide::GuidePlugin)
        .add_plugins(edge::EdgePlugin)
        .add_plugins(depth_cue::DepthCuePlugin)
        .init_resource::<GraphState>()
        .init_resource::<NeedsRebuild>()
        .init_resource::<PickState>()
        .init_resource::<PickIndex>()
        .init_resource::<PersistentAssets>()
        .init_resource::<DraftState>()
        .init_resource::<EdgeHop>()
        .init_resource::<EvalState>()
        .init_resource::<EditorMode>()
        .init_resource::<InsertPrompt>()
        .init_resource::<PendingNode>()
        .init_resource::<ScreenshotMode>()
        .init_resource::<lod::Clipping>()
        .init_resource::<guide::Guides>()
        .init_resource::<InputCaptions>()
        .init_resource::<Diagnostics>()
        .init_resource::<DiagnosticsOpen>()
        .init_resource::<DiagnosticsAlarm>()
        .init_resource::<Notices>()
        .init_resource::<MenuOpen>()
        .init_resource::<WhichKeyOpen>()
        .add_systems(
            Startup,
            (
                load_ui_font,
                setup_scene,
                // Both fill `PersistentAssets`, and both stand before the
                // first spawn pass so it is filled in before anything can wipe
                // the registries.
                spawn_hover_caret,
                spawn_guides,
                spawn_graph_nodes,
                spawn_ui,
                spawn_view_bar,
                spawn_editor_column,
                spawn_run_panel,
                spawn_fps_display,
                spawn_hover_address,
                spawn_mode_display,
                spawn_which_key,
                // Last: it reads the window's physical size, and the camera
                // above is what puts the OIT settings there to be read.
                log_oit_budget,
            )
                .chain(),
        )
        .add_systems(
            Update,
            (
                (
                    (
                        // First, because the mode it ends is the reason the
                        // caret is missing: leaving has to be seen before
                        // `rebuild_scene` at the end of this chain, or the
                        // caret comes back a frame late.
                        end_screenshot_mode,
                        handle_mode_toggle,
                        handle_insert_prompt_click,
                        handle_new_button,
                        handle_examples_button,
                        sync_chrome_buttons,
                        // With the other click handlers, not with the modal
                        // ones: they rewrite the graph, and this is the chain
                        // that ends in `rebuild_scene`, so the fresh graph is
                        // on screen in the frame it was asked for.
                        handle_confirm_new_button,
                        handle_example_option,
                        sync_editor_chrome,
                        pick_cells,
                        // Both read what `pick_cells` has just decided, and
                        // both have to be *in* the chain to do it. A plain
                        // tuple carries no ordering, so out here they were free
                        // to run first and answer with last frame's pick. That
                        // went unnoticed while the answer was an emissive
                        // boost; a caret outline one frame behind the mouse is
                        // a lag anyone can see.
                        update_hover_caret,
                        update_guides,
                        update_hover_address,
                        update_cursor,
                    )
                        .chain()
                        // A click resolves before the keys of the same frame.
                        // `handle_mode_toggle` sets the mode and `pick_cells`
                        // moves the caret, and the keyboard chain projects both
                        // onto the prompt's text at its end — ambiguous, that
                        // projection could run on the state the click was about
                        // to change.
                        .before(handle_editor_keys),
                    highlight_selected,
                    update_grid_material,
                    // Mode and caret before keys before the projection of the
                    // two back onto the prompt's text. The last link has to be
                    // last: it re-seeds the prompt when the addressed property
                    // changes, and running it before the keys would wipe what
                    // was typed in the same frame the caret was moved.
                    // `handle_eval_keys` right behind the editor's keys: the
                    // two read one batch on two cursors, and the editor's
                    // stops at a key that changes the mode, which only holds
                    // if the run's half reads the batch after it. Then the
                    // INSERT a run was started from is left, before the seed
                    // projects the mode onto the prompt.
                    (
                        handle_editor_keys,
                        handle_eval_keys,
                        yield_insert_to_run,
                        text_input_focus,
                        text_input_keyboard,
                        handle_modal_keys,
                        sync_prompt_seed,
                    )
                        .chain(),
                    // Before the grid's own six keys, and the reason those
                    // six stand down while `Alt` is held: one key, one move.
                    handle_edge_hop_keys,
                    disarm_shove,
                    handle_arrow_keys,
                    trigger_camera_focus_on_selection_change,
                ),
                (
                    anchor_hover_system,
                    drag_start_system,
                    drag_update_system,
                    drag_end_system,
                    // Between the press and the teardown, so a step is
                    // redrawn in the frame it moved in rather than the one
                    // after. `apply_run_to_end` ends the chain that every way
                    // into and out of `Running` goes through, which is why
                    // naming it alone is enough.
                    sync_eval_rebuild.after(apply_run_to_end),
                    clear_scene,
                    ApplyDeferred,
                    rebuild_scene,
                )
                    .chain(),
            )
                .chain(),
        )
        .add_systems(
            Update,
            (
                update_world_labels,
                update_fps_display,
                update_address_lines,
                // Unordered on purpose. `Interaction` is written in
                // `PreUpdate`, so whatever this paints was decided before any
                // of the syncs around it ran, and a control respawned during
                // `Update` takes its colour the next time the focus pass sees
                // it — one frame, and the same one a click already costs.
                paint_hover,
                sync_mode_toggles,
                blink_caret,
                // Unordered for the caret's reason: a resource and the wall
                // clock decide it, and a refusal set this frame lights next.
                paint_diagnostics_alarm,
                // Unordered for the same reason: what it shows is a resource
                // and the wall clock, and a notice pushed this frame shows next.
                sync_notices,
                // On the same clock as the caret's own blink, and unordered
                // beside it for the same reason `paint_hover` is: what it
                // paints is decided by a resource and by the wall clock, not
                // by anything else in this set.
                paint_edge_hop,
                // Unordered against the key systems on purpose: the bar only
                // reads, and reading a frame late costs a frame of a readout —
                // the same trade `paint_hover` above makes for itself. Ordering
                // it against `handle_editor_keys` would tie it to a chain it
                // shares nothing else with.
                // Chained: the click may fold the panel, and the sync that
                // draws it has to see the fold in the same frame it was asked
                // for — the same argument the diagnostics pair below makes.
                (handle_which_key_click, sync_which_key).chain(),
                // Unordered for `paint_hover`'s reason: each reads a resource
                // and writes a look, and a frame late is a frame of a look.
                sync_which_key_frame,
                sync_example_lit,
                // Chained: the click may fold the list, and the sync that draws
                // it has to see the fold in the same frame it was asked for.
                (
                    recompute_diagnostics,
                    handle_diagnostics_click,
                    sync_diagnostics_ui,
                )
                    .chain(),
            ),
        )
        .add_systems(
            Update,
            (
                handle_evaluate_button,
                // Chained: the click folds or unfolds the list, and the sync
                // that draws it has to see the fold in the same frame.
                (handle_view_menu_click, sync_view_menu).chain(),
                (handle_camera_menu_click, sync_camera_menu).chain(),
                // Chained for the same reason: a handler runs before the sync
                // that reads what it wrote.
                (handle_clipping_checkbox, sync_clipping_checkbox).chain(),
                (handle_guides_checkbox, sync_guides_checkbox).chain(),
                (handle_input_captions_checkbox, sync_input_captions_checkbox).chain(),
                (handle_depth_cue_checkbox, sync_depth_cue_checkbox).chain(),
                handle_modal_ok_button,
                handle_modal_cancel_button,
                handle_modal_evaluate_button,
                handle_eval_step_buttons,
                handle_full_run_button,
                apply_run_to_end,
                sync_modal_ui,
                sync_player_controls,
                update_step_button_visuals,
                sync_value_labels,
            )
                .chain(),
        )
        .add_systems(
            Update,
            sync_editor_panel
                // The panel draws what was typed this frame, so it has to run
                // after the keys landed and after the seed that follows them —
                // otherwise the prompt shows the previous frame's text every
                // other frame.
                .after(sync_prompt_seed),
        )
        .run();
}
