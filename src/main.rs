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
    /// Root LayoutGraph with exactly one Root node; the user-visible scene lives in
    /// `sub_layouts[root_id]` (see `root_graph()`).
    layout_graph: layout::LayoutGraph,
    root_id: model::node::Id,
    /// Shared across the whole LayoutGraph tree so node and anchor ids stay globally unique.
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

    /// Recompute every node's cell shape from types and wiring, then re-settle the layout.
    /// Anchor heights depend on edges, so connecting and deleting must come through here too.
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

    /// Settle after an edit that asked for room: the volume may grow, and the flow is kept.
    fn resettle(&mut self) {
        self.settle(layout::Widening::Allowed, true);
        self.layout_graph = self.layout_graph.claiming_extent();
    }

    /// Settle a shove that may neither widen the volume nor add backward edges (unless
    /// `force`d, which keeps the flow instead); otherwise restores `before` and returns why.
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
        // Give the initial Output a real shape so the first grid and caret resolve.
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
    pub target_anchor_id: model::anchor::Id,
}

/// One strand of an edge: the run of a single type from a source row to the target
/// row that accepts it.
#[derive(Component)]
pub struct EdgeStrand {
    pub source_row: usize,
    /// `None` for a strand no target row accepts.
    pub target_row: Option<usize>,
    /// The colour drawn when nothing is reaching for it; restored after a hop highlight.
    pub color: LinearRgba,
}

/// Root of the edge the editor is proposing, not yet part of the graph.
#[derive(Component)]
pub struct DraftEdge;

/// What is aiming a draft edge.
#[derive(Clone, Copy)]
pub enum DraftAim {
    /// The pointer aims it, by snapping to the nearest candidate on screen.
    Pointer,
    /// The caret aims it by stepping between candidates; `caret_before` is restored on cancel.
    Caret { caret_before: IVec3 },
}

/// An edge being drawn but not yet made.
/// Holds no `Entity` or world position: both go stale on every scene rebuild.
pub struct EdgeDraft {
    pub source_anchor_id: model::anchor::Id,
    /// `true` if the draft began at an output anchor.
    pub source_is_output: bool,
    /// Every cell the source anchor stands on; releasing inside them cancels.
    pub source_cells: Vec<IVec3>,
    pub target_anchor_id: Option<model::anchor::Id>,
    pub aim: DraftAim,
}

#[derive(Resource, Default)]
pub struct DraftState {
    pub active: Option<EdgeDraft>,
}

impl DraftState {
    pub fn pointer_active(&self) -> bool {
        matches!(
            self.active,
            Some(EdgeDraft {
                aim: DraftAim::Pointer,
                ..
            })
        )
    }

    pub fn caret_before(&self) -> Option<IVec3> {
        match self.active.as_ref()?.aim {
            DraftAim::Caret { caret_before } => Some(caret_before),
            DraftAim::Pointer => None,
        }
    }

    /// The edge in stored (output → input) direction; `None` while aimed at nothing.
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

/// The existing edge the caret is reaching along while `Alt` is held; never touches the graph.
#[derive(Resource, Default)]
struct EdgeHop {
    /// The anchor the caret stands on — where the reach begins.
    from: Option<model::anchor::Id>,
    /// Row of `from` the caret stands on; fixes the type the reach follows.
    row: usize,
    /// The far end of the edge currently picked; `None` where `from` has no edge.
    to: Option<model::anchor::Id>,
}

impl EdgeHop {
    fn held(&self) -> Option<(&model::anchor::Id, &model::anchor::Id)> {
        Some((self.from.as_ref()?, self.to.as_ref()?))
    }

    /// Let go. Spelled out so a field added later is a compile error here.
    fn release(&mut self) {
        *self = Self {
            from: None,
            row: 0,
            to: None,
        };
    }
}

/// Marker for graph node mesh entities.
#[derive(Component)]
struct NodeEntity {
    node_id: model::node::Id,
}

/// Marker for the grid surfaces (floor, back wall, two Z faces) of one scope's volume.
#[derive(Component, Clone)]
struct ScopeGridEntity {
    /// Owner path from the root graph; empty = root, each element names a Pattern.
    context: Vec<model::node::Id>,
}

#[derive(Resource, Default)]
struct NeedsRebuild(bool);

/// Editor mode, vim style. The resource never holds `Evaluate`: that is derived from
/// `EvalPhase::Running` by `mode_now`.
#[derive(Resource, Default, Clone, Copy, PartialEq, Eq)]
enum EditorMode {
    #[default]
    Normal,
    Insert,
    Evaluate,
}

/// EVALUATE while a run is on screen, the stored editing mode otherwise.
fn mode_now(mode: EditorMode, eval: &EvalState) -> EditorMode {
    if matches!(eval.phase, EvalPhase::Running { .. }) {
        EditorMode::Evaluate
    } else {
        mode
    }
}

/// Screenshot mode: everything the editor draws about itself is hidden; any input ends it.
#[derive(Resource, Default)]
struct ScreenshotMode {
    /// `None` while off; otherwise when it was entered (for the input grace period).
    entered_at: Option<f32>,
}

impl ScreenshotMode {
    fn active(&self) -> bool {
        self.entered_at.is_some()
    }

    fn listening(&self, now: f32) -> bool {
        self.entered_at
            .is_some_and(|entered| now - entered >= SCREENSHOT_GRACE_SECONDS)
    }
}

/// How long screenshot mode ignores input after being entered.
const SCREENSHOT_GRACE_SECONDS: f32 = 0.5;

/// What has been typed in INSERT so far, and which suggestion it stands on.
/// Not a `TextInput`: a focused field would capture `Space`, `Return` and `Escape`.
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

    /// Replace the text and put the cursor at its end; the caller sets `selected`.
    fn set_text(&mut self, text: String) {
        self.cursor = text.len();
        self.text = text;
    }

    fn insert_str(&mut self, s: &str) {
        self.text.insert_str(self.cursor, s);
        self.cursor += s.len();
    }

    /// Byte offset of the previous (next) character boundary; `None` at the respective end.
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

/// The node kinds a user action can create.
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

/// The kinds that name themselves, in list order; function calls and constants are
/// listed separately.
const NODE_KINDS: [(AddKind, &str); 5] = [
    (AddKind::Input, "Input"),
    (AddKind::Match, "Match"),
    (AddKind::Pattern, "Pattern"),
    (AddKind::TypeCast, "TypeCast"),
    (AddKind::Tunnel, "Tunnel"),
];

/// The three values written as a word rather than as a literal shape.
const LITERAL_KEYWORDS: [(&str, TypeChoice, Option<&str>); 3] = [
    ("true", TypeChoice::Bool, Some("true")),
    ("false", TypeChoice::Bool, Some("false")),
    (model::r#type::NONE_LITERAL, TypeChoice::None, None),
];

/// What committing a prompt row does; the target node always comes from the caret.
#[derive(Clone, PartialEq, Eq)]
enum PromptAction {
    Create(AddKind),
    SetName(String),
    /// A type and, for a literal, its text (Input type, Constant value, TypeCast target,
    /// Pattern arm).
    SetType(TypeChoice, Option<String>),
}

/// A node built by the prompt whose one mandatory property is still unanswered;
/// Escape removes it.
#[derive(Clone, PartialEq, Eq)]
struct PendingEdit {
    /// Removed whole on Escape. For a Match this is its Pattern; removing it takes the Match too.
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

/// One row of the INSERT prompt. Owns its strings so the picked row can be applied
/// with `&mut GraphState`.
#[derive(Clone, PartialEq, Eq)]
struct Suggestion {
    action: PromptAction,
    /// Typed to reach the row, and shown in its left column.
    label: String,
    /// The parameter types, empty for a kind that takes none.
    detail: String,
    allowed: bool,
}

/// Marker for any spawned scene entity (despawned on rebuild).
#[derive(Component)]
struct SceneEntity;

/// Asset ids `clear_scene` must not remove; the rebuild otherwise wipes all meshes
/// and materials.
#[derive(Resource, Default)]
struct PersistentAssets {
    meshes: std::collections::HashSet<AssetId<Mesh>>,
    materials: std::collections::HashSet<AssetId<StandardMaterial>>,
}

/// The outline on the cell the pointer hovers; spawned once and moved, not rebuilt.
#[derive(Component)]
struct HoverCaret;

// Buttons
/// Asks for a fresh graph; opens the confirmation, not the reset.
#[derive(Component)]
struct NewButton;

/// Opens the list of examples.
#[derive(Component)]
struct ExamplesButton;

/// A row of the Examples list, by its index into `example::CATALOGUE`.
#[derive(Component)]
struct ExampleOption(usize);

/// A clickable suggestion row.
#[derive(Component)]
struct InsertPromptOption(PromptAction);

/// Marker for UI the editor draws about itself; hidden under modals and in screenshot mode.
/// Goes on a group's container; a widget that manages its own `display` must not wear it.
#[derive(Component)]
struct EditorChrome;

/// The caret's global grid address and the pointer's hover state.
#[derive(Resource)]
struct PickState {
    /// Never negative and never outside the graph volume.
    selected_pos: IVec3,
    /// Every cell the pointer's ray crosses inside a drawn volume, front to back, empties included.
    candidates: Vec<PickCandidate>,
    /// The frontmost candidate with something drawn on it; `None` if the ray hits only empty cells.
    default_index: Option<usize>,
    /// How far the wheel has stepped back from the default; reset by any cursor movement.
    wheel_offset: i32,
    /// Cursor position at the last left press; a release within `CLICK_MOVE_THRESHOLD`
    /// counts as a click, further movement as a drag.
    press_cursor: Option<Vec2>,
    /// The last left press landed on a UI `Button`, so the release must not move the selection.
    press_over_ui: bool,
    /// A shove refused for the Z order alone, waiting for the same key once more to force it.
    armed_shove: Option<ArmedShove>,
}

/// A shove refused only because it would have turned an edge backwards in Z, and the
/// one key that forces it. Any other key lets go of it.
#[derive(Clone, PartialEq, Eq)]
struct ArmedShove {
    node_id: model::node::Id,
    delta: IVec3,
}

/// Why `GraphState::resettle_bounded` put a shove back.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Refusal {
    /// It needed room the volume does not have; no press gets past this.
    Blocked(layout::Blocked),
    /// It would have turned an edge backwards in Z; a forced shove pushes the consumers back.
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
    /// Forget what the pointer was on, including the wheel's step.
    fn forget_candidates(&mut self) {
        self.candidates.clear();
        self.default_index = None;
        self.wheel_offset = 0;
    }

    /// Keep the wheel's step inside the candidate list, so overshooting costs no dead steps.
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
            // With no default, 0 means pointing at nothing and 1..=len step in from the front.
            None => self.wheel_offset.clamp(0, last + 1),
        };
    }

    /// The candidate the pointer is on: the default, stepped by the wheel (clamped, never wrapped).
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

/// What the pointer finds standing on a cell. `Empty` is not a hit, but the wheel reaches it.
#[derive(Clone, PartialEq)]
enum PickKind {
    Node(model::node::Id),
    Anchor(model::anchor::Id),
    /// A cell addressed by a bounding-plane tile that was drawn.
    Surface,
    Empty,
}

impl PickKind {
    /// Whether something was drawn here; the default hover lands on the frontmost of these.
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
/// Built only in `spawn_graph_nodes`, so "drawn" and "addressable" cannot drift apart.
#[derive(Resource, Default)]
struct PickIndex {
    /// Anchors are written after nodes, so an anchor cell reads as the anchor.
    occupants: std::collections::HashMap<IVec3, PickKind>,
    /// One per volume whose four surfaces were built.
    volumes: Vec<PickVolume>,
    /// Volumes graded to nothing or to a closed box; their cells must not read as the
    /// parent's empty cells.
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

    /// The innermost (smallest) drawn volume holding `cell`.
    fn volume_at(&self, cell: IVec3) -> Option<&PickVolume> {
        self.volumes
            .iter()
            .filter(|volume| volume.contains(cell))
            .min_by_key(|volume| {
                let span = volume.max - volume.min + IVec3::ONE;
                (span.x as i64) * (span.y as i64) * (span.z as i64)
            })
    }

    fn is_drawn(&self, cell: IVec3) -> bool {
        self.volumes.iter().any(|v| v.contains(cell))
    }

    /// True where `cell` is inside something opaque or absent; suppresses tiles and occupants.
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

/// The scope a walked node stands in, relative to the root graph (`walk_all` contexts
/// carry the root id in front; this strips it).
fn scope_of_walk<'a>(state: &GraphState, context: &'a [model::node::Id]) -> &'a [model::node::Id] {
    match context.split_first() {
        Some((first, rest)) if *first == state.root_id => rest,
        _ => &[],
    }
}

impl GraphState {
    /// `None` when the caret sits outside every scope volume.
    fn scope_of_caret(&self, pick: &PickState) -> Option<CaretScope> {
        self.root_graph()
            .scope_at(pick.selected_pos)
            .map(|(path, local)| CaretScope { path, local })
    }

    fn caret_graph(&self, pick: &PickState) -> Option<(&layout::LayoutGraph, IVec3)> {
        let scope = self.scope_of_caret(pick)?;
        Some((self.root_graph().resolve_context(&scope.path), scope.local))
    }
}

/// The node the caret addresses and which of its cells; whether that cell names
/// anything is `insert_target`'s question.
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

/// Which property of a node one of its cells stands for; none for a cell that names nothing.
#[derive(Clone, PartialEq, Eq)]
enum EditTarget {
    InputName,
    /// Declared on the Input's first cell, in front of the name.
    InputType,
    /// A Constant's body cell; the type is whatever the literal spells.
    ConstantValue,
    /// The cell between a TypeCast's two anchors: a base type or a literal to produce.
    CastType,
    /// The type a Pattern's arm matches, on the Pattern's one cell.
    PatternType,
    /// The type a Tunnel lets through, on the cell between its two anchors.
    TunnelType,
    // No FunctionCall: changing the function would change its arity, so its body cells
    // name nothing; delete and rebuild instead.
}

/// What INSERT mode does at the caret, depending on the addressed cell.
#[derive(Clone, PartialEq, Eq)]
enum InsertTarget {
    /// Build something: the prompt offers node kinds, functions and literals.
    Create,
    /// The caret stands on an anchor; the one thing to do there is draw an edge from it.
    Connect(model::anchor::Id),
    /// Change something that already stands there.
    Edit(model::node::Id, EditTarget),
}

/// Which property one cell of a node stands for. Never an anchor: anchors are where
/// edges begin.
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
        // A FunctionCall's body cells name nothing.
        _ => None,
    }
}

/// Which anchor an anchor cell belongs to; the counterpart of `edit_target_of`.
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

/// The anchor the caret stands on, if any. Also finds a Match's own anchors (which
/// `node_at` passes over) and a Tunnel's input (which lies in the enclosing scope).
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

/// The property the target names, spelled the way it would be typed.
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
        // What an Input and a Tunnel declare is a base type, never a literal.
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
            // Nothing chosen yet: the prompt starts empty.
            .unwrap_or_default(),
        _ => String::new(),
    }
}

/// What a row of the panel addresses; the caret is converted into one for comparison.
#[derive(Clone, PartialEq, Eq)]
enum RowAddress {
    /// A property of a node: the pair `insert_target` answers with.
    Property(model::node::Id, EditTarget),
    /// The gap cell of the arm a new arm would go below.
    ArmGap(IVec3),
    /// An anchor cell; no panel row stands for one, and the prompt does not open there.
    Connect(model::anchor::Id),
}

/// One row of the panel and the cell the caret stands on to address it.
#[derive(Clone, PartialEq, Eq)]
struct PanelRow {
    address: RowAddress,
    /// Global; this is where `TAB` puts the caret.
    cell: IVec3,
    /// Left column. A gap row has none — it is a line, not a property.
    label: String,
    /// Right column. A gap row has none.
    value: String,
}

/// What the panel is about: one node and its answerable properties.
#[derive(Clone, PartialEq, Eq)]
struct PanelSubject {
    heading: String,
    rows: Vec<PanelRow>,
}

/// What the panel calls the node it is about: its kind, or the function for a call.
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

/// One word, since the node's own name is already the heading.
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

fn caret_row_address(state: &GraphState, pick: &PickState) -> RowAddress {
    match insert_target(state, pick) {
        InsertTarget::Edit(id, target) => RowAddress::Property(id, target),
        InsertTarget::Connect(anchor) => RowAddress::Connect(anchor),
        InsertTarget::Create => RowAddress::ArmGap(pick.selected_pos),
    }
}

/// The node the caret's cell is about and its rows (for an arm of a Match: the Match
/// and all its arms). `None` where the caret stands on no node. Also drives `TAB`.
fn panel_subject(state: &GraphState, pick: &PickState) -> Option<PanelSubject> {
    let scope = state.scope_of_caret(pick)?;
    let root = state.root_graph();
    let graph = root.resolve_context(&scope.path);
    let origin = root.scope_offset(&scope.path);
    // A Pattern's gap cell belongs to the Pattern, so the space between arms lands here too.
    let id = match graph.node_at(scope.local) {
        Some(id) => id,
        // A Match's own two anchors stand on cells no arm claims; answer with the Match there.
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

/// A node and its properties, in the order the caret walks its cells.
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
        // A multi-cell Input name is one row.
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

/// A Match and its arms (in `patterns` order), each followed by the place the next would go.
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

/// The cell of the row `TAB` moves to, wrapping at both ends; from no row, the first.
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

/// Marker for the FPS counter text.
#[derive(Component)]
struct FpsDisplay;

/// Which of the two lines above the panel a text node is.
#[derive(Component, Clone, Copy, PartialEq, Eq)]
enum AddressLine {
    /// The way to the caret as a chain of offsets, each in its segment's frame; sums to `Absolute`.
    Relative,
    Absolute,
}

/// One segment of the mode control: the mode a click on it asks for.
#[derive(Component)]
struct ModeToggle(EditorMode);

/// Replaces the mode control while the camera explores (read-only).
#[derive(Component)]
struct ExploreModeLabel;

/// Marker for the INSERT-mode caret faces, which blink.
#[derive(Component)]
struct CaretBlink;

/// Half-period of the caret blink.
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
    /// The confirmation before a New.
    ConfirmNew,
    /// The list of examples on screen; `lit` is the catalogue index `Return` loads.
    ExamplesPrompt {
        lit: usize,
    },
    InputPrompt {
        /// Stable node_id order; values mirror what the user has typed so far.
        inputs: Vec<(model::node::Id, String)>,
    },
    Running {
        /// Full step history; `current` indexes the snapshot on screen.
        states: Vec<eval::State>,
        current: usize,
        /// Input values from the prompt modal, needed to keep stepping.
        user_input_values: std::collections::HashMap<model::node::Id, eval::EValue>,
    },
}

#[derive(Resource)]
struct EvalState {
    phase: EvalPhase,
    /// A standing wish to reach the end of the run; survives the values modal, cleared by
    /// `apply_run_to_end`.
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

/// Whether the graph may only be read: the camera's `Explore` mode takes editing away.
fn exploring(orbit: &camera::OrbitCamera) -> bool {
    orbit.mode == camera::CameraMode::Free
}

#[derive(Component)]
struct EvaluateButton;

/// The standing container for the evaluation controls; never despawns.
#[derive(Component)]
struct PlayerControls;

/// Tags the controls inside `PlayerControls`, respawned whenever the phase changes.
#[derive(Component)]
struct PlayerControlsEntity;

/// Tags every entity of the displayed modal, despawned on phase transition.
#[derive(Component)]
struct ModalEntity;

#[derive(Component)]
struct ModalOkButton;
#[derive(Component)]
struct ModalCancelButton;
#[derive(Component)]
struct ModalEvaluateButton;

/// The affirmative button of the New question; the only modal button that does something.
#[derive(Component)]
struct ConfirmNewButton;

/// Marker on a TextInputBox inside the Input modal.
#[derive(Component)]
struct ModalInputValue {
    node_id: model::node::Id,
    /// Top-to-bottom position in the modal; `Tab` walks this order.
    order: usize,
}

#[derive(Component)]
struct PrevStepButton;
#[derive(Component)]
struct NextStepButton;
#[derive(Component)]
struct ExitEvaluationButton;

/// Takes the run to its end in one press.
#[derive(Component)]
struct FullRunButton;

/// The step counter shown beside the step buttons.
#[derive(Component)]
struct StepCounterText;

/// World-space text node showing a node's current evaluated value.
#[derive(Component)]
struct ValueLabel {
    node_id: model::node::Id,
}

// ── Editor panel ────────────────────────────────────────────

/// The left column: where the caret stands, then the panel about what it stands on.
/// The column wears `EditorChrome`; the panel inside must not, since it writes its own `display`.
#[derive(Component)]
struct EditorColumn;

/// The panel on the left edge; never despawns, `sync_editor_panel` rebuilds its contents.
#[derive(Component)]
struct EditorPanel;

/// Tag on each top-level row the panel respawns, never on anything inside one.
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

/// Logs the OIT layer budget this GPU allows, once at startup.
/// The limit is the adapter's `max_storage_buffer_binding_size`, not wgpu's default.
fn log_oit_budget(
    device: Option<Res<bevy::render::renderer::RenderDevice>>,
    adapter: Option<Res<bevy::render::renderer::RenderAdapterInfo>>,
    windows: Query<&Window>,
    settings: Query<&OrderIndependentTransparencySettings>,
) {
    /// One layer entry: the `vec2<u32>` `oit_draw` packs colour and depth into.
    const ENTRY_BYTES: u64 = 8;

    // A diagnostic must not take the app down, so nothing here asserts.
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
    // Aim at the caret's cell centre; `Vec3::ZERO` would be a cell corner.
    orbit.target = render::cell_center_world(pick.selected_pos);

    // OIT for correct intersection of the walls and the grid; OIT requires MSAA off.
    commands.spawn((
        Camera3d::default(),
        Camera {
            clear_color: ClearColorConfig::Custom(Color::srgb(0.05, 0.05, 0.05)),
            ..default()
        },
        // HDR so the INSERT caret, painted past white, lands on #FFFFFF after tonemapping.
        bevy::render::view::Hdr,
        // Starts orthographic; the mode switch replaces this component.
        camera::oblique_projection(
            camera::Framing::bound(camera::DEFAULT_CELL_PIXELS),
            camera::RESET_RADIUS,
            0.0,
        ),
        Transform::from_xyz(0.0, 5.0, 12.0).looking_at(Vec3::ZERO, Vec3::Y),
        // Twelve layers is a compromise: eight dropped strands, sixteen cost too much frame time.
        // `alpha_threshold` of one 8-bit alpha step drops fragments that could not show anyway,
        // so they do not use up layer slots.
        OrderIndependentTransparencySettings {
            alpha_threshold: 1.0 / 255.0,
            layer_count: 12,
        },
        Msaa::Off,
        // Reads the main depth texture back (OIT makes it bindable); no depth prepass needed.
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

/// Cache key for one printed body face: word, cell count, and the baked background samples.
type FaceTextureKey = (String, u32, usize, usize, Vec<[u8; 4]>);

/// Every cell a node's shape claims, in global addresses.
/// The shape, not the footprint: a Match's footprint would swallow every branch's cells.
fn node_cells_global(shape: &layout::NodeShape, origin: IVec3) -> Vec<IVec3> {
    shape
        .cells()
        .iter()
        .map(|(local, _)| origin + *local)
        .collect()
}

#[allow(clippy::too_many_arguments)]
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
    // Rebuilt here beside the scene so "drawn" and "addressable" stay one statement.
    *pick_index = PickIndex::default();
    // Which volume the caret is in; every volume is graded by its distance from it.
    let grading = caret_grading(&state, &pick, &toggles.clipping);
    // The grid surfaces' distance fade is centred on the caret's cell.
    let fog_origin = render::cell_center_world(pick.selected_pos);
    let mut node_entites = std::collections::HashMap::<model::node::Id, Entity>::new();
    let mut anchor_entities = std::collections::HashMap::<model::anchor::Id, Entity>::new();
    let mut anchor_world_positions = std::collections::HashMap::<model::anchor::Id, Vec3>::new();
    // Per-anchor opacity of its scope; an edge into a Tunnel may span two grades.
    let mut anchor_opacity = std::collections::HashMap::<model::anchor::Id, f32>::new();
    // Pattern and TypeCast type cells, which the link pass has to meet.
    let mut declared_band_positions = std::collections::HashMap::<model::node::Id, Vec3>::new();
    // Every edge lives in the program-level edge table, so flatten once.
    let flat_graph = state.root_graph().flattened_graph();
    // What the run on screen has narrowed; read once so both ends of a strand agree.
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
    // Glyph rasterisation needs a font synchronously.
    let glyph_font =
        ab_glyph::FontRef::try_from_slice(edge::FONT_BYTES).expect("bundled font is valid");
    // Body-face textures cached per pass; a resource would leak a dead texture per rename.
    let mut face_tex_cache: std::collections::HashMap<FaceTextureKey, Handle<Image>> =
        std::collections::HashMap::new();
    for walked in state.layout_graph.walk_all() {
        // Skip everything of a scope the grading closed over or hid.
        let scope = scope_of_walk(&state, &walked.context);
        if grading.hidden(scope) {
            continue;
        }
        let opacity = grading.content(scope);
        let layout_node = walked.layout_node;
        let node_id = &layout_node.node_id;
        let node = walked.layout_graph.graph.nodes.get(node_id).unwrap();

        // After the `hidden` check, so a dropped node is unreachable to the pointer too.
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

        // Meshes a node owns besides its body and anchors (a Constant's line and point);
        // not pickable themselves.
        for object in render_node.objects {
            commands.spawn((
                Mesh3d(meshes.add(object.mesh)),
                MeshMaterial3d(materials.add(lod::faded(object.material, opacity))),
                object.transform,
                SceneEntity,
            ));
        }

        // Text printed onto a body face, e.g. an Input's name.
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

        // Strands the node owns directly, e.g. a Pattern's matched type band.
        spawn_anchor_strands(
            &mut commands,
            &mut meshes,
            &mut materials,
            &ui_font.0,
            render_node.strands,
            opacity,
        );

        // A Tunnel's input is graded in the Match's volume, not the arm's.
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

                // The cells this anchor answers for, overriding the node's own (incl. a Tunnel's
                // input cell, which lies in the enclosing scope).
                if let Some(cells) = state.root_graph().anchor_cells_of(&anchor_id) {
                    for cell in cells {
                        pick_index
                            .occupants
                            .insert(cell, PickKind::Anchor(anchor_id.clone()));
                    }
                }

                // The anchor is mesh-less; hover picking only needs its GlobalTransform.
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

        node_entites.insert(node_id.clone(), node_entity);

        // A node's own labels are its input anchors' captions.
        if toggles.input_captions.0 {
            render_node.labels.into_iter().for_each(|l| {
                spawn_world_label(&mut commands, &ui_font.0, l, SceneEntity, opacity);
            });
        }
    }

    // The proposed wiring; if it duplicates an existing edge, that edge is skipped here.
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

        // Each end at its own anchor's grading, faded along the ribbon; an ungraded end
        // fades out (`strand_end`).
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

        // Only an edge whose two anchors both stand carries `Edge`; others hang off a bare root.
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

    // The proposed edge, drawn like a wired one without touching the graph; it blinks on
    // the caret's clock.
    if let Some((from, to)) = drafted {
        // An end with no world position lies inside a closed volume.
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

    // Links share the edge rendering, reading a different table.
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

    // Which volume gets grid lines and the white outline (lines and outline may differ
    // inside a Match's envelope).
    let caret_path = state.scope_of_caret(&pick).map(|scope| scope.path);
    let standing_in = graded_caret_path(&state, &pick);
    let marking = !screenshot.active();
    for walked_graph in state.root_graph().walk_all_graphs() {
        let Some(bounds) = walked_graph.layout_graph.grid_bounds() else {
            continue;
        };
        // Skip volumes inside one drawn as a solid body.
        if grading.dropped(&walked_graph.context) {
            // Blocked, so the pointer cannot reach through a hole in the floor.
            let dropped_offset = walked_graph.extra_offset;
            pick_index.blocked.push(PickVolume {
                min: bounds.min + dropped_offset,
                max: bounds.max + dropped_offset,
            });
            continue;
        }
        let offset = walked_graph.extra_offset;
        // Multi-cell footprints (Match envelopes included) as world-space XZ rects, so the
        // grid shader suppresses interior lines.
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

        // Every Match in this scope as the volume its arms nest in, graded one wall further in.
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

    // Selection caret over the addressed cell: NORMAL outlines it, INSERT fills the two
    // faces the next insert opens along and blinks. None in screenshot mode.
    match *editor_mode {
        _ if screenshot.active() => {}
        // The resource never holds `Evaluate`; listed only for exhaustiveness.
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
}

/// The top edge: New, Examples, and the document name.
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

    // Centred by a full-width row so it stays centred on resize.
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

/// Like `modal_button` but without the margin; the row sets its own gap.
fn chrome_button_node() -> Node {
    Node {
        padding: UiRect::axes(Val::Px(14.0), Val::Px(8.0)),
        border_radius: BorderRadius::all(Val::Px(6.0)),
        ..default()
    }
}

/// What a control on the scene rests in, and what it turns under the pointer.
const CONTROL_REST: Color = Color::srgba(0.16, 0.16, 0.22, 0.9);
const CONTROL_HOT: Color = Color::srgba(0.2, 0.2, 0.3, 0.95);
/// A modal's buttons rest and lift a shade brighter for contrast against its backdrop.
const MODAL_REST: Color = Color::srgba(0.18, 0.18, 0.28, 0.95);
const MODAL_HOT: Color = Color::srgba(0.25, 0.25, 0.35, 0.95);
/// What a list row turns under the pointer; at rest it is invisible.
const ROW_HOT: Color = Color::srgba(0.2, 0.2, 0.3, 0.95);
const FILL_NONE: Color = Color::srgba(0.0, 0.0, 0.0, 0.0);

/// A control that is on screen but disabled. Not part of `HoverFill`: disabled
/// outranks the pointer.
const CONTROL_OFF: Color = Color::srgba(0.10, 0.10, 0.13, 0.9);
const INK_OFF: Color = Color::srgb(0.35, 0.35, 0.4);

/// The three inks, dimmest first: a label at rest, a primary label, a label under the pointer.
const INK_DIM: Color = Color::srgb(0.6, 0.6, 0.7);
const INK_BRIGHT: Color = Color::srgb(0.85, 0.85, 0.9);
const INK_HOT: Color = Color::srgb(1.0, 1.0, 1.0);

/// Fill by pointer state. Only for controls whose look depends on nothing but the pointer;
/// otherwise there would be two writers on the same colour.
#[derive(Component, Clone, Copy)]
struct HoverFill {
    rest: Color,
    hot: Color,
}

/// Ink by pointer state, separate from the fill so rows with meaningful ink keep it.
#[derive(Component, Clone, Copy)]
struct HoverInk {
    rest: Color,
    hot: Color,
}

/// Paint every `HoverFill`/`HoverInk` by pointer state; `Pressed` reads as `Hovered`.
/// Ink goes to every child that has a `TextColor`.
#[allow(clippy::type_complexity)]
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

/// Marker on the bottom-right box holding the problem list and the run controls.
#[derive(Component)]
struct RunPanel;

/// The box's frame at rest (spawn and `paint_diagnostics_alarm`).
const RUN_PANEL_BORDER: Color = Color::srgb(0.25, 0.25, 0.4);

/// The rule between the two zones, shown only while there is a list above it.
#[derive(Component)]
struct RunPanelRule;

/// What the screen shows: one of the three projections, or nothing of the editor at all.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ViewEntry {
    /// The oblique picture with the convergence eased in. The default.
    Default,
    /// The oblique picture, parallel; the layout is specified in this one.
    Orthographic,
    /// A real perspective camera from the angle the oblique shear implies; also turns the camera.
    Perspective,
    /// Everything the editor draws about itself hidden.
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

    /// `None` for `Screenshot`, which leaves the camera as it is.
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
#[derive(Clone, Copy, PartialEq, Eq)]
enum CameraEntry {
    /// The camera follows the caret. Editing is what this mode is for.
    Bound,
    /// Orbit, pan and zoom by hand; the graph is read-only.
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

/// Which entry the live state is; derived, so leaving screenshot mode restores itself.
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

fn camera_entry(orbit: &camera::OrbitCamera) -> CameraEntry {
    match orbit.mode {
        camera::CameraMode::Bound => CameraEntry::Bound,
        camera::CameraMode::Free => CameraEntry::Explore,
    }
}

/// Which menu, if either, is unfolded; one value so both can never be open at once.
#[derive(Resource, Default, Clone, Copy, PartialEq, Eq)]
enum MenuOpen {
    #[default]
    None,
    Camera,
    View,
}

/// The bottom-left row with the two menus and the three checkboxes.
#[derive(Component)]
struct ViewBar;

/// The button that opens the view list and shows the current choice.
#[derive(Component)]
struct ViewMenuButton;

/// The text inside that button.
#[derive(Component)]
struct ViewMenuLabel;

/// The list itself, so a click on its padding does not fold it.
#[derive(Component)]
struct ViewMenuPopup;

/// On every node of the view list, so clearing it cannot reach the camera list.
#[derive(Component)]
struct ViewMenuEntity;

/// One row of the view list.
#[derive(Component)]
struct ViewMenuOption(ViewEntry);

/// The same markers for the camera list; separate types so `single()` finds exactly one.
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

/// Go to a view. In bound mode the camera also turns, since the perspective view has no
/// shear to carry the depth axis.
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
        // Not a camera state; the caret disappears by not being spawned.
        screenshot.entered_at = Some(now);
        rebuild.0 = true;
        return;
    };
    if orbit.view == projection {
        return;
    }
    // Pick the field of view that keeps the picture its current size (bound camera only).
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
        // Orthographic and shallow views want the bound radius; perspective keeps its own.
        camera::ViewProjection::Perspective => orbit.radius,
        _ => camera::bound_radius(&*orbit, height),
    };
    tween.turn_to(&*orbit, theta, phi, radius, caret);
}

/// Hand the camera over, or take it back. Going free fades out the oblique shear while
/// turning to where it implied the viewer stands, so the picture barely changes.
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
        // Perspective is already a free camera's picture; only the leash comes off.
        camera::CameraMode::Free if orbit.view == camera::ViewProjection::Perspective => {
            tween.cancel()
        }
        camera::CameraMode::Free => {
            // Fix the lens at handover, but not while the way back is still fading out.
            if orbit.free_blend <= 0.0 {
                orbit.free_fov = camera::matched_fov(orbit.cell_pixels, orbit.radius, height);
            }
            let (theta, phi) = camera::oblique_view_angles();
            tween.turn_to(&*orbit, theta, phi, orbit.radius, orbit.target);
        }
        camera::CameraMode::Bound => {
            let (theta, phi) = camera::view_angles(orbit.view);
            let radius = match orbit.view {
                camera::ViewProjection::Perspective => orbit.radius,
                _ => camera::bound_radius(&*orbit, height),
            };
            tween.turn_to(&*orbit, theta, phi, radius, caret);
        }
    }
}

/// The view menu's trigger, rows, and folding on a click elsewhere.
/// Bevy marks only the topmost node `Pressed`, so every "inside" case is checked first.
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
    // A press on the list's own padding is inside it.
    if popup_q.iter().any(|i| *i == Interaction::Pressed) {
        return;
    }
    if *open == MenuOpen::View && mouse.just_pressed(MouseButton::Left) {
        *open = MenuOpen::None;
    }
}

/// The same for the camera list. Entering `Explore` leaves INSERT tidily, since the
/// graph becomes read-only.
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

/// The node a menu's list stands in; opens upward from its trigger.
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

/// The look of one row and its ink; the chosen row rests lit.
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

/// Write the trigger's caption and build or clear the list.
/// The list is despawned rather than hidden: `sync_editor_chrome` would reopen it.
#[allow(clippy::too_many_arguments)]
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

    // `ViewEntry` is `PartialEq` but not `Hash`, which is all a latch needs.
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
                // Above the run panel, below the modals (50).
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

#[allow(clippy::too_many_arguments)]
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
            // Camera first: it decides whether the graph can be touched at all.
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

/// A checkbox row as a flex child; the containing bar wears `EditorChrome`.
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
            // The swatch has no `TextColor`, so only the label takes the ink.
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

/// Whether the input anchors' captions are drawn; baked into the scene, so toggling rebuilds.
#[derive(Resource, Default)]
struct InputCaptions(bool);

/// The view-bar switches the spawn pass reads, bundled because `rebuild_scene` is at
/// Bevy's sixteen-parameter limit.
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

/// Marker for the checkbox that turns the depth darkening on (the crease line is always drawn).
#[derive(Component)]
struct DepthCueCheckbox;

/// Marker on that checkbox's swatch.
#[derive(Component)]
struct DepthCueCheckboxBox;

/// Toggle the depth darkening. The cue is a camera component, not a resource, and needs
/// no rebuild.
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

/// Toggle the guides; no rebuild, `update_guides` places them every frame.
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

/// Toggle the grading; opacities are baked at spawn, so this requests a rebuild.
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

/// Toggle the input captions; they are spawned with the scene, so this requests a rebuild.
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

/// The bottom-right box: the problem list and the run controls, anchored at the bottom
/// so it grows upward. Three nodes so each has a single `display` writer.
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
                // Fixed width so the controls never slide; long messages wrap.
                width: Val::Px(420.0),
                border_radius: BorderRadius::all(Val::Px(6.0)),
                border: UiRect::all(Val::Px(1.0)),
                ..default()
            },
            BackgroundColor(Color::srgba(0.10, 0.10, 0.16, 0.9)),
            BorderColor::all(RUN_PANEL_BORDER),
            // No handler; stops clicks on the box from falling through to the grid.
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
                // Clear at rest; the alarm tints only the list (`paint_diagnostics_alarm`).
                BackgroundColor(Color::NONE),
                DiagnosticsPanel,
            ));
            // The rule between the two zones, always present.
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
            // Notices sit on the box's roof, out of the flow (`sync_notices`).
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

/// One square glyph button in the run controls row; `update_step_button_visuals`
/// writes its colours.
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

/// Remove what the caret stands on, if it may go. Returns whether the graph changed.
/// Output and BranchInput can never be deleted.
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

/// Remove a node wherever it lives. Returns whether the graph changed.
/// Found through the node's own scope, since the caret may already be elsewhere.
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
    // Edges live in the root graph, so a node removed from a branch leaves dangling
    // edges there; sweep them.
    let swept = state.root_graph().minus_dangling_edges();
    *state.root_graph_mut() = swept;
    // Removal can shrink a constraint-less input, so shapes must be recomputed.
    state.resettle();
    true
}

/// May a node of this kind come into being at `local` (caret in the addressed scope)?
/// Single source for both greying the suggestions and what `Enter` accepts.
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
        // A Pattern needs an occupied cell: it is added below the Pattern whose gap cell
        // the caret stands on.
        AddKind::Pattern => matches!(
            graph
                .node_at(local)
                .and_then(|id| graph.graph.nodes.get(&id)),
            Some(model::node::ENode::Pattern { .. })
        ),
        // Z=0 is every scope's entry row; only the root's holds Inputs.
        AddKind::Input => {
            graph.node_at(local).is_none() && is_root_scope && local.z == 0 && local.y == 0
        }
        // A Tunnel is a branch's Input; the root has no enclosing graph to tunnel from.
        AddKind::Tunnel => {
            graph.node_at(local).is_none() && !is_root_scope && local.z == 0 && local.y == 0
        }
        _ => graph.node_at(local).is_none() && local.z != 0,
    }
}

/// The arm listed directly after `arm` in its Match; `None` for the last arm or a non-Pattern.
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

/// Create a node of this kind at the caret; `None` when nothing was built.
/// Kinds that arrive unfinished move the caret to the cell naming the missing property.
fn insert_node_kind(
    state: &mut GraphState,
    pick: &mut PickState,
    kind: &AddKind,
) -> Option<Inserted> {
    let scope = state.scope_of_caret(pick)?;
    let caret_before = pick.selected_pos;
    let node_id_domain = state.node_id_domain.clone();
    let anchor_id_domain = state.anchor_id_domain.clone();
    let scope_graph = state.root_graph().resolve_context(&scope.path);
    if !kind_allowed(scope_graph, scope.path.is_empty(), scope.local, kind) {
        return None;
    }
    let new_pos = scope.local;
    // Only a Pattern reads this: the new arm goes below it and is found as its successor.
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
            // The declaration decides the arity, so an unknown function builds nothing.
            let declaration = state.function_declarations.get(function_declaration_id)?;
            scope_graph.plus_function_call(
                (function_declaration_id.clone(), declaration),
                new_pos,
                node_id_domain,
                anchor_id_domain,
            )
        }
        // Built without a type; it is typed next or removed by Escape.
        AddKind::TypeCast => {
            scope_graph.plus_type_cast(None, new_pos, node_id_domain, anchor_id_domain)
        }
        AddKind::Match => scope_graph.plus_match(new_pos, node_id_domain, anchor_id_domain),
        AddKind::Pattern => {
            // `kind_allowed` ensured the caret stands on a Pattern's gap cell.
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

    // Where the missing property is edited. TypeCast and Match are `2 * Z` away (gap after
    // the input anchor); Input and Tunnel are already on it; a new Pattern is read back,
    // since the settle re-spaces arms by their branch heights.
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
    // Read back, since builders mint ids internally. If not found, report `Done`.
    let Some(node) = state
        .caret_graph(pick)
        .and_then(|(layout, local)| layout.node_at(local))
    else {
        return Some(Inserted::Done);
    };
    Some(Inserted::Pending(PendingEdit { node, caret_before }))
}

/// Declare a new type (and literal, if the row named one) on whichever node carries one.
/// Returns whether the graph changed.
fn set_node_type(
    state: &mut GraphState,
    node_id: &model::node::Id,
    choice: TypeChoice,
    value: Option<String>,
) -> bool {
    let Some(retyped) = state
        .layout_graph
        .with_node_type(node_id, make_etype(choice, value))
    else {
        return false;
    };
    state.layout_graph = retyped;
    // Anchor heights follow declared types, so retyping reshapes the node and its neighbours.
    state.resettle();
    true
}

/// Rename an Input; the name's length decides how many cells the body claims.
fn set_input_name(state: &mut GraphState, node_id: &model::node::Id, name: &str) -> bool {
    let Some(renamed) = state.layout_graph.with_input_name(node_id, name) else {
        return false;
    };
    state.layout_graph = renamed;
    state.resettle();
    true
}

/// Commit a prompt row; `None` when nothing changed.
/// Every setter takes the node from the caret, not from the row.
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

/// The mode control's segments act like `i`, `Escape` and `e`. INSERT is not offered
/// from EVALUATE.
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
        // Skip presses on the segment that is already on.
        if *interaction != Interaction::Pressed || toggle.0 == now {
            continue;
        }
        match (now, toggle.0) {
            (EditorMode::Evaluate, EditorMode::Normal) => leave_evaluation(&mut eval),
            (EditorMode::Evaluate, _) => {}
            (_, EditorMode::Evaluate) => {
                // Far from the list, so a refusal raises the alarm (`DiagnosticsAlarm`).
                if start_refused(&eval, &diagnostics) {
                    alarm.since = Some(time.elapsed_secs());
                }
                begin_evaluation(&mut eval, &state, &diagnostics, &mut open);
            }
            (_, EditorMode::Insert) => {
                prompt.clear();
                *mode = EditorMode::Insert;
                // The caret is a scene entity drawn per mode.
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

/// Clicking a suggestion is the same as `Enter` on it.
#[allow(clippy::too_many_arguments)]
fn handle_insert_prompt_click(
    interaction_q: Query<(&Interaction, &InsertPromptOption), Changed<Interaction>>,
    eval: Res<EvalState>,
    orbit: Res<camera::OrbitCamera>,
    mut state: ResMut<GraphState>,
    // Written: an unfinished kind moves the caret onto the cell that finishes it.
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

/// Leave INSERT without committing: drops the typed text and an unfinished node, putting
/// the caret back. Returns whether a node was dropped.
fn leave_insert_mode(
    state: &mut GraphState,
    pick: &mut PickState,
    prompt: &mut InsertPrompt,
    pending: &mut PendingNode,
    draft: &mut DraftState,
    mode: &mut EditorMode,
    rebuild: &mut NeedsRebuild,
) -> bool {
    // Leaving INSERT also cancels an edge draft; a caret draft puts the caret back on the
    // cell where the aim started.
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
        // The caret is a scene entity drawn per mode.
        rebuild.0 = true;
    }
    false
}

/// The next property row after the caret's, skipping gaps and without wrapping.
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

/// What follows a committed row: INSERT stays on while the node still has properties
/// left to answer.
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
    let stay = matches!(outcome, Inserted::Pending(_));
    // Any commit finishes the pending node; a new one only comes from `Create`.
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
        // Nothing left to answer.
        None => *mode = EditorMode::Normal,
    }
}

/// The suggestions the prompt offers for the caret's cell and the typed text.
/// The prefix filters, legality only greys.
fn prompt_candidates(state: &GraphState, pick: &PickState, text: &str) -> Vec<Suggestion> {
    match insert_target(state, pick) {
        InsertTarget::Create => create_candidates(state, pick, text),
        // An anchor's INSERT proposes the blinking edge itself, not a list.
        InsertTarget::Connect(_) => Vec::new(),
        // A name has one row: the text itself.
        InsertTarget::Edit(_, EditTarget::InputName) => vec![Suggestion {
            action: PromptAction::SetName(text.to_string()),
            label: text.to_string(),
            detail: "Name".to_string(),
            // An Input is identified by its index, so an empty name is allowed.
            allowed: true,
        }],
        // A declared type: five rows, always legal, never a literal.
        InsertTarget::Edit(_, EditTarget::InputType | EditTarget::TunnelType) => type_rows(text),
        // A Constant is its literal, so only literals are offered.
        InsertTarget::Edit(_, EditTarget::ConstantValue) => literal_rows(text),
        // `Integer` casts to integers, `42` produces 42; `none` is refused.
        InsertTarget::Edit(_, EditTarget::CastType) => refuse_none_cast(type_or_literal_rows(text)),
        InsertTarget::Edit(_, EditTarget::PatternType) => type_or_literal_rows(text),
    }
}

/// A base type or a literal, in one list.
fn type_or_literal_rows(text: &str) -> Vec<Suggestion> {
    literal_rows(text)
        .into_iter()
        .chain(type_rows(text))
        .collect()
}

/// Grey out `none` as a cast target: that would be a Constant with a meaningless input.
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

/// Case-insensitive prefix test (Shift reports uppercase, labels are CamelCase).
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

/// The literal the text spells, if any, plus the three word literals, as setter rows.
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

/// Node kinds, literals and declared functions for a cell that names nothing, each with
/// whether it may be created there.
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
    // Sorted by name for a stable order between frames.
    let mut functions: Vec<_> = state.function_declarations.iter().collect();
    functions.sort_by(|a, b| a.1.name.cmp(&b.1.name));

    let caret_allows = |kind: &AddKind| {
        resolved.is_some_and(|(graph, is_root, local)| kind_allowed(graph, is_root, local, kind))
    };

    let mut candidates: Vec<Suggestion> = Vec::new();
    // The typed literal is not prefix-filtered and leads the list.
    if let Some((choice, raw, _closed)) = typed_literal(text) {
        let r#type = make_etype(choice, Some(raw.clone()));
        // Same validator as evaluation, so a row that commits here cannot fail there.
        let parses = eval::EValue::parse(&r#type, &raw).is_ok();
        let kind = AddKind::Constant(choice, Some(raw));
        let allowed = parses && caret_allows(&kind);
        candidates.push(Suggestion {
            action: PromptAction::Create(kind),
            // Show the parsed rendering (closing quote implied) only if it parses.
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

/// The literal the prompt text spells: its type, the raw text between the quotes, and
/// whether a closing quote was typed. The closing quote is optional; `''` is not a char,
/// `"` is the empty string. A bare `-` or `+` is a function name, not a number.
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

/// Whether `Space` writes a space: only inside an unclosed quote.
fn in_open_quote(text: &str) -> bool {
    matches!(
        typed_literal(text),
        Some((TypeChoice::Char | TypeChoice::String, _, false))
    )
}

/// The parameter types of a declared function, for the prompt's muted right column.
fn signature_detail(declaration: &model::function_declaration::FunctionDeclaration) -> String {
    declaration
        .inputs
        .iter()
        .map(|parameter| match &parameter.r#type {
            // An unconstrained parameter has no name in the type language.
            None => "any".to_string(),
            Some(r#type) => short_type_name(r#type),
        })
        .collect::<Vec<_>>()
        .join(",")
}

/// A literal's type for that column, spelled short like the parameter types.
fn literal_type_name(choice: TypeChoice) -> String {
    short_type_name(&infer::from_model_type(&make_etype(choice, None)))
}

/// A type as the suggestion list spells it (`Int` rather than `Integer`).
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

/// Step the highlight to the next committable suggestion, skipping greyed rows.
/// Does not wrap: stepping off either end leaves the list, so `Return` is a newline again.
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

/// Where the highlight lands after the text changed: the first committable row, or none
/// while nothing is typed (except a row whose label is empty, e.g. an Input's name).
fn first_selection(text: &str, candidates: &[Suggestion]) -> Option<usize> {
    let index = candidates
        .iter()
        .position(|suggestion| suggestion.allowed)?;
    (!text.is_empty() || candidates[index].label.is_empty()).then_some(index)
}

/// Re-ask the list after the text changed.
fn reselect(prompt: &mut InsertPrompt, state: &GraphState, pick: &PickState) {
    let candidates = prompt_candidates(state, pick, &prompt.text);
    prompt.selected = first_selection(&prompt.text, &candidates);
}

/// The highlight clamped against this list; sole reader of `InsertPrompt::selected`.
fn clamped_selection(candidates: &[Suggestion], selected: Option<usize>) -> Option<usize> {
    selected
        .filter(|_| !candidates.is_empty())
        .map(|index| index.min(candidates.len() - 1))
}

/// How many suggestions are on screen at once; longer lists are windowed.
const PROMPT_ROWS: usize = 8;

/// The slice of the candidate list that is on screen, always containing `selected`.
fn prompt_window(len: usize, selected: usize) -> std::ops::Range<usize> {
    if len <= PROMPT_ROWS {
        return 0..len;
    }
    let start = selected
        .saturating_sub(PROMPT_ROWS / 2)
        .min(len - PROMPT_ROWS);
    start..start + PROMPT_ROWS
}

/// The prompt's suggestion rows, windowed around the highlight; the caller tags the container.
fn spawn_prompt_rows(
    options: &mut ChildSpawnerCommands,
    font: &Handle<Font>,
    candidates: &[Suggestion],
    selected: Option<usize>,
) {
    // With no highlight the window sits at the start.
    let window = prompt_window(candidates.len(), selected.unwrap_or(0));
    // Say what the window hides.
    if window.start > 0 {
        spawn_prompt_hint(options, font, format!("… {} more above", window.start));
    }
    for (index, suggestion) in candidates
        .iter()
        .enumerate()
        .take(window.end)
        .skip(window.start)
    {
        // Only a committable row can hold the highlight.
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
        // Greyed rows are not clickable: the click path does not re-check `allowed`.
        if suggestion.allowed {
            // A quieter lift than the highlight, which already means "what `Enter` takes".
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
            // Spawned only when non-empty; `SpaceBetween` keeps a lone child left-aligned.
            if !suggestion.detail.is_empty() {
                row.spawn((
                    Text::new(suggestion.detail.clone()),
                    text_font(font, 12.0),
                    TextColor(if suggestion.allowed {
                        Color::srgb(0.6, 0.6, 0.7)
                    } else {
                        label_color
                    }),
                    // Do not shrink the signature, or rows would wrap unevenly.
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

/// A row counting what the window leaves off; not clickable.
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
/// `top: 56.0` clears the New/Examples row above.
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
            // The panel's frame, never despawned; `sync_editor_panel` fills it. `Button` keeps
            // clicks on it from moving the caret.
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
    /// The whole drawn view, values included.
    subject: Option<PanelSubject>,
    /// Which row the caret stands on (moves without the subject changing).
    focus: Option<usize>,
    /// The prompt's text, cursor and highlight, while the panel draws it.
    prompt: Option<(String, usize, Option<usize>)>,
    candidates: Vec<Suggestion>,
    /// Where the edge being drawn has got to, while one is.
    connect: Option<String>,
    visible: bool,
}

/// The panel beside the caret: the node it stands on, its properties, and the addressed
/// one outlined (NORMAL) or typed into (INSERT); also hosts the create prompt.
/// Sole writer of the panel's `display`; contents respawn only when the fingerprint moves.
#[allow(clippy::too_many_arguments)]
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
    // Where the caret's cell is not a panel row, the create prompt stands alone at the foot.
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
    // The edge being drawn, producer to consumer. The only place a Tunnel input end is named,
    // as it has no addressable cell.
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
            // Only an Output in an otherwise empty program: no producer exists.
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
                    // A gap is a row for `TAB`, but only visible where the caret stands.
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
                        // The same box INSERT types in, only quiet.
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
                        // Dimmer than the addressed row, and no box.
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

/// The place a new arm would go; in INSERT the prompt there offers only `Pattern`.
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
                // `min_width`, not `width`: an arm's number grows with the arm count.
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

/// Shape of a one-line input field.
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

/// The prompt itself: the line being typed with the caret at the cursor, and the rows under it.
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
                        // A prefix nothing answers to is shown on the text itself.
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

/// Begin a run: the values modal if there are Inputs, otherwise the run at step 0.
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
    // Blocking diagnostics refuse the run; the problem list is already on screen.
    if diagnostics.blocking() {
        open.0 = true;
        return;
    }
    // Flatten pattern sub-scenes so eval sees every node.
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
    // A program with no Inputs also opens on step 0.
    eval.phase = EvalPhase::Running {
        states: vec![eval::State::nothing_yet()],
        current: 0,
        user_input_values: std::collections::HashMap::new(),
    };
}

/// Only the press; the look is `update_step_button_visuals`' job.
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

/// The currently displayed modal kind, without its payload; used to detect phase
/// transitions and by `keymap::Context`.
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
            // Listed by index: the one label every Input is certain to have.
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
            // An Input with no index cannot happen; it would sort last.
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

/// The confirmation before a New; the graph is not recoverable once confirmed.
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

/// The list of examples, one row per thesis figure; loading one discards the graph.
/// `lit` is the row the keyboard stands on.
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
                        // Monospaced font: padding the names aligns the figure numbers.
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

/// How an Examples row answers the pointer; the lit row rests lifted.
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

/// Keep the Examples list lit on the row the keyboard stands on. Rewrites the
/// `HoverFill`/`HoverInk` that `paint_hover` reads, so the two writers agree.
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
                                    // Wide enough for the leading index, or the label wraps.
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
                                    // The first field opens focused, for keyboard-only use.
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

/// A button inside a modal; unlike `chrome_button_node` it carries its own margin.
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

/// Ask before resetting; refused during a run.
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

/// Open the Examples list; refused during a run.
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

/// The top bar's buttons, greyed out while a run owns the graph. One writer for all
/// three states; no `Changed<Interaction>` filter, since the phase moves independently.
#[allow(clippy::type_complexity)]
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

/// Replace the program with a fresh one (New, and before loading an example).
/// Only the root sub-layout is replaced; id domains are kept so ids never collide.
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

/// Carry out the confirmed New; the button only exists while the modal stands.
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

/// What `Discard` and `Return` on the New question both do.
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

/// Load the example whose row was pressed.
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

/// Start over, build the example onto the fresh graph, and close the list.
fn load_example(
    entry: &example::Example,
    state: &mut GraphState,
    pick: &mut PickState,
    rebuild: &mut NeedsRebuild,
    eval: &mut EvalState,
) {
    start_over(state, pick);
    // A refused step is a bug in the example; the half-built graph shows where.
    match (entry.build)(state, pick) {
        Ok(()) => info!("loaded example {}", entry.name),
        Err(step) => warn!("example {} stopped: {step}", entry.name),
    }
    // A figure starts with the caret at the origin, as after a New.
    pick.selected_pos = IVec3::ZERO;
    rebuild.0 = true;
    eval.phase = EvalPhase::Idle;
}

/// Sole writer of every `EditorChrome` node's `display`: hidden under a modal or in
/// screenshot mode.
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

/// The button's action only; `paint_hover` paints it.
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

/// Answer the values modal: parse each value against its Input's declared type and
/// begin the run on step 0, or name what did not parse.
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
            // An Input with no declared type is a half-built node, an error of the graph.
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

/// Keyboard handling for the four dialogs (values, error, New, Examples), via
/// `keymap::BINDINGS`. Each arm calls what its button calls.
/// Runs after `text_input_keyboard` so the fields are up to date when read.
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
                // From the focused field, or from before the first one when none is.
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
            // Stops at either end rather than wrapping, so a held `j` reaches the last row.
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
            _ => {}
        }
    }
}

/// End screenshot mode at the first sign of life; the input still does what it
/// normally does. Readers are drained in every mode so stale input cannot end it early.
fn end_screenshot_mode(
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    mouse: Res<ButtonInput<MouseButton>>,
    mut motion: MessageReader<MouseMotion>,
    mut wheel: MessageReader<MouseWheel>,
    mut screenshot: ResMut<ScreenshotMode>,
    mut rebuild: ResMut<NeedsRebuild>,
) {
    // `count`, not `any`/`next`: the whole queue has to be drained.
    let moved = motion.read().filter(|m| m.delta != Vec2::ZERO).count() > 0;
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

/// Fill the control row for the current phase: idle `▶ ▶▌`, running `◀ ■ ▶ ▶▌`.
/// Glyphs are limited to what the bundled font has. Latched on the phase.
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
        // Ahead of the buttons in a right-aligned row, so a growing counter moves nothing else.
        // Spawned empty; `update_step_button_visuals` writes it.
        parent.spawn((
            Text::new(""),
            text_font(&ui_font.0, 14.0),
            TextColor(Color::srgb(0.6, 0.6, 0.7)),
            StepCounterText,
            PlayerControlsEntity,
        ));
        // Prev, Exit, Next: the arrows sit either side of the step they move.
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

/// `■`, and `Escape` in EVALUATE: drop the run, and with it the mode.
fn leave_evaluation(eval: &mut EvalState) {
    eval.phase = EvalPhase::Idle;
}

/// `◀`, and `Ctrl+h`. Does nothing at step 0.
fn step_back(eval: &mut EvalState) {
    if let EvalPhase::Running { current, .. } = &mut eval.phase {
        if *current > 0 {
            *current -= 1;
        }
    }
}

/// `Ctrl+Shift+h`: rewind to step 0, keeping the history.
fn step_to_start(eval: &mut EvalState) {
    if let EvalPhase::Running { current, .. } = &mut eval.phase {
        *current = 0;
    }
}

/// `▶` while running, and `Ctrl+l`: one more step past the one on screen.
fn step_next(eval: &mut EvalState, state: &GraphState) {
    let graph = state.root_graph().flattened_graph();
    // Compute first (immutable borrow of `eval.phase`), then apply.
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
                // Only record a snapshot if the step resolved more nodes.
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

/// Wish the run to its end, starting one if none is going; `apply_run_to_end` does it.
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

/// `▶▌`, `Shift+e` in NORMAL and `Ctrl+Shift+l` in EVALUATE: begin a run if needed and
/// wish it to its end.
fn request_run_to_end(
    eval: &mut EvalState,
    state: &GraphState,
    diagnostics: &Diagnostics,
    open: &mut DiagnosticsOpen,
) {
    if matches!(eval.phase, EvalPhase::Idle) {
        begin_evaluation(eval, state, diagnostics, open);
        // A blocked graph must not keep a standing wish that a later fix would grant.
        if diagnostics.blocking() {
            return;
        }
    }
    eval.run_to_end = true;
}

/// Take the run to its end, one step at a time, in a single frame, keeping every snapshot.
/// Stops when the Output has a value, a step fails, or a step resolves nothing new;
/// capped at the node count.
fn apply_run_to_end(mut eval: ResMut<EvalState>, state: Res<GraphState>) {
    if !eval.run_to_end {
        return;
    }
    // The values modal is open; the wish waits for it.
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
        // Separate block so the read of `eval.phase` ends before the write below.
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
        // Nothing new resolved: the run is standing still.
        if next_state.node_ids_to_values.len() <= states[*current].node_ids_to_values.len() {
            break;
        }
        states.truncate(*current + 1);
        states.push(next_state);
        *current += 1;
    }
}

#[allow(clippy::type_complexity)]
fn update_step_button_visuals(
    eval: Res<EvalState>,
    state: Res<GraphState>,
    diagnostics: Res<Diagnostics>,
    // One query over the whole row instead of mutually-`Without` queries per button.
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
    // Only full-run can be asked for with no run going; blocking diagnostics grey the
    // buttons that would start one.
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
    // Step index only, no total: the history length is not the run's length.
    let counted = match &eval.phase {
        EvalPhase::Running { current, .. } => format!("Step {}", current),
        _ => String::new(),
    };
    for mut text in counter_q.iter_mut() {
        if text.0 != counted {
            text.0 = counted.clone();
        }
    }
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
        // `Exit` is only on screen during a run, and a run can always be left.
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
            apply(enabled, interaction, &mut bg, &mut c);
        }
    }
}

/// Colour of the value labels a run produces.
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

    // These labels outlive rebuilds, so the grading is asked every frame.
    let grading = caret_grading(&state, &pick, &clipping);
    let opacity_of = |id: &model::node::Id| match state.root_graph().context_of_node(id) {
        Some(context) if grading.hidden(&context) => None,
        Some(context) => Some(grading.content(&context)),
        // A node no scope claims is not the grading's business.
        None => Some(1.0),
    };

    // Only what this step resolved (difference to the previous snapshot); snapshots are
    // cumulative.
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
            // Inside a closed or hidden volume.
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

    // Positions from every scope, since the step driver runs on the flattened graph.
    // Walked only when there is something new to place.
    let missing: Vec<(&model::node::Id, &eval::EValue)> = resolved_now
        .into_iter()
        .filter(|(id, _)| !kept.contains(*id))
        .collect();
    if missing.is_empty() {
        return;
    }
    // A Match's value is placed where it is handed out, behind its arms.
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

/// One of the twelve dashed guides (six from the caret, six from the pointer), running
/// from the cell to each wall of its scope. Persistent entities placed every frame.
#[derive(Component)]
struct GuideLine {
    /// 0 = X, 1 = Y, 2 = Z.
    axis: usize,
    /// Runs toward the volume's greater face.
    greater: bool,
    /// Follows the pointer rather than the caret.
    hover: bool,
}

/// The cell a guide ends on; a separate entity so it is not stretched with the line.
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

    // Six materials serve all twelve lines (colour and axis); not wiped by `clear_scene`.
    for (hover, level) in [(false, render::DISPLAY_WHITE), (true, render::HOVER_GREY)] {
        // Divided by the blend alpha so the tile reads as bright as its line. Must be
        // persistent: `clear_scene` wipes `Assets<StandardMaterial>`.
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

/// Stretch each guide from its caret's cell to the face of the volume that cell stands in;
/// a cell in no drawn volume hides its guides.
fn update_guides(
    pick: Res<PickState>,
    index: Res<PickIndex>,
    screenshot: Res<ScreenshotMode>,
    guides: Res<guide::Guides>,
    mut guide_q: Query<(&GuideLine, &mut Transform, &mut Visibility), Without<GuideTile>>,
    mut tile_q: Query<(&GuideTile, &mut Transform, &mut Visibility), Without<GuideLine>>,
) {
    // Switched off, or in screenshot mode where no caret is drawn.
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

/// Where a guide's line or its tile stands, or `None` where that direction has nothing to show.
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
            // Guarded: a written `Transform` counts as changed.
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

/// Build the pointer's caret once at the cell origin, hidden; edges are children so it
/// moves by translation alone. Its asset ids are registered as persistent.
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

    // Children hang off the cell's centre so the inset shrinks the outline in place.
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

/// Move the pointer's caret onto the hovered cell, or hide it (always in screenshot mode).
/// The inset avoids z-fighting with the caret on the same cell.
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
            // Guarded: a written `Transform` counts as changed.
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

        // Remove everything except what was registered in `PersistentAssets`.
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
/// Run the spawn pass once when requested.
/// At Bevy's sixteen-parameter limit; new switches go into `SceneToggles`.
#[allow(clippy::too_many_arguments)]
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

/// Stack world labels below every UI root, so panels cover them.
const WORLD_LABEL_Z: i32 = -1;

#[derive(Component)]
#[require(GlobalZIndex = GlobalZIndex(WORLD_LABEL_Z))]
pub struct WorldLabel {
    pub world_pos: Vec3,
    pub offset: Vec2, // screen-space pixel offset
    /// Which edge of the text box `world_pos` holds in X; Y is always its middle.
    pub align: render::LabelAlign,
}

/// What a scope's surfaces carry beyond the plain plane: scope tag, caret focus, and the
/// footprint rects (floor only).
struct ScopeSurfaces {
    scope: ScopeGridEntity,
    focus: SurfaceFocus,
    footprints: [Vec4; grid::MAX_FOOTPRINTS],
    footprint_count: u32,
}

/// Which kind of volume `spawn_volume_surfaces` frames; both are drawn alike.
#[allow(clippy::large_enum_variant)] // short-lived, built and consumed per volume
enum VolumeKind {
    /// A scope: a `LayoutGraph` whose cells are addressed and can be pointed into.
    Scope(ScopeSurfaces),
    /// A Match's envelope around its arms. Not a scope: no grid lines, no addressable cells;
    /// it only blocks picking once its box is closed.
    Match(SurfaceFocus),
}

/// How a volume's surfaces are dressed for where the caret stands.
/// Grid lines follow the scope the caret addresses; the white outline follows the volume
/// it stands in (they differ only inside a Match's envelope).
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

/// Spawn the four grid surfaces framing one volume (floor, back wall, two Z faces).
/// `fade`/`tone`/`shell` come from the grading; a shell at alpha 1 is all that is drawn.
/// `min`/`max` are inclusive cell bounds; cells are corner-anchored, so far edges are `max + 1`.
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
    // A scope's surfaces also name the scope, for `update_grid_material`.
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
    // The inclusive range spans [min, max+1], so its centre is (min+max+1)/2.
    let centre =
        |x: f32, y: f32, z: f32| render::layout_to_world(Vec3::new(x, y, z) + offset.as_vec3());
    let mid_x = (min.x + max.x + 1) as f32 * 0.5;
    let mid_y = (min.y + max.y + 1) as f32 * 0.5;
    let mid_z = (min.z + max.z + 1) as f32 * 0.5;

    // ── The shell: a closed body standing in for a volume not to be looked into. Back faces
    // are culled.
    if shell.alpha > 0.0 {
        let shell_center = centre(mid_x, mid_y, mid_z);
        commands.spawn((
            Mesh3d(meshes.add(Cuboid::new(size_x, size_y, size_z).mesh().build())),
            MeshMaterial3d(materials.add(StandardMaterial {
                base_color: shell.into(),
                unlit: true,
                // Opaque once whole, so it occludes and spends no OIT slot.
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

    // What the pointer may reach into is decided only here.
    let lifted = PickVolume {
        min: min + offset,
        max: max + offset,
    };

    // Nothing of the volume survives: block it, since its cells lie inside the parent's
    // bounds. A Match's volume blocks only once its box is closed.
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

    // Outline each surface at its four edges so the volume's twelve edges show (blended
    // surfaces are invisible to the depth cue). `layout_range_to_world` re-normalises
    // min/max, since LAYOUT_SCALE negates Y and Z.
    let (world_lo, world_hi) =
        render::layout_range_to_world((min + offset).as_vec3(), (max + offset).as_vec3(), 0.0);
    let surface = |axis_u: Vec3, axis_v: Vec3| grid::GridMaterial {
        border_min: Vec2::new(world_lo.dot(axis_u), world_lo.dot(axis_v)),
        border_max: Vec2::new(world_hi.dot(axis_u), world_hi.dot(axis_v)),
        border_active: focus.border_active,
        lines_active: focus.lines_active,
        ..grid::GridMaterial::scope_surface(axis_u, axis_v, fade, tone, fog_origin)
    };

    // ── The floor: the lower edge of the last row, so contents stand on it.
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

    // ── The back wall, on the lesser-X side (the bound camera's depth axis).
    let wall_center = centre(min.x as f32, mid_y, mid_z);
    spawn_surface(
        commands,
        tag.as_ref(),
        (
            Mesh3d(
                meshes.add(
                    // `Plane3d::new` takes half sizes; for +X they map to Y and Z.
                    Plane3d::new(Vec3::X, Vec2::new(size_y * 0.5, size_z * 0.5))
                        .mesh()
                        .build(),
                ),
            ),
            // `u` runs along the volume, `v` its rows.
            MeshMaterial3d(materials_grid.add(surface(Vec3::Z, Vec3::Y))),
            Transform::from_xyz(wall_center.x, wall_center.y, wall_center.z),
        ),
    );

    // ── The two Z faces: front at the entry row, back past the last cell.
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

/// Spawn one structural link: a ribbon whose two ends may differ in shape and colour
/// (a cast converts). Carries no `Edge`; nothing picks a link.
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
    // A leaf with no row of its own (sum type, `Pending`) has no strand.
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
/// An anchor the grading did not place answers from the layout with zero opacity, so the
/// strand fades out. `None` only for an anchor the layout does not know.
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

/// Everything an edge is made of, from the two anchors it joins; also draws the draft.
/// `parent` carries `Edge` or `DraftEdge`.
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
    // The row a run settled the source on, applied at both ends.
    let taken = known.at_output(flat_graph, src_id);
    let source_rows = render::drawn_rows(&src_type, taken);

    // A source type with no rows (`Pending` or unresolved): one dashed grey band that stops
    // short of the target, like a mismatched strand.
    if source_rows.is_empty() {
        let short = render::input_cell_near_boundary_world(to_world);
        spawn_pending_ribbon(
            commands,
            meshes,
            materials_edge,
            from_world,
            short,
            // A band at both ends: there is not even a type yet.
            whole_row_end(from_world.y, false),
            whole_row_end(short.y, false),
            Some(parent),
            opacity,
        );
        return;
    }

    let curve = edge::EdgeCurve::from_endpoints(from_world, to_world);

    // A target that constrains nothing is as tall as what arrives, so use that type.
    let tgt_type = infer::anchor_type(flat_graph, tgt_id, function_declarations)
        .or_else(|| infer::incoming_anchor_type(flat_graph, tgt_id, function_declarations));
    let target_rows = tgt_type
        .as_ref()
        .map(|t| render::drawn_rows(t, taken))
        .unwrap_or_default();

    // A graph-level literal on the source turns the leaf into a thin value line.
    let src_graph_value = infer::anchor_literal(flat_graph, src_id, known);
    // The literal the target's rows are drawn with, which may differ from the source's.
    let tgt_graph_value = render::input_anchor_value(flat_graph, tgt_id, known);

    for (k, leaf) in source_rows.iter() {
        // Same row offsets as the anchor strands, so each ribbon meets its strand exactly.
        let y_src = render::leaf_row_offset(*k);
        // The target row that admits this strand, by subsumption (a `1` lands on the `1` row).
        let landing = target_rows
            .iter()
            .find(|(_, target_leaf)| infer::subsumes(target_leaf, leaf));
        let target_row = landing.map(|(idx, _)| *idx);
        // A leaf with no row of its own (sum type, `Pending`) has no strand.
        if edge::leaf_kind_of(leaf).is_none() {
            continue;
        }
        // With no accepting row, the strand keeps its own row and stops at the anchor cell's
        // near boundary; the open half cell shows the mismatch.
        let short_curve;
        let (strand_curve, y_end) = match target_row {
            Some(row) => (&curve, to_world.y + render::leaf_row_offset(row)),
            None => {
                let short = render::input_cell_near_boundary_world(to_world);
                short_curve = edge::EdgeCurve::from_endpoints(from_world, short);
                (&short_curve, short.y + y_src)
            }
        };
        // Line for a value row, band for a type row; a literal arriving at a base-type row
        // widens over the strand's whole length.
        let (leaves_as_line, lands_as_line) = render::strand_ends_as_line(
            leaf,
            src_graph_value.as_deref(),
            landing.map(|(_, target_leaf)| (target_leaf, tgt_graph_value.as_deref())),
        );
        let start = whole_row_end(from_world.y + y_src, leaves_as_line);
        let end = whole_row_end(y_end, lands_as_line);
        let (mesh, arc_total) = edge::build_tapered_ribbon_mesh(strand_curve, &start, &end);
        // One colour end to end, kept for the hop highlight to restore.
        let color = render::strand_color(leaf).to_linear();
        commands.spawn((
            Mesh3d(meshes.add(mesh)),
            MeshMaterial3d(materials_edge.add(edge::EdgeMaterial {
                band_color_start: color,
                band_color_end: color,
                time: 0.0,
                // Usually equal at both ends.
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

/// Spawn one pending ribbon: connected, but the type is not known yet (grey, dashed).
/// `parent` is the edge's root; links pass `None`.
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
    // The same grey as pending anchor bodies.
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

/// A ribbon end claiming a whole leaf row as a band.
fn whole_row_end(row_center_y: f32, as_line: bool) -> edge::RibbonEnd {
    edge::ribbon_end(row_center_y, &infer::RowSpan::FULL, as_line)
}

/// Fan a Match input's rows out onto one arm's declared-type cell, one strand per row the
/// arm describes. A row the arm can never describe gets nothing (non-exhaustive);
/// an undeclared arm or a `Pending` input gets a pending band.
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
    // Leave by the band's far face; the cell centre is where the incoming edge ends.
    let from = render::anchor_body_face_world(in_pos, true);
    // The cell fills its own row, so the taper happens entirely at the anchor end.
    let cell_is_line = declared_leaf
        .as_ref()
        .is_some_and(|leaf| render::leaf_is_drawn_as_line(leaf, declared_value.as_deref()));

    // Every row the cell can take from (an `Integer` arm consumes both rows of `1|2`), with
    // the indices `render::drawn_rows` kept. An undecided anchor still draws its one grey row.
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

        // Both the arriving and the declared type are needed to colour the strand.
        let (Some(anchor_leaf), Some(declared_leaf)) = (anchor_leaf, declared_leaf.as_ref()) else {
            spawn_pending_ribbon(
                commands,
                meshes,
                materials_edge,
                from,
                // A declared-type cell is drawn input-side, so its near face is the cell centre.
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

/// Draw the connections a Match is made of (input to each arm, each branch Output to the
/// output); not edges, so drawn from the structure. Each arm claims a slice of the
/// scrutinee's band (`infer::RowSpan`), so gaps and overlaps stay visible.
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
    // A Match's Patterns live in the same LayoutGraph as the Match, so nesting needs nothing
    // path-aware.
    for walked in state.layout_graph.walk_all() {
        // Graded with the Match; a leg out of an arm starts at the branch Output's grading.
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
        // Read like the Match's own anchor, the run's narrowing included.
        let in_rows = infer::incoming_anchor_type(flat_graph, input_anchor, decls)
            .map(|t| render::drawn_rows(&t, known.at_input(flat_graph, input_anchor)))
            .unwrap_or_default();
        let in_value = infer::incoming_anchor_literal(flat_graph, input_anchor, known);
        if let Some(&in_pos) = anchor_world_positions.get(input_anchor) {
            for pattern_id in patterns {
                // An undeclared arm still gets a pending band.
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
        // Empty while the Match output is `Pending`; settled branches still draw, aimed at the
        // anchor's own row.
        let out_rows = render::drawn_rows(
            &infer::anchor_type(flat_graph, output_anchor, decls).unwrap_or(infer::EType::Pending),
            known.at_output(flat_graph, output_anchor),
        );
        let Some(&out_pos) = anchor_world_positions.get(output_anchor) else {
            continue;
        };
        for pattern_id in patterns {
            // Everything resolves through the flattened graph; no layout traversal needed.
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
            // Leaves at the branch Output's grading and arrives at the Match's.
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
            // Arrive at the output band's near face.
            let to = render::anchor_body_face_world(out_pos, false);

            // Nothing (settled) wired into the branch Output: a pending band.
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
                // The output is undecided: aim at the anchor's own row, in the branch's own colour.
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
                        whole_row_end(out_pos.y, as_line),
                        opacity,
                    );
                    continue;
                }
                for (row, out_leaf) in out_rows.iter() {
                    // This branch claims its share of the output row (`true` + `false` cover Bool).
                    let Some(span) = infer::claimed_span(out_leaf, leaf) else {
                        continue;
                    };
                    let start = edge::ribbon_end(
                        output_pos.y + render::leaf_row_offset(*k),
                        &span,
                        render::leaf_is_drawn_as_line(leaf, output_value.as_deref()),
                    );
                    // The Match output is a line only where its type says so (e.g. after a run).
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

/// Draw the connections a TypeCast is made of: input → target cell for the share that
/// converts, input → `none` for the share that cannot (`infer::cast_row_split`), and
/// target cell → output when the output has a `none` row and something reached the target.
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
        // Every leg of a cast is graded with the cast.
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
        // Read like the cast's own input anchor.
        let in_rows = infer::incoming_anchor_type(flat_graph, input_anchor, decls)
            .map(|t| render::drawn_rows(&t, known.at_input(flat_graph, input_anchor)))
            .unwrap_or_default();
        let in_value = infer::incoming_anchor_literal(flat_graph, input_anchor, known);

        let target_leaf = r#type.as_ref().map(infer::from_model_type);
        let target_value = r#type.as_ref().and_then(layout::value_of_etype);
        // The cell fills its own row, so the taper happens entirely at the anchor end.
        let cell_is_line = target_leaf
            .as_ref()
            .is_some_and(|leaf| render::leaf_is_drawn_as_line(leaf, target_value.as_deref()));

        // Options, not `continue`: a total cast has no `none` row but still draws.
        let out_pos = anchor_world_positions.get(output_anchor).copied();
        let out_rows = render::drawn_rows(
            &infer::anchor_type(flat_graph, output_anchor, decls).unwrap_or(infer::EType::Pending),
            known.at_output(flat_graph, output_anchor),
        );
        let out_value = infer::anchor_literal(flat_graph, output_anchor, known);
        // The row index `none` still owns; absent after a run took the happy path.
        let none_row = out_rows
            .iter()
            .find(|(_, leaf)| matches!(leaf, infer::EType::None))
            .map(|(row, _)| *row);

        // Leave by the band's far face; the cell centre is where the incoming edge ends.
        let from = render::anchor_body_face_world(in_pos, true);
        let mut reaches_target = false;

        // Rows keep their own indices; an undecided anchor still draws its one grey row.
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

            // Both the arriving type and a chosen target are needed to divide the row.
            let (Some(anchor_leaf), Some(target_leaf)) = (anchor_leaf, target_leaf.as_ref()) else {
                spawn_pending_ribbon(
                    commands,
                    meshes,
                    materials_edge,
                    from,
                    // A declared-type cell is drawn input-side; its near face is the cell centre.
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

            // ── The share that cannot, reaching the `none` ── (absent for a total cast)
            let (Some(span), Some(none_row), Some(out_pos)) = (to_none, none_row, out_pos) else {
                continue;
            };
            spawn_link_ribbon(
                commands,
                meshes,
                materials_edge,
                // Leaves as the value it was, arrives as `none`.
                anchor_leaf,
                &infer::EType::None,
                from,
                // Arrive at the output band's near face, in front of it.
                render::anchor_body_face_world(out_pos, false),
                edge::ribbon_end(row_y, &span, row_is_line),
                // `none` is always a line.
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
        // Cannot fail given `reaches_target`, but a picture is not worth a panic.
        let Some(target_leaf) = target_leaf.as_ref() else {
            continue;
        };
        // Leave by the band's far face, arrive at the output's near one.
        let from = render::anchor_body_face_world(band_pos, true);
        let to = render::anchor_body_face_world(out_pos, false);
        for (row, out_leaf) in out_rows.iter() {
            // Every output row but `none`.
            if matches!(out_leaf, infer::EType::None) {
                continue;
            }
            spawn_link_ribbon(
                commands,
                meshes,
                materials_edge,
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

/// Spawn one stack of strands: per leaf, the band and its type letter, or the line and
/// its value when the leaf carries a literal. Also used for a Pattern's band.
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
        // The orthographic view box reaches behind the camera, so test the side explicitly.
        let offset = label.world_pos - cam_gt.translation();
        let in_front = cam_gt.forward().dot(offset) > 0.0;
        let screen = camera.world_to_viewport(cam_gt, label.world_pos);
        if let (true, Ok(screen_pos)) = (in_front, screen) {
            let size = computed.size();
            // Y centres the box on the point; X hangs the edge the label asked for.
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

/// Offset of the hovered address from the cursor, in logical pixels.
const HOVER_ADDRESS_OFFSET: Vec2 = Vec2::new(16.0, 16.0);

/// The address of the cell under the pointer, shown beside the cursor (not the cell, which
/// barely moves on screen when stepping in depth).
#[derive(Component)]
struct HoverAddress;

fn spawn_hover_address(mut commands: Commands, ui_font: Res<UiFont>) {
    commands.spawn((
        Text::new(""),
        text_font(&ui_font.0, 12.0),
        // Same ink as the panel's `Absolute:` line.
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

/// Follow the cursor with the hovered cell's address, flipping sides at the window edge.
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

    // Only on a change: writing `Text` triggers a relayout.
    let next = cell_text(cell);
    if text.0 != next {
        text.0 = next;
    }

    // `ComputedNode` is in physical pixels; the cursor and `Node` in logical ones.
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
    // Hidden only in screenshot mode, so it writes its own `display` instead of wearing
    // `EditorChrome`.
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
    // Unsmoothed frame time in ms, to reveal stutter.
    let ms = diagnostics
        .get(&FrameTimeDiagnosticsPlugin::FRAME_TIME)
        .and_then(|d| d.value());
    text.0 = match (fps, ms) {
        (Some(f), Some(t)) => format!("{f:.0} fps · {t:.1}ms"),
        (Some(f), None) => format!("{f:.0} fps"),
        _ => "-- fps".into(),
    };
}

/// How many diagnostic rows are on screen at once (worst first; the rest is counted).
const DIAGNOSTIC_ROWS: usize = 6;

/// Everything wrong with the graph as it stands, recomputed whenever it moves.
#[derive(Resource, Default)]
struct Diagnostics(Vec<lint::Diagnostic>);

impl Diagnostics {
    fn count(&self, severity: lint::Severity) -> usize {
        self.0.iter().filter(|d| d.severity == severity).count()
    }

    /// Whether a run may start: true iff any diagnostic is an `Error`.
    fn blocking(&self) -> bool {
        self.count(lint::Severity::Error) > 0
    }
}

/// Whether the list is unfolded. Only clicks write it, except `▶` on a graph that will
/// not run, which opens it.
#[derive(Resource)]
struct DiagnosticsOpen(bool);

impl Default for DiagnosticsOpen {
    fn default() -> Self {
        Self(true)
    }
}

#[derive(Component)]
struct DiagnosticsPanel;

/// A start refused by the graph's errors, being signalled: the list and the EVALUATE
/// segment blink together. `None` while quiet; a second refusal restarts it.
#[derive(Resource, Default)]
struct DiagnosticsAlarm {
    since: Option<f32>,
}

/// Refusals that are neither keys nor errors (e.g. a shove with no room), shown as lines
/// on the run panel's roof that fade by themselves.
#[derive(Resource, Default)]
struct Notices {
    entries: Vec<Notice>,
    next_id: u64,
}

struct Notice {
    id: u64,
    text: String,
    /// How many times in a row it was said; repeats collapse into one line.
    count: u32,
    /// When it was first shown, stamped by `sync_notices`; a repeat restarts it.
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
        // Drop the oldest past `NOTICE_MAX`.
        if self.entries.len() > NOTICE_MAX {
            let excess = self.entries.len() - NOTICE_MAX;
            self.entries.drain(..excess);
        }
    }
}

/// How long a notice stands in total, fade included.
const NOTICE_LIFETIME_SECONDS: f32 = 20.0;
const NOTICE_FADE_SECONDS: f32 = 6.0;
const NOTICE_MAX: usize = 5;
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

/// Opacity at this age: whole until the fade, then down to zero at the end of its lifetime.
fn notice_alpha(age: f32) -> f32 {
    ((NOTICE_LIFETIME_SECONDS - age) / NOTICE_FADE_SECONDS).clamp(0.0, 1.0)
}

/// The notices' only writer: stamps new ones, drops old ones, and fades each by age.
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
    // The column is packed to its foot, so the newest stands lowest.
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

/// The run panel's own fill, so the notices read as belonging to it.
const NOTICE_FILL: Color = Color::srgba(0.10, 0.10, 0.16, 0.9);

/// A notice's line, with the count when it was said more than once.
fn notice_text(notice: &Notice) -> String {
    if notice.count > 1 {
        format!("{} (\u{00d7}{})", notice.text, notice.count)
    } else {
        notice.text.clone()
    }
}

/// How many times the list blinks, and how long one blink is.
const ALARM_BLINKS: u32 = 3;
const ALARM_PERIOD_SECONDS: f32 = 0.3;

/// Whether a start asked for now would be refused for the graph's errors.
fn start_refused(eval: &EvalState, diagnostics: &Diagnostics) -> bool {
    matches!(eval.phase, EvalPhase::Idle) && diagnostics.blocking()
}

/// Whether the alarm is on the lit half of a blink at `now`; shared so both blink together.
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

/// The alarm's only writer of the box border and the list fill; writes only on change.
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

/// On every row and heading the diagnostics panel rebuilds, so its sweep reaches nothing else.
#[derive(Component)]
struct DiagnosticsEntity;

#[derive(Component)]
struct DiagnosticsHeader;

/// The cell a row points at; only rows that have one carry it.
#[derive(Component)]
struct DiagnosticTarget(IVec3);

#[derive(Default, PartialEq, Eq, Clone)]
struct DiagnosticsFingerprint {
    rows: Vec<(lint::Diagnostic, Option<IVec3>)>,
    open: bool,
}

/// The cell a node stands on, in global caret coordinates; `None` if the layout lacks it.
fn cell_of_node(state: &GraphState, id: &model::node::Id) -> Option<IVec3> {
    let root = state.root_graph();
    let context = root.context_of_node(id)?;
    let local = root.resolve_context(&context).layout_nodes.get(id)?.pos;
    Some(local + root.scope_offset(&context))
}

/// Re-lint the graph whenever it changes (not on mere caret moves).
fn recompute_diagnostics(state: Res<GraphState>, mut diagnostics: ResMut<Diagnostics>) {
    if !state.is_changed() {
        return;
    }
    diagnostics.0 = lint::check(state.root_graph(), &state.function_declarations);
}

/// The colour a severity is drawn in (warning amber is outside the type palette).
fn severity_color(severity: lint::Severity) -> Color {
    match severity {
        lint::Severity::Error => Color::srgb(0.95, 0.30, 0.30),
        lint::Severity::Warning => Color::srgb(0.95, 0.70, 0.25),
        lint::Severity::Note => Color::srgb(0.55, 0.55, 0.65),
    }
}

/// The tallies the heading shows, worst first, each with its severity for colouring.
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

#[allow(clippy::too_many_arguments)]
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
        // The heading stands even when there is nothing under it.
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
                // Same side padding as the rows, so highlights share edges.
                padding: UiRect::axes(Val::Px(4.0), Val::Px(2.0)),
                border_radius: BorderRadius::all(Val::Px(3.0)),
                ..default()
            },
            BackgroundColor(FILL_NONE),
            DiagnosticsEntity,
        ));
        // Only foldable when there is something to fold.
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
        // One span per tally, in its own colour; a span carries its own font.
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
            // Only a row with a cell is a button and lights up. No `HoverInk`: the row's inks
            // carry meaning.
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
                // No marker on children: the sweep only names what hangs directly off the panel.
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

/// The heading folds the list; a row moves the caret to its cell (the camera follows
/// via `trigger_camera_focus_on_selection_change`).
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

/// The editing mode control, centred on the bottom edge: three flush segments reading as
/// one widget. `EditorChrome` sits on the row; `sync_mode_toggles` writes the segments' `display`.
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
            // The read-only stand-in while exploring; `Button` keeps clicks off the grid.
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

/// The panel's top edge, level with the `Relative:` line and clear of the FPS readout.
const WHICH_KEY_TOP: f32 = 56.0;

/// Wide enough for two columns of key and sentence (264 px each).
const WHICH_KEY_WIDTH: f32 = 560.0;

/// Gap between this panel and the run panel below.
const WHICH_KEY_GAP: f32 = 12.0;

/// One text line at 12 px (1.2 line height) plus spacing, rounded up so pages under-fill.
const WHICH_KEY_ROW_HEIGHT: f32 = 17.0;

/// Estimated number of lines a sentence takes beside its key (character count, not word
/// breaks; may be one line off).
fn which_key_lines(says: &str) -> usize {
    let per_line = (WHICH_KEY_SAYS_WIDTH / WHICH_KEY_CHAR_WIDTH) as usize;
    says.chars().count().div_ceil(per_line.max(1)).max(1)
}

/// Break a column into pages of at most `lines` text lines, whole rows only; a row longer
/// than a page gets a page of its own and overruns it.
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
    // A column with nothing to say still needs one page for `tick % pages.len()`.
    if !page.is_empty() || pages.is_empty() {
        pages.push(page);
    }
    pages
}

/// The key column width; `Alt+Shift+jk ↑↓` measures 108 px at 12 px JetBrains Mono.
const WHICH_KEY_KEY_WIDTH: f32 = 112.0;

const WHICH_KEY_COLUMN_WIDTH: f32 = (WHICH_KEY_WIDTH - 20.0 - 12.0) / 2.0;

/// JetBrains Mono sets every glyph on 0.6em, which at 12px is this.
const WHICH_KEY_CHAR_WIDTH: f32 = 7.2;

/// What is left for the sentence after the key column, the gap, and the row padding.
const WHICH_KEY_SAYS_WIDTH: f32 = WHICH_KEY_COLUMN_WIDTH - WHICH_KEY_KEY_WIDTH - 6.0 - 4.0;

/// Panel padding, header, gap and column headings above the first row.
const WHICH_KEY_CHROME_HEIGHT: f32 = 20.0 + 17.0 + 6.0 + 17.0;

/// How long a page stands before the next one comes.
const WHICH_KEY_PAGE_SECONDS: f32 = 5.0;

/// Marker for the panel itself, the parent the rest is rebuilt under.
#[derive(Component)]
struct WhichKeyPanel;

/// Sweep marker, on direct children of the panel only.
#[derive(Component)]
struct WhichKeyEntity;

/// The header, which is also the fold.
#[derive(Component)]
struct WhichKeyHeader;

/// Whether the list is unfolded; open initially, written only by a click on the header.
#[derive(Resource)]
struct WhichKeyOpen(bool);

impl Default for WhichKeyOpen {
    fn default() -> Self {
        Self(true)
    }
}

/// Which page this moment shows; derived from the wall clock so rebuilds keep the rhythm.
fn which_key_page(now: f32) -> usize {
    (now / WHICH_KEY_PAGE_SECONDS) as usize
}

/// The drawn view (rows and page numbers); a rebuild happens only when it differs.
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

/// The right-hand column's upper half: what the keys mean where the caret stands.
/// Folds like the problems list and takes whatever height is left above it.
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
        // Above the run panel; lifted above modals by `sync_which_key_frame`.
        GlobalZIndex(WHICH_KEY_Z),
        // No handler; stops clicks from falling through to the grid.
        Button,
        WhichKeyPanel,
        // Not `EditorChrome`: it stays visible over modals (`sync_which_key_frame`).
    ));
}

/// The panel's layer at rest: above the run panel, below the modals' 50.
const WHICH_KEY_Z: i32 = 10;

/// The panel's layer while a modal stands: above the modal's backdrop.
const WHICH_KEY_OVER_MODAL_Z: i32 = 51;

/// Sole writer of the which-key panel's `display` and `GlobalZIndex`: lifted over modals,
/// hidden in screenshot mode.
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

/// The header folds the list; the rows are a readout.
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

/// Write what the keys mean here, in as many rows as fit. The free height is measured via
/// `ComputedNode`, so it lags a fold of the problems list by a frame.
/// Each column pages on its own.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn sync_which_key(
    mut commands: Commands,
    // One parameter for both: the system is at the sixteen-parameter limit.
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

    // `ComputedNode` is in physical pixels; `Window` and `Node` in logical ones.
    let window_height = windows
        .single()
        .map(|window| window.height())
        .unwrap_or(1080.0);
    let run_height = run_q
        .single()
        .map(|computed| computed.size().y * computed.inverse_scale_factor)
        .unwrap_or(0.0);
    // Notices stand in the space this panel would otherwise reach into.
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
    // At least one line, even on a very short window.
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
    // Ask for the panel before writing the latch, so a missing panel retries next frame.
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
                // Same side padding as the rows, so highlights share edges.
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
                        // Equal halves, so one column never moves the other.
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
                                    // Top-aligned: the key sits beside a sentence's first line.
                                    align_items: AlignItems::FlexStart,
                                    column_gap: Val::Px(6.0),
                                    // A floor, not a ceiling: two-line rows take what they need.
                                    min_height: Val::Px(WHICH_KEY_ROW_HEIGHT),
                                    padding: UiRect::left(Val::Px(4.0)),
                                    ..default()
                                })
                                .with_children(|row| {
                                    row.spawn((
                                        Text::new(key),
                                        text_font(&font, 12.0),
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
                                        // Fixed width so it wraps where `which_key_lines` expects.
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

/// Which half of the blink the given moment falls in; one wall clock for everything
/// that blinks.
fn caret_blink_lit(now: f32) -> bool {
    (now / CARET_BLINK_SECONDS) as i64 % 2 == 0
}

/// Blink the INSERT caret on the wall clock, so rebuilds do not restart the rhythm.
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
/// Recolours the strand itself (an overlay would z-fight); repainted every frame, so it
/// survives rebuilds.
fn paint_edge_hop(
    time: Res<Time>,
    hop: Res<EdgeHop>,
    mut materials_edge: ResMut<Assets<edge::EdgeMaterial>>,
    edges: Query<(&Edge, &Children)>,
    strands: Query<(&EdgeStrand, &MeshMaterial3d<edge::EdgeMaterial>)>,
) {
    let lit = caret_blink_lit(time.elapsed_secs());
    // The caret's white; only the RGB is read, since the strand cuts rather than blends.
    let white = LinearRgba::rgb(
        render::DISPLAY_WHITE,
        render::DISPLAY_WHITE,
        render::DISPLAY_WHITE,
    );
    for (edge, children) in &edges {
        // A grip does not say which way round the edge is stored, so both orders are asked.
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

/// The mode control's only writer: which segment is on, hover, and whether any is offered.
/// INSERT is green, EVALUATE the run's value yellow; the active segment does not hover.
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
    // Exploring replaces the mode control.
    let explore = exploring(&orbit);
    // A refused start blinks EVALUATE in the alarm's red; wins over hover.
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
                // Brighter than NORMAL: INSERT changes the graph.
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

/// The way to the caret as a chain of offsets that sum to the absolute address.
/// A nesting level is two segments: `Match(…)` steps from the Match node into its branch.
/// Unexpected shapes collapse to one segment carrying the whole offset.
fn relative_path_text(state: &GraphState, scope: &CaretScope) -> String {
    let root = state.root_graph();
    let mut parts: Vec<String> = Vec::new();
    for i in 0..scope.path.len() {
        // The outermost frame is the root scope; every one after it is a branch.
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

/// Write both address lines from one walk of the path; only on change.
fn update_address_lines(
    pick: Res<PickState>,
    state: Res<GraphState>,
    mut line_q: Query<(&mut Text, &AddressLine)>,
) {
    let scope = state.scope_of_caret(&pick);
    for (mut text, line) in line_q.iter_mut() {
        let next = match line {
            // A caret inside no scope has no relative path.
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

/// What the pointer is on, as the ordered list of cells along the ray through drawn
/// volumes, empty cells included; the wheel steps back along it.
/// Reads `PickIndex`, so the frame after a rebuild answers against the previous layout.
#[allow(clippy::too_many_arguments)]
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
    // Always drained so no stale gesture is handed over later; scaled like the camera does.
    let mut scrolled = 0.0;
    for ev in wheel.read() {
        scrolled += match ev.unit {
            bevy::input::mouse::MouseScrollUnit::Line => ev.y * 1.2,
            bevy::input::mouse::MouseScrollUnit::Pixel => ev.y * 0.01,
        };
    }
    // The wheel belongs to the camera under Ctrl and in `Explore`; drop the accumulator.
    let camera_has_wheel = exploring(&orbit)
        || keys.pressed(KeyCode::ControlLeft)
        || keys.pressed(KeyCode::ControlRight);
    if camera_has_wheel {
        *wheel_acc = 0.0;
    } else {
        *wheel_acc += scrolled;
    }

    // A modal owns the screen.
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

    // Over any UI element: no hover, no click-to-select.
    let over_ui = ui_interactions
        .iter()
        .any(|i| matches!(*i, Interaction::Hovered | Interaction::Pressed));

    // Moving the mouse resets the wheel step (half a pixel ignores float noise).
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
        // After the list: the offset's range depends on its length.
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
            // The cell that was pointed at, not the origin of the node on it. No clamp: every
            // candidate is inside a drawn volume. Read out first, since `active` borrows `pick`.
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

/// The ordered candidate list for one ray: the walk orders it and adds empty cells, the
/// plane tests say which cells a tile addresses.
fn ray_candidates(ray: &bevy::math::Ray3d, index: &PickIndex) -> Vec<PickCandidate> {
    let Some(bounds) = index.bounds() else {
        return Vec::new();
    };
    let origin = render::world_to_layout(ray.origin);
    // `LAYOUT_SCALE` only flips signs, so ray parameters carry over exactly.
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

    // Gathered as a set: looking down, the walk reaches a floor cell before the plane hit.
    let surfaces: std::collections::HashSet<IVec3> = index
        .volumes
        .iter()
        .flat_map(|volume| ray_surface_hits(origin, direction, volume))
        .collect();

    // The walk alone orders the list.
    let mut seen = std::collections::HashSet::<IVec3>::new();
    let mut out = Vec::new();
    for (_, cell) in ray_cell_walk(origin, direction, enter.max(0.0), exit) {
        // Nested volumes can yield the same cell twice.
        if !seen.insert(cell) {
            continue;
        }
        if index.is_blocked(cell) {
            continue;
        }
        let kind = match index.occupants.get(&cell) {
            Some(kind) => kind.clone(),
            None if surfaces.contains(&cell) => PickKind::Surface,
            // An empty cell counts only inside a drawn volume.
            None if index.is_drawn(cell) => PickKind::Empty,
            None => continue,
        };
        out.push(PickCandidate { cell, kind });
    }
    out
}

/// Lift the node the caret stands on out of the picture (selection only, not hover).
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
    // Same rule as the spawn pass, kept in step between rebuilds; nothing is marked in
    // screenshot mode. Scope surfaces only.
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
        // Same rule as the grey caret: a pointer icon only where something was drawn.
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
    // Enter unfocuses as well as Escape, so the graph regains `hjkl`; in a modal Enter
    // answers the modal instead.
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

        *border = BorderColor::all(if input.focused {
            Color::srgb(0.133, 0.827, 0.933) // cyan when focused
        } else {
            Color::srgb(0.12, 0.12, 0.24)
        });
    }
}

/// Keep the prompt standing on the property the caret addresses (opening on its value),
/// and unmake an unfinished node the caret moved off. Re-seeds only when the mode or
/// the target changes, so typing is safe.
#[allow(clippy::too_many_arguments)]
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

    // Walking away from an unfinished node (only possible by click in INSERT) cancels it,
    // like Escape but leaving the caret where it was put. Any cell of the node counts as on it.
    let pending_here = match &pending.0 {
        Some(edit) => addressed_cell(&state, &pick).is_some_and(|(id, _)| id == edit.node),
        None => false,
    };
    // Not while read-only: this is the one mutation no input asks for directly.
    if !pending_here && !exploring(&orbit) {
        if let Some(edit) = pending.0.take() {
            if remove_node(&mut state, &edit.node) {
                rebuild.0 = true;
                // Removal re-settles the layout, so ask again.
                target = insert_target(&state, &pick);
            }
        }
    }
    *last = Some((*mode, target.clone()));

    // A caret draft ends when the caret moves somewhere the draft did not put it.
    let holds_caret = draft_holds_caret(&state, &pick, &draft);
    if !holds_caret
        && matches!(&draft.active, Some(aimed) if !matches!(aimed.aim, DraftAim::Pointer))
    {
        draft.active = None;
        rebuild.0 = true;
    }

    match (*mode, &target) {
        (EditorMode::Insert, InsertTarget::Edit(id, edit)) => {
            // A freshly built node opens on the empty string.
            prompt.set_text(property_text(&state, id, edit));
            reselect(&mut prompt, &state, &pick);
        }
        // An anchor opens a draft, unless the caret is just following the aim it holds.
        (EditorMode::Insert, InsertTarget::Connect(anchor)) if !holds_caret => {
            prompt.clear();
            let grading = caret_grading(&state, &pick, &clipping);
            draft.active = open_caret_draft(&state, &grading, anchor, pick.selected_pos);
            // Put the caret on the far end right away: while aiming, the caret is the far end.
            if let Some(aimed) = draft.active.as_ref() {
                follow_draft_target(&state, &mut pick, aimed);
            }
            rebuild.0 = true;
        }
        // Create prompts and NORMAL start empty.
        _ => prompt.clear(),
    }
}

fn text_input_keyboard(
    mut input_q: Query<(&mut TextInput, &Children), With<TextInputBox>>,
    mut text_q: Query<&mut Text, With<TextInputDisplay>>,
    mut key_events: MessageReader<KeyboardInput>,
) {
    // Read once outside the field loop, so the key that gave focus is not typed into the
    // field and one field cannot starve another.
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

        // Outside the focus test so a field that lost focus loses its cursor bar; guarded to
        // avoid dirtying every text node each frame.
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

/// Start a camera focus tween when `PickState::selected_pos` changes. The first
/// observation only records it; `setup_scene` already aimed the camera.
fn trigger_camera_focus_on_selection_change(
    pick: Res<PickState>,
    orbit: Res<camera::OrbitCamera>,
    mut tween: ResMut<camera::CameraTween>,
    mut last_selection: Local<Option<IVec3>>,
) {
    let current = pick.selected_pos;
    if *last_selection != Some(current) {
        if last_selection.is_some() {
            tween.focus_on(&orbit, render::cell_center_world(current));
        }
        *last_selection = Some(current);
    }
}

/// True while a modal or its text field owns the keyboard; the graph's keys stay out of
/// the way then.
fn keyboard_captured(text_inputs: &Query<&TextInput>, eval: &EvalState) -> bool {
    modal_is_open(eval) || text_inputs.iter().any(|input| input.focused)
}

/// Whether either `Alt` is down, turning the six navigation keys into wiring hops.
fn alt_held(keys: &ButtonInput<KeyCode>) -> bool {
    keys.pressed(KeyCode::AltLeft) || keys.pressed(KeyCode::AltRight)
}

/// Apply a room-making insert and let the caret ride it; `None` if the layout refuses
/// (it would cut a node in half).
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

/// The editor's own keys in one pass (mode switch, room-makers, draft aiming, prompt), so
/// the `i` that enters INSERT is not also typed. Keys come from `logical_key`
/// (layout-aware); while something else owns the keyboard the batch is drained.
#[allow(clippy::too_many_arguments)]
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
    // While `Alt` is down the keys belong to `handle_edge_hop_keys`.
    let aiming = alt_held(&keys);

    for ev in key_events.read() {
        if ev.state != bevy::input::ButtonState::Pressed {
            continue;
        }
        if captured || aiming {
            // A modal or `Alt` owns the keyboard; drain the batch.
            continue;
        }
        // Context per message: a key changes what the next one means (`"`, a first letter, `i`).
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
        // Whether a row may repeat is the table's; only the message knows it is a repeat.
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
                    // A placeholder went with it; the rest of the batch is stale.
                    break;
                }
            }
            // The panel's rows and the caret are one address, so walking one walks the other.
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
                    // The caret is a scene entity.
                    rebuild.0 = true;
                    // The rest of the batch was meant for the old cell.
                    break;
                }
            }
            // No `break`: the rest of the batch resolves against the new INSERT.
            keymap::Action::EnterInsert => {
                prompt.clear();
                *mode = EditorMode::Insert;
                rebuild.0 = true;
            }
            // NORMAL's only edit; in INSERT the same key is the prompt's forward delete.
            keymap::Action::DeleteNode => {
                if delete_node_at_caret(&mut state, &pick) {
                    rebuild.0 = true;
                    // The rest of the batch is stale.
                    break;
                }
            }
            // Whether or not an edge was made, the anchor has had its answer.
            keymap::Action::CommitDraft => {
                if let Some(info) = draft.active.take() {
                    commit_draft(&mut state, &info);
                    // Back to the anchor the edge began at, not its old cell (the re-settle may
                    // have moved it); the remembered cell is only a fallback.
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
            // Direction from `caret_delta`, shared with the caret.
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
                // From the far end, or from the anchor while aimed at nothing.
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
                    // The caret follows the far end.
                    follow_draft_target(&state, &mut pick, info);
                    rebuild.0 = true;
                    // The rest of the batch was meant for a different aim.
                    break;
                }
            }
            // A character, or a space where the table decided it is one (property cell,
            // open quote).
            keymap::Action::PromptWrite => {
                let written = match &ev.logical_key {
                    bevy::input::keyboard::Key::Space => " ",
                    bevy::input::keyboard::Key::Character(s) => s.as_str(),
                    _ => continue,
                };
                prompt.insert_str(written);
                reselect(&mut prompt, &state, &pick);
            }
            // Emptying the text drops the highlight, giving `Return` back to the room-makers.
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
            // The list claims Up/Down; Left/Right move in the text.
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
            // The room-makers; where they are allowed is the table's.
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
                    // Inside a Match the row opens in the arm stack and grows the Match's
                    // footprint; outside, it is the scope's row.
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
            // Only where a row is lit; `commit_outcome` decides what follows.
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
            // Answered by `handle_arrow_keys` and `handle_edge_hop_keys`; fall through.
            keymap::Action::CaretStep | keymap::Action::ShoveNode | keymap::Action::Hop => {}
            // Answered by `handle_eval_keys` (this system is at the parameter limit). Steps fall
            // through; mode changes break.
            keymap::Action::StepNext | keymap::Action::StepBack | keymap::Action::StepToStart => {}
            keymap::Action::EnterEvaluate
            | keymap::Action::RunToEnd
            | keymap::Action::LeaveEvaluate => break,
            // Answered by `handle_modal_keys`; unreachable here.
            keymap::Action::FieldStep
            | keymap::Action::SubmitValues
            | keymap::Action::CloseModal
            | keymap::Action::DiscardGraph
            | keymap::Action::ExampleStep(_)
            | keymap::Action::LoadExample => {}
        }
    }
}

/// EVALUATE's keys and the two that lead into it from NORMAL; each arm calls what the
/// matching button calls. A refused start also sets the list blinking.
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
        // Inside the loop: a failing step opens the error modal, which owns the rest of the batch.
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
            _ => {}
        }
    }
}

/// A run started from INSERT leaves INSERT first, as `Escape` would, so `EditorMode`
/// holds NORMAL during a run. The values modal counts as on the way.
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

/// What a keyboard draft opens on: an input's existing source if allowed, else the nearest
/// candidate by address.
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
    // The existing edge, only if the rule still allows it (a move may have made it invalid).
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

/// Put the caret on the draft's far end (so the camera follows), unless it lies outside
/// the program's volume. A Tunnel's input cell counts as inside.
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

/// Whether the caret stands on either end of the draft; anything else means the user
/// moved it, which tears the draft down.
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

/// The nearest anchor from the current target whose offset leans furthest along
/// `direction` (90° cones that tile space; boundary cases belong to both). No wrap.
fn step_draft_target(
    candidates: &[(model::anchor::Id, IVec3)],
    from: IVec3,
    direction: IVec3,
) -> Option<model::anchor::Id> {
    candidates
        .iter()
        .filter_map(|(id, cell)| {
            let delta = *cell - from;
            // The offset's component along the unit axis.
            let along = delta.dot(direction);
            if along <= 0 || along < delta.abs().max_element() {
                return None;
            }
            // Nearest first, then the most aligned.
            let sideways = (delta - direction * along).length_squared();
            Some((delta.length_squared(), sideways, id))
        })
        // `min_by_key` keeps the first minimum and candidates come in address order, so ties
        // are stable.
        .min_by_key(|(distance, sideways, _)| (*distance, *sideways))
        .map(|(_, _, id)| id.clone())
}

/// Direction of each key in layout coordinates, by vim letter (`+Y` renders downward, `+Z`
/// runs Input to Output). Shared by the caret and draft aiming.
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

/// The vim letter a key stands for; `hjkl` by produced character (layout-aware), arrows
/// folded onto the same four.
fn nav_letter(key: &bevy::input::keyboard::Key) -> Option<char> {
    match key {
        bevy::input::keyboard::Key::ArrowUp => Some('k'),
        bevy::input::keyboard::Key::ArrowDown => Some('j'),
        bevy::input::keyboard::Key::ArrowLeft => Some('h'),
        bevy::input::keyboard::Key::ArrowRight => Some('l'),
        bevy::input::keyboard::Key::Character(s) => {
            let mut chars = s.chars();
            // Shift reports uppercase; the shifted meaning comes from the modifier.
            let c = chars.next()?.to_ascii_lowercase();
            (chars.next().is_none() && matches!(c, 'h' | 'j' | 'k' | 'l')).then_some(c)
        }
        _ => None,
    }
}

/// Let go of an armed shove on any key except the six under `Ctrl` (those are
/// `handle_arrow_keys`') and bare `Ctrl`/`Shift`.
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

/// Caret navigation in NORMAL: arrow keys and `hjkl`. Whether a key may act is
/// `keymap::resolve`'s; which way it points is `caret_delta`'s.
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
    // INSERT freezes the caret; a captured keyboard also blocks the arrows (they come from
    // `ButtonInput`, not the message). Letters are drained so they don't fire later.
    if *mode == EditorMode::Insert || keyboard_captured(&text_inputs, &eval) {
        key_events.clear();
        return;
    }
    // `Alt` gives the six keys to `handle_edge_hop_keys`. No `clear()`: each reader has its
    // own cursor.
    if alt_held(&keys) {
        return;
    }
    let mods = keymap::Mods {
        shift: keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight),
        ctrl: keys.pressed(KeyCode::ControlLeft) || keys.pressed(KeyCode::ControlRight),
    };

    // `hjkl` alongside the arrows via `nav_letter`; repeats dropped so a held key steps once.
    let letter = key_events
        .read()
        .filter(|ev| ev.state == bevy::input::ButtonState::Pressed && !ev.repeat)
        .find(|ev| {
            matches!(ev.logical_key, bevy::input::keyboard::Key::Character(_))
                && nav_letter(&ev.logical_key).is_some()
        })
        .map(|ev| ev.logical_key.clone());

    // Arrows carry no key for the table, so name the one the press stands for.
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
    // `Alt` is off here, so the context is NORMAL's or EVALUATE's.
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
        // Other actions belong to other systems.
        _ => return,
    };
    // An armed shove is answered by this key: the same shove forces it, anything else
    // lets go.
    let armed = pick.armed_shove.take();
    let Some(delta) = nav_letter(&struck).and_then(|dir| caret_delta(dir, mods.shift)) else {
        return;
    };

    if shoving {
        // Move the node under the caret and keep the caret on it; the effective position may
        // differ from `selected + delta` when the move jumped over a match.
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
            // A volume face refused the shove before any settle; just show the reason.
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
            // A move may neither widen the scope nor turn an edge backwards; either puts it back.
            // A Z-order refusal is armed so the same key forces it (unless already forced).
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
            // May differ from `local + delta` when the move jumped a match footprint.
            pick.selected_pos = effective_local + scope_origin;
            rebuild.0 = true;
        }
    } else {
        // Plain move; a move against a volume face is no move.
        let target = state
            .root_graph()
            .clamp_to_volume(pick.selected_pos + delta);
        if target != pick.selected_pos {
            pick.selected_pos = target;
            rebuild.0 = true;
        }
    }
}

/// The anchor the caret stands on and which of its rows (one cell per leaf type).
/// Matched against the anchor's cell list so a Tunnel's input is found too.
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

/// The rows an anchor draws, with the row index each owns (the renderer's answer, so a
/// hop lands where its strand does). Never narrowed: `Alt` is not offered during a run.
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

/// The leaf type one row of an anchor carries.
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

/// Which row of `anchor` admits `leaf` by subsumption, the rule the ribbons use.
/// `None` where the ribbon draws a gap; callers then fall back to the first row.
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

/// The inverse of `admitting_row`: which row of `from` lands on row `row` of `to`.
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

/// Whether the anchor's scope is closed over by the grading.
fn anchor_is_hidden(
    root: &layout::LayoutGraph,
    grading: &lod::Lod,
    anchor: &model::anchor::Id,
) -> bool {
    root.try_layout_anchor(anchor)
        .and_then(|layout_anchor| root.context_of_node(&layout_anchor.node_id))
        .is_none_or(|context| grading.hidden(&context))
}

/// Every anchor an edge reaches from `anchor`, with its cell, in address order.
/// An output may feed many consumers; an input has at most one incoming edge.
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

/// Every drawn anchor the caret could be put on, with its cell; used by `Alt` off-anchor.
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

/// Put the caret on one row of an anchor (first row if missing); no move outside the
/// caret's volume.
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

/// The candidate a fresh grip opens on: the first whose far end carries the caret's type,
/// else the first.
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

/// The candidate one step on from `current`, wrapping; for consumers that differ only
/// in depth.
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

/// Walking the wiring: `Alt` + the nav keys move the caret along edges rather than cells.
/// Held alone, `Alt` highlights the edge the next key would take; nothing is changed.
/// `h`/`l` hop against/along the flow, `k`/`j` step between a call's inputs or pick
/// among an output's edges. Off any anchor, `Alt` reaches for the nearest one.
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
    // INSERT, a modal or a focused field each release the grip.
    let held = alt_held(&keys);
    if !held || *mode != EditorMode::Normal || keyboard_captured(&text_inputs, &eval) {
        if hop.from.is_some() {
            hop.release();
        }
        key_events.clear();
        return;
    }
    let shift = keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight);

    // Drained every frame the guard lets through. Repeats dropped; arrows too, since `Alt`
    // plus a letter may report a different character.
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
    // The table only decides whether the keyboard is the wiring's; the hop is worked out
    // below. `None` (no key struck) is a preview request.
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
    // The grip is re-taken whenever the caret comes to rest elsewhere; only `to` is a choice.
    let (anchor, row) = match &here {
        Some((anchor, row)) => (Some(anchor.clone()), *row),
        None => (None, 0),
    };
    let regrip = hop.from != anchor || hop.row != row;
    // Nothing moved and no key struck: the grip stands.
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

    // Not on an anchor: reach for the nearest one the key points at.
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
        // `h`/`l` along the wiring; their meaning depends on which end of the node the caret is
        // at. `Shift` is refused.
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
                    // Back along the strand: the producer row that lands here.
                    row_landing_on(&flat_graph, function_declarations, &target, &anchor, row)
                };
                land_caret_on(&state, &mut pick, &mut rebuild, &target, landing);
            } else {
                // Through the node to its anchor at the other end; the input is chosen by type.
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
                // Which of the edges leaving here is pointed at; the caret does not move.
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
                // Between the inputs of one call, along +X in parameter order.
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

/// Mark the anchor the pointer is on, read straight off the cell pick, for
/// `drag_start_system` to open a draft from.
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

/// Whether an edge may be offered between these two anchors: not itself, output meets
/// input, two different nodes, scope rule (`connection_allowed`), no cycle, consumer
/// behind producer in Z. Already-joined pairs are allowed (the commit treats them as a
/// no-op). `flat` is the root's flattened graph.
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
        // An anchor no layout holds cannot be drawn to.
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

/// Every drawn anchor a draft from `source` may reach, with the cell each stands on.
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
    // Ordered by address so ties resolve the same way every frame.
    out.sort_by(|(a_id, a), (b_id, b)| (a.x, a.y, a.z, a_id).cmp(&(b.x, b.y, b.z, b_id)));
    out
}

/// The grading the scene was last drawn with; the one place a `Lod` is built.
fn caret_grading(state: &GraphState, pick: &PickState, clipping: &lod::Clipping) -> lod::Lod {
    lod::Lod::new(
        graded_caret_path(state, pick),
        clipping.0,
        state.root_graph().arm_matches(),
    )
}

/// The volume the grading measures from: the caret's scope, extended by the Match whose
/// envelope the caret stands in. Only the grading reads this.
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

/// Make the edge the draft stands for. Returns whether the graph changed.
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

/// Join `source` to `target`, in either order; returns whether the graph changed.
/// The one place that orients edges output → input, and re-checks every condition.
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
    // Orient as stored; exactly one of the two is the producer.
    let (from, to) = if source_is_output {
        (source.clone(), target_id)
    } else {
        (target_id, source.clone())
    };
    // Already joined: a no-op, so nothing re-settles.
    if anchors_already_connected(state.root_graph(), &from, &to) {
        return false;
    }
    // `plus_edge` enforces the rules itself.
    let Some(updated) = state.root_graph().plus_edge(from, to) else {
        return false;
    };
    *state.root_graph_mut() = updated;
    // A new edge can grow the target's anchor, which changes its footprint.
    state.resettle();
    true
}

/// Whether the ray passes through one of the cells the draft began on (slab test in
/// layout space).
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

/// Backstop against a degenerate direction stepping forever.
const MAX_WALK_STEPS: usize = 512;

/// Every cell the ray crosses between `t0` and `t1`, front to back, with its entry
/// parameter (Amanatides–Woo in layout space; empty cells included).
fn ray_cell_walk(origin: Vec3, direction: Vec3, t0: f32, t1: f32) -> Vec<(f32, IVec3)> {
    let mut out = Vec::new();
    // Nudge past the face so the first `floor` is unambiguous.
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

/// Where the ray meets the bounding planes a volume draws, as the cell each tile addresses.
/// Analytic rather than from the walk, which reaches a floor cell before its plane;
/// mirrors `spawn_volume_surfaces`.
fn ray_surface_hits(origin: Vec3, direction: Vec3, volume: &PickVolume) -> Vec<IVec3> {
    let mut out = Vec::new();
    // The volume spans [min, max+1]; a tile's free coordinates must land inside.
    let lo = volume.min.as_vec3();
    let hi = volume.max.as_vec3() + Vec3::ONE;
    // A hit exactly on the far edge floors to one past the last cell.
    let clamp_cell = |v: f32, min: i32, max: i32| (v.floor() as i32).clamp(min, max);

    // (pinned axis, its coordinate, the cell coordinate on that axis): floor, back wall,
    // near Z face, far Z face.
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

/// The ray-parameter span inside the box, in layout space; `None` if it never is.
/// Both ends may be negative; callers clamp.
fn ray_box_span(origin: Vec3, direction: Vec3, min: Vec3, max: Vec3) -> Option<(f32, f32)> {
    let mut near = f32::NEG_INFINITY;
    let mut far = f32::INFINITY;
    for axis in 0..3 {
        let o = origin[axis];
        let d = direction[axis];
        if d.abs() < 1e-6 {
            // Parallel to this pair of faces: always between them or never.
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

/// A press on an anchor opens a draft there, overruling a caret draft and leaving INSERT.
/// Guarded against modals too, whose backdrop is not a `Button`.
#[allow(clippy::too_many_arguments)]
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
    // Only an anchor of a node not laid out at all has no cells.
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

/// Aim the pointer's draft at the nearest reachable anchor on screen, with no radius.
#[allow(clippy::too_many_arguments)]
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

    // Nothing is proposed while the ray still meets the source cells, so a release there
    // makes nothing.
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
        // Under the orthographic projection a point behind the camera still projects.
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
        if closest.as_ref().is_none_or(|(_, best)| distance < *best) {
            closest = Some((anchor_id, distance));
        }
    }

    let target = closest.map(|(id, _)| id);
    // Rebuild only when the target changes.
    if target != info.target_anchor_id {
        info.target_anchor_id = target;
        rebuild.0 = true;
    }
}

/// True if this edge (already in stored direction) already stands; reconnecting it
/// would be a no-op.
fn anchors_already_connected(
    layout_graph: &layout::LayoutGraph,
    from: &model::anchor::Id,
    to: &model::anchor::Id,
) -> bool {
    layout_graph.graph.incoming_edge.get(to) == Some(from)
}

/// Whether an edge may join these two anchors. Within one scope anything goes; across
/// scopes only an output of the immediately enclosing graph into a Tunnel's input.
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

    // The target decides which rule applies; only a Tunnel's input has its own.
    let target_is_tunnel_input = matches!(
        root.find_node_graph(&target_node_id)
            .and_then(|g| g.graph.nodes.get(&target_node_id)),
        Some(model::node::ENode::Tunnel { input_anchor, .. }) if input_anchor == target
    );

    if target_is_tunnel_input {
        // Exactly one scope out. This is the only way in, so it must answer before the
        // same-scope case.
        return target_path.len() == source_path.len() + 1
            && target_path[..source_path.len()] == source_path[..];
    }

    source_path == target_path
}

/// End the pointer's draft: release commits, right button cancels. A release on the
/// source cells has no target and makes nothing.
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
    // The draft is gone either way.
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
                // Both fill `PersistentAssets` before the first spawn pass.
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
                // Last: reads the OIT settings the camera above puts there.
                log_oit_budget,
            )
                .chain(),
        )
        .add_systems(
            Update,
            (
                (
                    (
                        // First, so `rebuild_scene` restores the caret in the same frame.
                        end_screenshot_mode,
                        handle_mode_toggle,
                        handle_insert_prompt_click,
                        handle_new_button,
                        handle_examples_button,
                        sync_chrome_buttons,
                        // In this chain so the fresh graph shows in the same frame.
                        handle_confirm_new_button,
                        handle_example_option,
                        sync_editor_chrome,
                        pick_cells,
                        // Must run after `pick_cells` in the chain, or the hover lags a frame.
                        update_hover_caret,
                        update_guides,
                        update_hover_address,
                        update_cursor,
                    )
                        .chain()
                        // A click resolves before the keys of the same frame.
                        .before(handle_editor_keys),
                    highlight_selected,
                    update_grid_material,
                    // Mode and caret, then keys (editor's, then the run's on the same batch),
                    // then leaving INSERT for a run, then re-seeding the prompt last so it
                    // doesn't wipe this frame's typing.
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
                    // Before the grid's own keys, which stand down while `Alt` is held.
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
                    // After `apply_run_to_end`, which ends every path into and out of `Running`.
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
                // Unordered: `Interaction` is written in `PreUpdate`; at worst a frame late.
                paint_hover,
                sync_mode_toggles,
                blink_caret,
                // Unordered: driven by a resource and the wall clock.
                paint_diagnostics_alarm,
                // Unordered: driven by a resource and the wall clock.
                sync_notices,
                // Unordered: driven by a resource and the wall clock.
                paint_edge_hop,
                // The bar only reads, so it is unordered against the key systems; click and
                // sync are chained so a fold shows in the same frame.
                (handle_which_key_click, sync_which_key).chain(),
                // Unordered: reads a resource and writes a look.
                sync_which_key_frame,
                sync_example_lit,
                // Chained so a fold shows in the same frame.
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
                // Chained so a fold shows in the same frame.
                (handle_view_menu_click, sync_view_menu).chain(),
                (handle_camera_menu_click, sync_camera_menu).chain(),
                // Chained: the handler runs before the sync that reads it.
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
                // After the keys and the seed, or the prompt shows last frame's text.
                .after(sync_prompt_seed),
        )
        .run();
}
