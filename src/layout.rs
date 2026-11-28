use bevy::prelude::*;

type NodeIdDomain = crate::common::IdDomain<crate::model::node::Id>;
type AnchorIdDomain = crate::common::IdDomain<crate::model::anchor::Id>;
type FunctionDeclarations = std::collections::HashMap<
    crate::model::function_declaration::FunctionDeclarationId,
    crate::model::function_declaration::FunctionDeclaration,
>;

/// What a single cell of a node stands for.
///
/// The whole point of the per-part cell layout is that an address names at
/// most one thing: a specific anchor row, or the node's own property. That is
/// what lets the caret alone decide what an edit acts on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CellRole {
    /// Row `leaf` of input anchor number `index`.
    InputAnchor { index: usize, leaf: usize },
    /// Row `leaf` of the output anchor.
    OutputAnchor { leaf: usize },
    /// The node's own property: the type it declares, or the function it calls.
    ///
    /// Without exception, now that an Input's declared type stands on a cell of
    /// its own: what used to make the Input the one kind whose `Body` meant
    /// something else is `Name` below.
    Body,
    /// The name written along a node's body.
    ///
    /// Only an Input has it as a role of its own, because only an Input lets it
    /// be typed. A FunctionCall writes a name along its body too, but that name
    /// belongs to the declaration it calls and re-pointing a call is not on
    /// offer (see `EditTarget`), so its cells stay `Body` — naming the function
    /// the way every other `Body` names what its node declares.
    Name,
    /// A cell the node claims without it naming a property: room held open.
    ///
    /// It is what gives a Match its rhythm — input anchor, gap, arm — and a
    /// TypeCast the same one, so a cast reads as a one-armed Match rather than
    /// as a node kind of its own. A resemblance of *shape*: what the two do
    /// with that arm is opposite, and `infer::cast_kind` says how.
    ///
    /// A Pattern's gap does a second job: it is the address the *next* arm is
    /// added at, which is why the Pattern has to **own** it rather than leave it
    /// as free space. `kind_allowed` asks "is the caret standing on a Pattern",
    /// and its catch-all refuses every other kind on an occupied cell — a cell
    /// belonging to nobody would answer no to the first and yes to the second,
    /// so a Constant could be built inside the Match's envelope.
    Gap,
}

/// Node-local cell layout: every cell a node claims, and what each one means.
///
/// Built by `LayoutGraph::with_shapes` from the node kind plus its anchor types,
/// and cached on the `LayoutNode`. It never depends on positions, only on
/// types and wiring — which is why it stays valid across a whole
/// `settle_footprints` pass.
#[derive(Debug, Clone)]
pub struct NodeShape {
    cells: Vec<(IVec3, CellRole)>,
}

impl NodeShape {
    pub fn new(cells: Vec<(IVec3, CellRole)>) -> Self {
        Self { cells }
    }

    /// Placeholder for a node whose shape has not been computed yet: a single
    /// body cell at the origin. Every edit path ends in `with_shapes`, so this
    /// only ever survives between a builder and the next re-settle.
    pub fn placeholder() -> Self {
        Self::new(vec![(IVec3::ZERO, CellRole::Body)])
    }

    pub fn cells(&self) -> &[(IVec3, CellRole)] {
        &self.cells
    }

    /// Node-local bounding box. Never empty — a shape always has at least one
    /// cell.
    pub fn bbox(&self) -> AABB {
        self.cells
            .iter()
            .fold(None, |acc, (c, _)| {
                AABB::union_opt(acc, Some(AABB::point(*c)))
            })
            .unwrap_or(AABB::point(IVec3::ZERO))
    }

    /// What the node-local cell `local` stands for, if it belongs to the node.
    /// This is the lookup an edit acts on.
    pub fn role_at(&self, local: IVec3) -> Option<&CellRole> {
        self.cells
            .iter()
            .find(|(c, _)| *c == local)
            .map(|(_, role)| role)
    }
}

#[derive(Debug, Clone)]
pub struct LayoutNode {
    pub node_id: crate::model::node::Id,
    pub pos: IVec3,
    /// Cell layout, refreshed by `LayoutGraph::with_shapes` whenever types or
    /// wiring change. Independent of `pos`, so it survives the settle pass.
    pub shape: NodeShape,
    /// Empty rows held open above this node, in cells. A Pattern's alone, and
    /// zero on everything else.
    ///
    /// Layout and not model: how far apart two arms stand says nothing about
    /// what the program means, and a `Match` that reads differently because
    /// its branches were spaced out would be a `Match` whose picture had
    /// started deciding things.
    ///
    /// It has to be *held* rather than read back out of `pos.y`, and that is
    /// the whole reason it exists. `respace_match_patterns` derives every
    /// arm's row from the arms above it, so a row is an answer and never a
    /// question: space inferred from the gap between two rows would be eaten
    /// the moment a branch grew into it, and would not come back when the
    /// branch shrank again. Stated outright, it survives both.
    ///
    /// The topmost arm's is never read. There is no arm above it for the
    /// space to be between, and giving it one would move the Match's own
    /// origin — see `recompute_match_pos`, which pins the Match to its lowest
    /// arm.
    pub gap_above: i32,
}

impl LayoutNode {
    /// A node at `pos` whose shape is not known yet (see
    /// `NodeShape::placeholder`).
    pub fn unshaped(node_id: crate::model::node::Id, pos: IVec3) -> Self {
        Self {
            node_id,
            pos,
            shape: NodeShape::placeholder(),
            gap_above: 0,
        }
    }
}

/// Match-local Z where a Pattern begins. The Match's own input anchor owns
/// local Z=0, so the arms start one cell behind it.
///
/// That first cell of a Pattern is its gap, not its type — see
/// `PATTERN_TYPE_LOCAL_Z`.
pub const PATTERN_LOCAL_Z: i32 = 1;
/// Pattern-local Z of the cell that names the arm's type. Local 0 is the gap
/// the Pattern holds open in front of it, which is where the next arm is added.
pub const PATTERN_TYPE_LOCAL_Z: i32 = 1;
/// Pattern-local Z where the branch volume begins: one cell behind the type, so
/// the `BranchInput` adjoins the arm whose value it carries.
const BRANCH_LOCAL_Z: i32 = PATTERN_TYPE_LOCAL_Z + 1;

/// A `TypeCast` borrows the Match's rhythm — input anchor, gap, arm — with one
/// arm and no branch behind it. These are its node-local Z addresses, named
/// once so its cell layout and the mesh drawn on it cannot drift apart.
///
/// Borrowed for the eye alone. What the two nodes do with that middle cell is
/// opposite, and `infer::cast_kind` is where the difference is stated.
pub const CAST_TYPE_Z: i32 = 2;
/// One cell behind the arm, where a Match would start its branch.
pub const CAST_OUTPUT_Z: i32 = CAST_TYPE_Z + 1;

/// Node-local Z of the cell an `Input` declares its type on, and of the first
/// cell of the name behind it. Named once so the cell layout and the bands
/// drawn on it cannot drift apart, the way a TypeCast's are.
///
/// The type comes *first*, in front of the name, because it is what the value
/// arriving from outside is a value of: read along +Z the node says what it
/// carries, then what it is called, then hands it on. It also leaves the output
/// anchor saying nothing but "an edge starts here", which is the whole reason
/// the cell exists — an anchor is for wiring and for nothing else.
pub const INPUT_TYPE_Z: i32 = 0;
/// Where the name begins: directly behind the declared type.
pub const INPUT_NAME_Z: i32 = INPUT_TYPE_Z + 1;

/// Node-local Z of the cell a `Tunnel` declares its type on, and of the output
/// behind it. The same arrangement an Input has, and for the same reason: the
/// declaration comes first, and the anchor behind it says nothing but "an edge
/// starts here".
///
/// The input is not in this list because it claims no cell — it hangs at local
/// Z = −1, outside the scope, against the face the enclosing graph reaches.
/// Read along +Z a Tunnel therefore goes: what arrives, what it must be, what
/// leaves.
pub const TUNNEL_TYPE_Z: i32 = 0;
/// Directly behind the declared type.
pub const TUNNEL_OUTPUT_Z: i32 = TUNNEL_TYPE_Z + 1;
/// Monospace characters that fit across one cell along the axis a name is
/// written on. The rasteriser steps by `1/N` of a cell, which is what makes a
/// body's length *a count of characters* rather than a guess.
pub const NAME_CHARS_PER_CELL: usize = 3;

/// Cells a body claims along +Z to carry a name: one per `NAME_CHARS_PER_CELL`
/// characters, never fewer than the one cell it has always owned.
///
/// Two kinds write a name along their body and are therefore as long as it
/// needs — an Input its own, a FunctionCall the name of the function it calls —
/// and they share the rule because it is the same rule: the length of the word
/// *is* the extent of the node.
///
/// `chars().count()`, not `len()`: the name is user text and the prompt it is
/// typed into counts characters, so an umlaut is one character here and two
/// bytes there — `len()` would hand that name a cell it does not fill.
/// Counting scalar values is still not counting glyphs, but it is exactly what
/// the rasteriser walks, so length and pitch cannot disagree.
pub fn name_body_cells(name: &str) -> i32 {
    // On `usize`, because `i32::div_ceil` is not stable.
    name.chars().count().div_ceil(NAME_CHARS_PER_CELL).max(1) as i32
}

/// Cells an anchor claims: `infer::anchor_rows` of them, growing along +Y from
/// row 0, all in column `x` at depth `z`.
fn anchor_cells(
    flat_graph: &crate::model::expr_graph::ExprGraph,
    function_declarations: &FunctionDeclarations,
    anchor: &crate::model::anchor::Id,
    x: i32,
    z: i32,
    role: impl Fn(usize) -> CellRole,
) -> Vec<(IVec3, CellRole)> {
    (0..crate::infer::anchor_rows(flat_graph, anchor, function_declarations))
        .map(|leaf| (IVec3::new(x, leaf as i32, z), role(leaf)))
        .collect()
}

/// The node-local cells `anchor` claims, read back out of the shape that put
/// them there.
///
/// The inverse of `anchor_cells`, and it has to stay its inverse: the shape is
/// the one statement about where an anchor is, so this asks the shape rather
/// than repeating the per-kind Z constants a second time. `InputAnchor`'s
/// `order_num` is the column index the shape used — a FunctionCall's parameters
/// are numbered there and every other kind has exactly one input at zero — so
/// the role can be rebuilt and looked up.
///
/// The Tunnel input answers before the lookup, because there is nothing in the
/// shape to find: see `LayoutGraph::anchor_cells_of` for why it has an address
/// all the same.
fn anchor_local_cells(
    node: &crate::model::node::ENode,
    shape: &NodeShape,
    anchor: &crate::model::anchor::Id,
) -> Option<Vec<IVec3>> {
    if let crate::model::node::ENode::Tunnel { input_anchor, .. } = node {
        if input_anchor == anchor {
            return Some(vec![IVec3::new(0, 0, -1)]);
        }
    }
    let column = match node
        .anchors()
        .into_iter()
        .find(|(id, _)| id == anchor)
        .map(|(_, kind)| kind)?
    {
        crate::model::anchor::EAnchor::Input(input) => Some(input.order_num),
        crate::model::anchor::EAnchor::Output => None,
    };
    let mut cells: Vec<(usize, IVec3)> = shape
        .cells()
        .iter()
        .filter_map(|(cell, role)| match (role, column) {
            (CellRole::InputAnchor { index, leaf }, Some(wanted)) if *index == wanted => {
                Some((*leaf, *cell))
            }
            (CellRole::OutputAnchor { leaf }, None) => Some((*leaf, *cell)),
            _ => None,
        })
        .collect();
    if cells.is_empty() {
        return None;
    }
    cells.sort_by_key(|(leaf, _)| *leaf);
    Some(cells.into_iter().map(|(_, cell)| cell).collect())
}

#[derive(Debug, Clone)]
pub struct LayoutEdge {
    pub from_anchor: LayoutAnchor,
    pub to_anchor: LayoutAnchor,
}

#[derive(Debug, Clone)]
pub struct LayoutAnchor {
    pub anchor_id: crate::model::anchor::Id,
    pub node_id: crate::model::node::Id,
    pub anchor: crate::model::anchor::EAnchor,
}

/// A single entry produced by `LayoutGraph::walk_all`. Groups a LayoutNode with
/// enough context (its owning LayoutGraph for anchor lookups and the accumulated
/// grid-space offset) so the render layer can place pattern sub-graph nodes
/// correctly without re-doing the traversal.
pub struct WalkedNode<'a> {
    pub layout_graph: &'a LayoutGraph,
    pub layout_node: &'a LayoutNode,
    /// Owner path from the walk root to the graph this node sits in — the same
    /// path `WalkedGraph::context` carries, and the one a scope *is*. Empty at
    /// the outermost LayoutGraph.
    pub context: Vec<crate::model::node::Id>,
    pub extra_offset: IVec3,
}

/// One entry per LayoutGraph reached from a root. Used by the per-graph grid
/// renderer to place a dedicated grid mesh per Root/Pattern sub-graph.
pub struct WalkedGraph<'a> {
    pub layout_graph: &'a LayoutGraph,
    /// Owner path from the walk root to this graph. Empty at the outermost
    /// LayoutGraph (the one `walk_all_graphs` was called on).
    pub context: Vec<crate::model::node::Id>,
    /// Accumulated grid-space offset from the root to this graph's origin.
    pub extra_offset: IVec3,
}

/// Bounds of an graph grid in that graph's local grid coordinates. Both corners
/// are inclusive. X/Z size the drawn grid plane and X/Y its Z faces; the Y
/// span is the rows the scope owns, which is also what bounds a caret
/// address to its scope.
#[derive(Debug, Clone, Copy)]
pub struct GridBounds {
    pub min: IVec3,
    pub max: IVec3,
}

/// One of the three grid axes, as a value. Lets the INSERT-mode inserts
/// share one implementation instead of one copy per axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    X,
    Y,
    Z,
}

impl Axis {
    /// This axis' component of `v`.
    fn of(self, v: IVec3) -> i32 {
        match self {
            Axis::X => v.x,
            Axis::Y => v.y,
            Axis::Z => v.z,
        }
    }

    /// One cell along this axis, in layout space.
    fn unit(self) -> IVec3 {
        match self {
            Axis::X => IVec3::X,
            Axis::Y => IVec3::Y,
            Axis::Z => IVec3::Z,
        }
    }
}

/// A node standing where another node's footprint is.
///
/// Named rather than returned as a tuple because the four parts answer four
/// different questions further down — see `LayoutGraph::footprint_intruder`,
/// which is the one place the rule lives.
struct Intruder {
    id: crate::model::node::Id,
    /// Its own position lies inside the footprint, rather than only a cell of
    /// it reaching across the line. Which of the two it is decides how far the
    /// way out is: from the cell it stands on, or from the whole of it.
    inside: bool,
    pos: IVec3,
    footprint: AABB,
}

/// Whether a displacement may push the volume's far face outward.
///
/// Two answers, and which of them applies is the edit's to say. An edit that
/// *asks* for room — building a node, opening a cell or a layer, adding an arm,
/// declaring a type or a name that makes a node bigger — may have what it
/// displaces widen the scope: the displacement is part of granting the request,
/// and bounding it would refuse the request rather than the side effect.
///
/// A move may not, and that is the whole of `todo.md` §1. The rule
/// `clamp_to_volume` states for the caret — *widening it is an explicit action,
/// never a side effect of moving* — holds for what moves just as it does for
/// what addresses. Under `Refused` the cascade stops at the boundary instead of
/// pushing through it, and a plan that cannot be placed inside the volume is
/// dropped whole, the way a plan reaching back through the origin already was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Widening {
    Allowed,
    Refused,
}

/// Whether a settle keeps the Z order of the dataflow itself, by pushing
/// consumers back behind what they read (`LayoutGraph::restore_flow`).
///
/// Like `Widening`, the edit's to say. An edit that asks for room keeps it: a
/// node that grows displaces its neighbours, and a neighbour displaced past
/// its consumer takes the consumer along, because the edit is granted and the
/// rule still holds. A normal shove does not: it is refused instead, by
/// `GraphState::resettle_bounded`, if it turned an edge backwards — the user
/// moved one node and is not handed a different picture than the one asked
/// for. A forced shove keeps it again.
///
/// `Kept` carries the edge table, which only the root graph records
/// (`ExprGraph::merged_with`), so every scope is handed the root's.
#[derive(Debug, Clone, Copy)]
pub enum Flow<'a> {
    Kept(&'a std::collections::HashMap<crate::model::anchor::Id, crate::model::anchor::Id>),
    Unkept,
}

/// Why the volume put a move back, under `Widening::Refused`.
///
/// Returned rather than only logged, because on screen a refusal is nothing
/// happening, and so is a move nobody asked for: the user is owed the reason,
/// and only the layout knows it. `move_node_delta` can tell which face of the
/// volume it ran into, and `blocked` which of the two checks a settle failed —
/// a caller reading an unchanged layout could only guess.
///
/// Two answers and not one, because they ask different things of the user.
/// An edge wants room opened in that direction; no room wants room somewhere
/// behind what the move pushes, which may be nowhere near the node moved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blocked {
    /// Some cell of what moves would stand outside the volume — the move
    /// itself, the cascade it set off, or an arm stack or Output the settle
    /// moved after it.
    Volume,
    /// Something the settle had to push out of a footprint had nowhere inside
    /// the volume to go, and two nodes on one cell is not a layout to keep.
    Room,
}

/// Inclusive 3D bounding box in grid cells. Used for match footprint math.
#[derive(Debug, Clone, Copy)]
pub struct AABB {
    pub min: IVec3,
    pub max: IVec3,
}

/// Layout space is the non-negative octant. Constructing a box that reaches
/// below the origin means some placement or displacement rule leaked a
/// negative address; fail loudly in debug builds rather than propagating it
/// silently into grid bounds, picking and the caret.
fn debug_assert_non_negative(min: IVec3) {
    debug_assert!(
        min.x >= 0 && min.y >= 0 && min.z >= 0,
        "layout AABB reaches into negative space: min={:?}",
        min
    );
}

impl AABB {
    pub fn point(p: IVec3) -> Self {
        debug_assert_non_negative(p);
        Self { min: p, max: p }
    }

    pub fn union(self, other: Self) -> Self {
        Self {
            min: IVec3::new(
                self.min.x.min(other.min.x),
                self.min.y.min(other.min.y),
                self.min.z.min(other.min.z),
            ),
            max: IVec3::new(
                self.max.x.max(other.max.x),
                self.max.y.max(other.max.y),
                self.max.z.max(other.max.z),
            ),
        }
    }

    pub fn union_opt(a: Option<Self>, b: Option<Self>) -> Option<Self> {
        match (a, b) {
            (Some(a), Some(b)) => Some(a.union(b)),
            (Some(x), None) | (None, Some(x)) => Some(x),
            (None, None) => None,
        }
    }

    pub fn translated(self, delta: IVec3) -> Self {
        debug_assert_non_negative(self.min + delta);
        Self {
            min: self.min + delta,
            max: self.max + delta,
        }
    }

    /// Do the two boxes share at least one cell? Inclusive on both faces, the
    /// same way `contains` is: these are cells and not real intervals, so
    /// touching faces are the same cell and not a shared boundary.
    pub fn intersects(&self, other: &AABB) -> bool {
        self.min.x <= other.max.x
            && other.min.x <= self.max.x
            && self.min.y <= other.max.y
            && other.min.y <= self.max.y
            && self.min.z <= other.max.z
            && other.min.z <= self.max.z
    }

    pub fn contains(&self, p: IVec3) -> bool {
        p.x >= self.min.x
            && p.x <= self.max.x
            && p.y >= self.min.y
            && p.y <= self.max.y
            && p.z >= self.min.z
            && p.z <= self.max.z
    }

    pub fn cells(&self) -> impl Iterator<Item = IVec3> + '_ {
        let (min, max) = (self.min, self.max);
        (min.z..=max.z).flat_map(move |z| {
            (min.y..=max.y).flat_map(move |y| (min.x..=max.x).map(move |x| IVec3::new(x, y, z)))
        })
    }
}

/// Depth the program scope is born with: its Output on Z=4, so three working
/// layers stand between the entry row and the terminal from the start.
///
/// Written into the extent *and* into the Output's position, because the two have
/// to agree: the Output sits on the volume's last layer, and a volume stopping
/// short of its own Output would hide it.
const ROOT_SCOPE_DEPTH: i32 = 4;
/// Depth a fresh branch is born with — see `initial_pattern_sub_layout` for why
/// two is the smallest depth that is worth anything.
const BRANCH_SCOPE_DEPTH: i32 = 2;

#[derive(Clone)]
pub struct LayoutGraph {
    pub graph: crate::model::expr_graph::ExprGraph,
    pub layout_nodes: std::collections::HashMap<crate::model::node::Id, LayoutNode>,
    /// Per-owner nested layouts. Keyed by the container node id (Root in
    /// Step 1; Pattern in later steps). The `sub_layouts[root_id]` LayoutGraph
    /// is the source of truth for the top-level context — the ENode::Root's
    /// own `graph` field is unused in Step 1 and stays empty.
    pub sub_layouts: std::collections::HashMap<crate::model::node::Id, LayoutGraph>,
    /// How far this scope reaches: the inclusive maximum cell address, on all
    /// three axes. `min` is the origin and is fixed, so this is the whole of
    /// the volume's extent.
    ///
    /// Stored and not derived, because whitespace is a first-class part of a
    /// scope: the room an INSERT-mode cell, column or row opened stays open
    /// while nothing stands in it. An extent read back out of the nodes alone
    /// would renormalise, and the graph would merely look shifted, not wider.
    ///
    /// Z is in here for the same reason X and Y are, and it had to be: it used
    /// to be read off the Output, which made the depth of the volume a property
    /// of a node rather than of the volume. The Output now *sits* on the last
    /// layer instead of defining it — `settle_output` pulls it there and writes
    /// the layer it landed on back here.
    ///
    /// X and Y are still a lower bound rather than a bound: `grid_bounds`
    /// unions them with the node footprints, so a node reaching past them
    /// widens the scope without anyone having asked. That is the open half of
    /// the same question, and it is written down in `todo.md` §1.
    pub extent: IVec3,
}

impl LayoutGraph {
    /// A LayoutGraph whose graph already holds its terminating `Output` (via
    /// `ExprGraph::new`), with a matching LayoutNode placed at the Output's default
    /// grid position. Replaces the former `empty()` + `plus_output()` pairing.
    pub fn new(
        node_id_domain: NodeIdDomain,
        anchor_id_domain: AnchorIdDomain,
    ) -> (Self, NodeIdDomain, AnchorIdDomain) {
        let (graph, node_id_domain, anchor_id_domain) =
            crate::model::expr_graph::ExprGraph::new(node_id_domain, anchor_id_domain);
        let output_node_id = graph.output_node_id.clone();
        let layout = Self {
            graph,
            layout_nodes: std::collections::HashMap::new(),
            extent: IVec3::new(0, 0, ROOT_SCOPE_DEPTH),
            sub_layouts: std::collections::HashMap::new(),
        }
        ._plus_layout_node(&output_node_id, IVec3::new(0, 0, ROOT_SCOPE_DEPTH));
        (layout, node_id_domain, anchor_id_domain)
    }

    /// Build a root LayoutGraph that holds a single Root node plus a
    /// `sub_layouts` entry keyed by the Root's id. The inner LayoutGraph is
    /// where user-visible nodes live, and starts with its own terminating Output.
    pub fn empty_with_root() -> (Self, crate::model::node::Id, NodeIdDomain, AnchorIdDomain) {
        let node_id_domain = NodeIdDomain::new();
        let anchor_id_domain = AnchorIdDomain::new();
        let (node_id_domain, root_id) = node_id_domain.next_id();
        // The outer wrapper only carries the Root node; the Output `ExprGraph::new`
        // mandates goes unused here (this graph is never rendered or evaluated —
        // rendering and eval both operate on `sub_layouts[root_id]`).
        let (outer_graph, node_id_domain, anchor_id_domain) =
            crate::model::expr_graph::ExprGraph::new(node_id_domain, anchor_id_domain);
        let outer_graph =
            outer_graph.plus_node(root_id.clone(), crate::model::node::ENode::Root {});
        let (root_sub, node_id_domain, anchor_id_domain) =
            Self::new(node_id_domain, anchor_id_domain);
        let outer = Self {
            graph: outer_graph,
            layout_nodes: std::collections::HashMap::new(),
            extent: IVec3::ZERO,
            sub_layouts: std::collections::HashMap::from([(root_id.clone(), root_sub)]),
        };
        (outer, root_id, node_id_domain, anchor_id_domain)
    }

    pub fn minus_node(&self, node_id: &crate::model::node::Id) -> Self {
        match self.graph.nodes.get(node_id) {
            Some(crate::model::node::ENode::Pattern { parent_match, .. }) => {
                let parent_id = parent_match.clone();
                let remaining: Vec<crate::model::node::Id> = match self.graph.nodes.get(&parent_id)
                {
                    Some(crate::model::node::ENode::Match { patterns, .. }) => {
                        patterns.iter().filter(|p| *p != node_id).cloned().collect()
                    }
                    _ => vec![],
                };
                let after_pattern = Self {
                    graph: self.graph.minus_node(node_id),
                    layout_nodes: self
                        .layout_nodes
                        .clone()
                        .into_iter()
                        .filter(|(id, _)| id != node_id)
                        .collect(),
                    extent: self.extent,
                    sub_layouts: self
                        .sub_layouts
                        .clone()
                        .into_iter()
                        .filter(|(id, _)| id != node_id)
                        .collect(),
                };
                if remaining.is_empty() {
                    Self {
                        graph: after_pattern.graph.minus_node(&parent_id),
                        layout_nodes: after_pattern
                            .layout_nodes
                            .into_iter()
                            .filter(|(id, _)| id != &parent_id)
                            .collect(),
                        extent: after_pattern.extent,
                        sub_layouts: after_pattern.sub_layouts,
                    }
                } else {
                    after_pattern
                        ._with_match_patterns(&parent_id, remaining)
                        .recompute_match_pos(&parent_id)
                }
            }
            Some(crate::model::node::ENode::Match { patterns, .. }) => {
                let child_ids: Vec<_> = patterns.clone();
                let after_children = child_ids.iter().fold(
                    Self {
                        graph: self.graph.clone(),
                        layout_nodes: self.layout_nodes.clone(),
                        extent: self.extent,
                        sub_layouts: self.sub_layouts.clone(),
                    },
                    |acc, pid| Self {
                        graph: acc.graph.minus_node(pid),
                        layout_nodes: acc
                            .layout_nodes
                            .into_iter()
                            .filter(|(id, _)| id != pid)
                            .collect(),
                        extent: acc.extent,
                        sub_layouts: acc
                            .sub_layouts
                            .into_iter()
                            .filter(|(id, _)| id != pid)
                            .collect(),
                    },
                );
                Self {
                    graph: after_children.graph.minus_node(node_id),
                    layout_nodes: after_children
                        .layout_nodes
                        .into_iter()
                        .filter(|(id, _)| id != node_id)
                        .collect(),
                    extent: after_children.extent,
                    sub_layouts: after_children.sub_layouts,
                }
            }
            _ => Self {
                graph: self.graph.minus_node(node_id),
                layout_nodes: self
                    .layout_nodes
                    .clone()
                    .into_iter()
                    .filter(|(id, _)| id != node_id)
                    .collect(),
                extent: self.extent,
                sub_layouts: self.sub_layouts.clone(),
            },
        }
    }

    /// Drop every edge whose ends are no longer in the scene.
    ///
    /// The sweep that has to follow a removal, and the reason is one asymmetry:
    /// a node lives in the scope that owns it — a branch's nodes in
    /// `sub_layouts[pattern_id]` — while *every* edge is recorded on the root,
    /// because `plus_edge` is only ever called there. `minus_node` takes the
    /// edges it can see with it, and from a branch it can see none of them.
    ///
    /// A Tunnel is where this shows first and always: its input anchor stands
    /// outside its own scope and the edge reaching it is by definition one the
    /// branch's graph never held. Deleting one left the root pointing at an
    /// anchor that no longer existed, and the next walk over `edges()` met that
    /// as a panic. But it is not the Tunnel's problem — any node in a branch
    /// strands its edges the same way, and a Match strands every edge inside
    /// every arm it takes with it.
    ///
    /// Run from the root, because that is where the edges are; the recursion
    /// into sub-layouts is for the anchors, which are everywhere.
    pub fn minus_dangling_edges(&self) -> Self {
        self.retaining_edges_of(&self.all_anchor_ids())
    }

    /// Every anchor in this scope and in every scope nested inside it. The
    /// question `minus_dangling_edges` asks the scene before deciding what an
    /// edge may still point at.
    fn all_anchor_ids(&self) -> std::collections::HashSet<crate::model::anchor::Id> {
        self.graph
            .anchors
            .keys()
            .cloned()
            .chain(
                self.sub_layouts
                    .values()
                    .flat_map(|sub| sub.all_anchor_ids()),
            )
            .collect()
    }

    fn retaining_edges_of(
        &self,
        live: &std::collections::HashSet<crate::model::anchor::Id>,
    ) -> Self {
        Self {
            graph: self.graph.retaining_edges(live),
            layout_nodes: self.layout_nodes.clone(),
            extent: self.extent,
            sub_layouts: self
                .sub_layouts
                .iter()
                .map(|(id, sub)| (id.clone(), sub.retaining_edges_of(live)))
                .collect(),
        }
    }

    /// Returns the node whose footprint contains `pos`, if any.
    /// `Match` containers are excluded — only their `Pattern` children are
    /// selectable, so a click on the envelope never picks the container.
    /// Multi-cell nodes (matches implicitly, function calls with the
    /// minimum-extent rule) are selectable from any cell inside their
    /// `node_footprint`.
    ///
    /// Where several footprints share `pos`, `claim_precedence` picks the one,
    /// the same rule `occupancy_map` holds cells by. Taking the first claim
    /// the hash map yields instead would put a click or the caret on a shared
    /// cell on one node in one run and on the other in the next.
    pub fn node_at(&self, pos: IVec3) -> Option<crate::model::node::Id> {
        self.layout_nodes
            .keys()
            .filter(|id| !self.is_match(id))
            .filter(|id| {
                self.node_footprint(id)
                    .is_some_and(|bbox| bbox.contains(pos))
            })
            .max_by_key(|id| self.claim_precedence(id, pos))
            .cloned()
    }

    /// AABB (in this LayoutGraph's local grid coords) that a node claims: the
    /// bounding box of its `NodeShape`, translated to its position.
    ///
    /// A Match delegates to `match_footprint` instead, because its extent also
    /// covers its Patterns and their branch volumes — separate nodes and
    /// sub-layouts that its own shape knows nothing about.
    pub fn node_footprint(&self, id: &crate::model::node::Id) -> Option<AABB> {
        if matches!(
            self.graph.nodes.get(id),
            Some(crate::model::node::ENode::Match { .. })
        ) {
            return self.match_footprint(id);
        }
        let ln = self.layout_nodes.get(id)?;
        Some(ln.shape.bbox().translated(ln.pos))
    }

    /// Every global cell an anchor claims, in row order.
    ///
    /// Asked of the root, and answered in the root's coordinates: an anchor is
    /// reachable from anywhere in the program — an edge may cross into a branch
    /// — so a scope-local answer would have to be lifted by every caller.
    ///
    /// It has to be derived rather than read, because nothing stores it. A
    /// `LayoutAnchor` carries no address of its own, and the world positions the
    /// renderer computes live in a map local to one spawn pass.
    /// What *is* stored is the node's position and its `NodeShape`, and an
    /// anchor's cells are the cells of that shape whose role names it.
    ///
    /// A Tunnel's input is the exception, and it is answered rather than
    /// refused. It claims no cell at all: it hangs at node-local `(0, 0, -1)`,
    /// outside its own scope's non-negative address space — but *on* a cell of
    /// the scope around it, which is a cell like any other. So there is a real
    /// address to give, and it has to be given: a Tunnel input is the one way a
    /// value crosses into a branch, so both ends of the editor reach for it —
    /// an edge aimed at it, and the caret standing on the cell it is drawn at
    /// (`tunnel_input_at`, which reads this answer backwards). The address it
    /// gets is the one the renderer draws it at, so the distance measured
    /// against it is not a fiction.
    pub fn anchor_cells_of(&self, anchor: &crate::model::anchor::Id) -> Option<Vec<IVec3>> {
        let layout_anchor = self.try_layout_anchor(anchor)?;
        let context = self.context_of_node(&layout_anchor.node_id)?;
        let graph = self.resolve_context(&context);
        let layout_node = graph.layout_nodes.get(&layout_anchor.node_id)?;
        let node = graph.graph.nodes.get(&layout_anchor.node_id)?;
        let origin = self.scope_offset(&context) + layout_node.pos;
        let locals = anchor_local_cells(node, &layout_node.shape, anchor)?;
        Some(locals.into_iter().map(|local| origin + local).collect())
    }

    /// The cell an anchor is addressed by: its first row, where it begins.
    ///
    /// What "how far away is that anchor" means when the question is asked in
    /// addresses rather than in pixels. One row and not the whole column,
    /// because a distance wants a point.
    pub fn anchor_cell(&self, anchor: &crate::model::anchor::Id) -> Option<IVec3> {
        self.anchor_cells_of(anchor)?.into_iter().next()
    }

    /// The Tunnel input the global cell `global` addresses, if it addresses
    /// one.
    ///
    /// The inverse of the exception `anchor_cells_of` makes, and here for the
    /// same reason. A Tunnel's input claims no cell of any shape: it hangs at
    /// node-local `(0, 0, -1)`, which is a cell of the scope *around* its own.
    /// Neither scope can find it by asking a shape what stands on a cell — the
    /// branch has no such local address, and the graph that does hold the cell
    /// holds no such node. So it is asked of the whole program at once, in the
    /// coordinates the two scopes share.
    ///
    /// Without it the one way into a branch would be the one anchor the
    /// keyboard cannot aim at: standing on it, INSERT would offer to build a
    /// node on a cell that is already somebody's input.
    pub fn tunnel_input_at(&self, global: IVec3) -> Option<crate::model::anchor::Id> {
        self.walk_all().into_iter().find_map(|walked| {
            let node = walked
                .layout_graph
                .graph
                .nodes
                .get(&walked.layout_node.node_id)?;
            let crate::model::node::ENode::Tunnel { input_anchor, .. } = node else {
                return None;
            };
            (self.anchor_cell(input_anchor) == Some(global)).then(|| input_anchor.clone())
        })
    }

    /// Build a `grid position -> node id` lookup over all selectable nodes.
    /// Every node claims every cell of its `node_footprint`, and where several
    /// claim one cell, a rule decides who holds it, never the order the claims
    /// arrive in. `move_node_delta` reads its swap partner off this map, so the
    /// holder of a shared cell decides who gives way, which makes the holder
    /// part of the layout.
    ///
    /// In order of precedence:
    ///
    /// - **A non-Match beats a Match.** When a Pattern and its owning Match
    ///   cover the same cell (Pattern rows of the match column), the Pattern
    ///   holds it, so intra-stack Y-swap still resolves the Pattern as target.
    /// - **Standing beats reaching in.** A node whose position is the cell
    ///   holds it against one that only covers it with its footprint. It is
    ///   the distinction `footprint_intruder` draws between being inside and
    ///   reaching in. A settled layout keeps the second kind of overlap, so
    ///   the case is real.
    /// - **The smaller id.** Only a tie-break, so that the answer is one.
    ///
    /// The rule itself lives in `claim_precedence`, which `node_at` shares.
    fn occupancy_map(&self) -> std::collections::HashMap<IVec3, crate::model::node::Id> {
        let mut claims = std::collections::HashMap::new();
        for id in self.layout_nodes.keys() {
            let Some(bbox) = self.node_footprint(id) else {
                continue;
            };
            for cell in bbox.cells() {
                let precedence = self.claim_precedence(id, cell);
                if claims.get(&cell).is_none_or(|held| precedence > *held) {
                    claims.insert(cell, precedence);
                }
            }
        }
        claims
            .into_iter()
            .map(|(cell, (_, std::cmp::Reverse(id)))| (cell, id.clone()))
            .collect()
    }

    /// How strongly `id` claims `cell`, as a key whose greater value holds the
    /// cell: the precedence `occupancy_map` spells out — non-Match before
    /// Match, standing before reaching in, then the smaller id.
    ///
    /// One key rather than a comparison written out at each caller, because
    /// `occupancy_map` and `node_at` have to agree on who holds a shared cell:
    /// otherwise the caret would stand on one node while a move swaps another.
    /// The id goes in last, so that it only breaks ties, and reversed, so that
    /// the smaller one compares greater. Ids are unique, so no two claims on
    /// one cell compare equal and the answer is one.
    fn claim_precedence<'a>(
        &self,
        id: &'a crate::model::node::Id,
        cell: IVec3,
    ) -> ((bool, bool), std::cmp::Reverse<&'a crate::model::node::Id>) {
        let standing = self.layout_nodes.get(id).is_some_and(|ln| ln.pos == cell);
        ((!self.is_match(id), standing), std::cmp::Reverse(id))
    }

    fn is_pattern(&self, id: &crate::model::node::Id) -> bool {
        matches!(
            self.graph.nodes.get(id),
            Some(crate::model::node::ENode::Pattern { .. })
        )
    }

    fn parent_match_of(&self, id: &crate::model::node::Id) -> Option<crate::model::node::Id> {
        match self.graph.nodes.get(id) {
            Some(crate::model::node::ENode::Pattern { parent_match, .. }) => {
                Some(parent_match.clone())
            }
            _ => None,
        }
    }

    /// Return the sibling Pattern ids of a `Match`.
    fn match_pattern_ids(&self, match_id: &crate::model::node::Id) -> Vec<crate::model::node::Id> {
        match self.graph.nodes.get(match_id) {
            Some(crate::model::node::ENode::Match { patterns, .. }) => patterns.clone(),
            _ => vec![],
        }
    }

    fn is_match(&self, id: &crate::model::node::Id) -> bool {
        matches!(
            self.graph.nodes.get(id),
            Some(crate::model::node::ENode::Match { .. })
        )
    }

    /// Recompute every node's `NodeShape` from the current types and wiring.
    ///
    /// `flat_graph` must be the flattened graph — anchor heights depend on edges,
    /// and only the program-level table holds them. Sub-layouts are shaped
    /// first, because a Match places its output behind its deepest branch and
    /// needs those branches measured already.
    ///
    /// Must run before `settle_footprints`, never during it: shapes decide
    /// footprints, and footprints decide displacement.
    pub fn with_shapes(
        &self,
        flat_graph: &crate::model::expr_graph::ExprGraph,
        function_declarations: &FunctionDeclarations,
    ) -> Self {
        let staged = Self {
            graph: self.graph.clone(),
            layout_nodes: self.layout_nodes.clone(),
            extent: self.extent,
            sub_layouts: self
                .sub_layouts
                .iter()
                .map(|(k, v)| (k.clone(), v.with_shapes(flat_graph, function_declarations)))
                .collect(),
        };
        let layout_nodes = staged
            .layout_nodes
            .iter()
            .map(|(id, ln)| {
                let shape = flat_graph
                    .nodes
                    .get(id)
                    .map(|node| staged.node_shape(node, flat_graph, function_declarations))
                    .unwrap_or_else(NodeShape::placeholder);
                (
                    id.clone(),
                    LayoutNode {
                        node_id: ln.node_id.clone(),
                        pos: ln.pos,
                        shape,
                        gap_above: ln.gap_above,
                    },
                )
            })
            .collect();
        Self {
            graph: staged.graph,
            layout_nodes,
            extent: staged.extent,
            sub_layouts: staged.sub_layouts,
        }
    }
    /// Cell layout of one node, in node-local coordinates (`x`, `y`, `z`).
    ///
    /// Every part gets its own cell so that an address names one property:
    ///
    /// | node | cells (`x|z`) |
    /// |---|---|
    /// | Output | `0\|0` input |
    /// | Constant | `0\|0` body, `0\|1` output |
    /// | Input (name of n chars) | `0\|0` body, `0\|1..k` name, `0\|k+1` output, `k = ceil(n/3)` |
    /// | TypeCast | `0\|0` input, `0\|1` gap, `0\|2` body, `0\|3` output |
    /// | FunctionCall (n inputs, name of m chars) | `i\|0` input i, `(0..n)\|1..k` body, `0\|k+1` output, `k = ceil(m/3)` |
    /// | Match | `0\|0` input, output directly behind the deepest branch |
    /// | Pattern | `0\|0` gap, `0\|1` body |
    /// | BranchInput | `0\|0` output |
    /// | Tunnel | `0\|0` body, `0\|1` output — its input claims no cell, at Z = −1 |
    ///
    /// The two depths the node kind does not fix are the ones that carry a name
    /// written along the body: an Input's own and a FunctionCall's function.
    /// `name_body_cells` decides both.
    ///
    /// A Pattern's and a TypeCast's gap is the cell that gives a Match its
    /// rhythm; a Pattern's is also the address the next arm is added at. See
    /// `CellRole::Gap`.
    ///
    /// An anchor claims `infer::anchor_rows` cells along +Y from its own row.
    /// A Match's Patterns and branch volumes are separate nodes and
    /// sub-layouts, so they are not part of its shape — `match_footprint`
    /// unions those in.
    fn node_shape(
        &self,
        node: &crate::model::node::ENode,
        flat_graph: &crate::model::expr_graph::ExprGraph,
        fds: &FunctionDeclarations,
    ) -> NodeShape {
        let mut cells: Vec<(IVec3, CellRole)> = Vec::new();
        match node {
            crate::model::node::ENode::Output { input_anchor } => {
                cells.extend(anchor_cells(flat_graph, fds, input_anchor, 0, 0, |leaf| {
                    CellRole::InputAnchor { index: 0, leaf }
                }));
            }
            // Three things in a row, and the first of them is the type: an
            // Input declares one the way a TypeCast and a Pattern do, so it
            // gets the cell of its own that every declared type gets. Behind it
            // the name, which is written along the body and therefore as long
            // as it needs, and behind that the output.
            //
            // Which leaves the output anchor naming nothing but itself. That is
            // the point of the arrangement rather than a side effect of it — an
            // anchor is where an edge begins, and an anchor that also edited a
            // property could not be both.
            crate::model::node::ENode::Input {
                name,
                output_anchor,
                ..
            } => {
                cells.push((IVec3::new(0, 0, INPUT_TYPE_Z), CellRole::Body));
                let depth = name_body_cells(name);
                for z in 0..depth {
                    cells.push((IVec3::new(0, 0, INPUT_NAME_Z + z), CellRole::Name));
                }
                cells.extend(anchor_cells(
                    flat_graph,
                    fds,
                    output_anchor,
                    0,
                    INPUT_NAME_Z + depth,
                    |leaf| CellRole::OutputAnchor { leaf },
                ));
            }
            crate::model::node::ENode::Constant { output_anchor, .. } => {
                cells.push((IVec3::ZERO, CellRole::Body));
                cells.extend(anchor_cells(flat_graph, fds, output_anchor, 0, 1, |leaf| {
                    CellRole::OutputAnchor { leaf }
                }));
            }
            // Mirror of the Output: one anchor and nothing else. It declares no
            // type of its own — that comes from its Pattern — so no body cell.
            crate::model::node::ENode::BranchInput { output_anchor, .. } => {
                cells.extend(anchor_cells(flat_graph, fds, output_anchor, 0, 0, |leaf| {
                    CellRole::OutputAnchor { leaf }
                }));
            }
            // A declared type and the output behind it, the way an `Input` has
            // them. What a Tunnel does *not* have is a name, so there is one
            // body cell and not a run of them.
            //
            // Its *input* claims no cell at all, and that is deliberate rather
            // than forgotten. The input hangs one cell in front of the entry
            // row, at local Z = −1, which is outside this scope's non-negative
            // address space — the face the enclosing graph reaches, not a cell
            // of this graph. Which is right: what a Tunnel declares is edited
            // on the cell behind the input, from inside the branch, and the
            // input itself is only where an edge lands.
            //
            // Nothing about that puts it out of reach. It is a real anchor in
            // `ENode::anchors`, the pointer picks it, and the cell it hangs on
            // belongs to the enclosing scope, where the caret may stand — so
            // standing there addresses it, by `LayoutGraph::tunnel_input_at`
            // and not by this shape, which is the whole of what is special
            // about it.
            crate::model::node::ENode::Tunnel { output_anchor, .. } => {
                cells.push((IVec3::new(0, 0, TUNNEL_TYPE_Z), CellRole::Body));
                cells.extend(anchor_cells(
                    flat_graph,
                    fds,
                    output_anchor,
                    0,
                    TUNNEL_OUTPUT_Z,
                    |leaf| CellRole::OutputAnchor { leaf },
                ));
            }
            crate::model::node::ENode::TypeCast {
                input_anchor,
                output_anchor,
                ..
            } => {
                cells.extend(anchor_cells(flat_graph, fds, input_anchor, 0, 0, |leaf| {
                    CellRole::InputAnchor { index: 0, leaf }
                }));
                // The same rhythm a Match has — input anchor, gap, arm — one
                // arm wide. Borrowed, not inherited: the two read alike
                // because a target cell and an arm occupy the same place in
                // the eye, while what they *do* there is opposite (an arm
                // selects, a cast converts — `infer::cast_kind`). The rhythm
                // is a matter of layout and stops at the layout.
                cells.push((IVec3::new(0, 0, CAST_TYPE_Z - 1), CellRole::Gap));
                cells.push((IVec3::new(0, 0, CAST_TYPE_Z), CellRole::Body));
                cells.extend(anchor_cells(
                    flat_graph,
                    fds,
                    output_anchor,
                    0,
                    CAST_OUTPUT_Z,
                    |leaf| CellRole::OutputAnchor { leaf },
                ));
            }
            crate::model::node::ENode::FunctionCall {
                function_declaration_id,
                input_anchors,
                output_anchor,
            } => {
                for (index, anchor) in input_anchors.iter().enumerate() {
                    cells.extend(anchor_cells(
                        flat_graph,
                        fds,
                        anchor,
                        index as i32,
                        0,
                        move |leaf| CellRole::InputAnchor { index, leaf },
                    ));
                }
                // The body spans the full input width, and is as deep as the
                // name of the called function needs — the same rule an Input's
                // body follows, because it is the same act: the name is written
                // along the body, so its length is the body's extent.
                //
                // The name lives on the declaration rather than on the node, so
                // it is looked up here. A call naming a function the catalogue
                // does not hold keeps the one cell the floor guarantees.
                let depth = name_body_cells(
                    fds.get(function_declaration_id)
                        .map(|declaration| declaration.name.as_str())
                        .unwrap_or_default(),
                );
                for x in 0..input_anchors.len().max(1) as i32 {
                    for z in 1..=depth {
                        cells.push((IVec3::new(x, 0, z), CellRole::Body));
                    }
                }
                // Output stays in column 0 so its address does not move when
                // the call is swapped for a function of different arity.
                cells.extend(anchor_cells(
                    flat_graph,
                    fds,
                    output_anchor,
                    0,
                    depth + 1,
                    |leaf| CellRole::OutputAnchor { leaf },
                ));
            }
            crate::model::node::ENode::Match {
                input_anchor,
                output_anchor,
                patterns,
            } => {
                cells.extend(anchor_cells(flat_graph, fds, input_anchor, 0, 0, |leaf| {
                    CellRole::InputAnchor { index: 0, leaf }
                }));
                cells.extend(anchor_cells(
                    flat_graph,
                    fds,
                    output_anchor,
                    0,
                    self.match_output_z(patterns),
                    |leaf| CellRole::OutputAnchor { leaf },
                ));
            }
            // A Pattern owns no anchor: a gap it holds open in front of itself,
            // and behind that the one cell declaring the arm's type. The gap is
            // where the *next* arm is added — see `CellRole::Gap` for why the
            // Pattern has to own it rather than leave it free.
            crate::model::node::ENode::Pattern { .. } => {
                cells.push((IVec3::ZERO, CellRole::Gap));
                cells.push((IVec3::new(0, 0, PATTERN_TYPE_LOCAL_Z), CellRole::Body));
            }
            // Root is never laid out.
            crate::model::node::ENode::Root {} => {
                cells.push((IVec3::ZERO, CellRole::Body));
            }
        }
        NodeShape::new(cells)
    }

    /// Match-local Z of the output anchor, one empty cell behind the deepest
    /// branch.
    ///
    /// Patterns begin at `PATTERN_LOCAL_Z` and their branch volumes a further
    /// `BRANCH_LOCAL_Z` behind that, so a branch reaching branch-local Z=d ends
    /// at match-local `PATTERN_LOCAL_Z + BRANCH_LOCAL_Z + d` — its Output. The
    /// trailing gap keeps that `Output` and the Match's own output from butting up
    /// against each other.
    pub fn match_output_z(&self, patterns: &[crate::model::node::Id]) -> i32 {
        let deepest_output = patterns
            .iter()
            .filter_map(|pid| self.sub_layouts.get(pid))
            .filter_map(|sub| sub.inner_footprint())
            .map(|b| b.max.z)
            .max()
            .unwrap_or(0);
        PATTERN_LOCAL_Z + BRANCH_LOCAL_Z + deepest_output + 2
    }

    /// Union of all visible grid cells in this LayoutGraph's local coords.
    /// Match nodes contribute their `match_footprint` (recursive over
    /// nested sub-graphs); every other node contributes its rounded cell.
    /// Sub-layouts contribute their own inner_footprint offset by the owner
    /// node's grid position.
    pub fn inner_footprint(&self) -> Option<AABB> {
        // Whitespace the scope reserved is part of it: a branch that opened a
        // column is that much wider, and the arm around it has to make room.
        let mut bbox: Option<AABB> = (self.extent != IVec3::ZERO).then(|| AABB {
            min: IVec3::ZERO,
            max: self.extent,
        });
        for (id, ln) in &self.layout_nodes {
            let node_bbox = if self.is_match(id) {
                self.match_footprint(id)
            } else {
                Some(ln.shape.bbox().translated(ln.pos))
            };
            bbox = AABB::union_opt(bbox, node_bbox);
        }
        for (owner_id, sub) in &self.sub_layouts {
            let owner_pos = self.sub_layout_origin(owner_id);
            let sub_bbox = sub.inner_footprint().map(|b| b.translated(owner_pos));
            bbox = AABB::union_opt(bbox, sub_bbox);
        }
        bbox
    }

    /// How many Y rows a Pattern's branch occupies. A branch holding a nested
    /// Match is as tall as that Match's own arm stack, which is what lets
    /// growth propagate outward.
    fn branch_row_height(&self, pattern_id: &crate::model::node::Id) -> i32 {
        self.sub_layouts
            .get(pattern_id)
            .and_then(|s| s.inner_footprint())
            .map(|b| (b.max.y - b.min.y + 1).max(1))
            .unwrap_or(1)
    }

    /// Re-space a Match's Patterns so each arm clears the branch above it, plus
    /// whatever empty rows the user has asked to stand between them.
    ///
    /// Patterns are only ever *inserted* one row apart, so a branch that grew
    /// — because something nested inside it grew — would overlap its lower
    /// sibling. Re-spacing packs the arms by their actual heights instead.
    ///
    /// `settle_footprints` runs this bottom-up: an inner Match re-spaces its
    /// own arms first, which grows its branch's `inner_footprint`, which grows
    /// the enclosing arm, which re-spaces the outer Match. That chain is what
    /// makes growth cascade out of arbitrarily deep nesting.
    ///
    /// The order is `ENode::Match.patterns` and nothing else. That list is the
    /// arm order in the only sense the language has one — a Match takes the
    /// first arm that matches (`eval::eval_pattern_match`) — and reading it
    /// here is what makes the order on screen the order that decides. It used
    /// to sort by the rows it was about to overwrite, which is circular: two
    /// orders then existed, the list's and the picture's, and they drifted
    /// apart the moment an arm was inserted between two others, since
    /// `plus_pattern_below` drew it in the middle and appended it to the end.
    /// A Match could then take an arm other than the topmost one that matched.
    ///
    /// The first Pattern keeps its row, so the Match's origin stays put and
    /// the stack only ever grows in +Y. Its `gap_above` is therefore never
    /// read: there is no arm above it for the space to be between.
    ///
    /// Packing by height alone is what this used to do, and it is why a
    /// Pattern could be moved down and would spring straight back. The space
    /// between two arms is now a thing the user may state, and stating it is
    /// the only way it survives a branch growing beneath it.
    fn respace_match_patterns(&self, match_id: &crate::model::node::Id) -> Self {
        let ordered = self.match_pattern_ids(match_id);
        // The row the stack starts on, taken from the topmost arm that has
        // one. An arm listed without a layout node cannot be placed and is
        // stepped over, exactly as it was when this filtered them out first.
        let Some(first_row) = ordered
            .iter()
            .find_map(|pid| self.layout_nodes.get(pid).map(|ln| ln.pos.y))
        else {
            return self.clone_shape();
        };
        let mut layout_nodes = self.layout_nodes.clone();
        let mut row = first_row;
        for (index, pid) in ordered.iter().enumerate() {
            if index > 0 {
                row += layout_nodes.get(pid).map_or(0, |ln| ln.gap_above.max(0));
            }
            if let Some(ln) = layout_nodes.get_mut(pid) {
                ln.pos.y = row;
            }
            row += self.branch_row_height(pid);
        }
        Self {
            graph: self.graph.clone(),
            layout_nodes,
            extent: self.extent,
            sub_layouts: self.sub_layouts.clone(),
        }
    }

    /// Change the empty space above one arm by `delta` rows, never below none.
    ///
    /// Returns the layout and the row the arm will stand on once the settle
    /// pass has run, because that is what the caret follows. The row is not
    /// written here: `respace_match_patterns` owns every arm's row and would
    /// overwrite it, so what is written is the space it reads.
    ///
    /// The topmost arm refuses: its row is the Match's own origin
    /// (`recompute_match_pos`), and space above it would move the node rather
    /// than open a row inside it. Whoever wants the Match lower moves the
    /// Match.
    fn with_arm_gap_delta(&self, pattern_id: &crate::model::node::Id, delta: i32) -> (Self, IVec3) {
        let here = self
            .layout_nodes
            .get(pattern_id)
            .map(|ln| ln.pos)
            .unwrap_or(IVec3::ZERO);
        let Some(match_id) = self.parent_match_of(pattern_id) else {
            return (self.clone_shape(), here);
        };
        if self.match_pattern_ids(&match_id).first() == Some(pattern_id) {
            return (self.clone_shape(), here);
        }
        let mut layout_nodes = self.layout_nodes.clone();
        let Some(ln) = layout_nodes.get_mut(pattern_id) else {
            return (self.clone_shape(), here);
        };
        let was = ln.gap_above.max(0);
        ln.gap_above = (was + delta).max(0);
        let moved = ln.gap_above - was;
        (
            Self {
                graph: self.graph.clone(),
                layout_nodes,
                extent: self.extent,
                sub_layouts: self.sub_layouts.clone(),
            },
            here + IVec3::new(0, moved, 0),
        )
    }

    /// Hold one more empty row open above the arm standing at or below `cut`.
    ///
    /// INSERT mode's `Shift+Return` inside a Match. Outside one the same key
    /// opens a row across the whole scope (`plus_empty_slab`); inside, a row
    /// belongs to the arm stack and the scope keeps its height — the Match's
    /// footprint grows to cover the new row, which is what makes it the
    /// Match's whitespace rather than free space anything could be built on.
    ///
    /// `None` where there is no arm to open above: below the last arm there is
    /// nothing left to push down, and the topmost arm refuses for the reason
    /// `with_arm_gap_delta` gives.
    pub fn plus_arm_row(&self, match_id: &crate::model::node::Id, cut: i32) -> Option<Self> {
        let ordered = self.match_pattern_ids(match_id);
        let target = ordered
            .iter()
            .find(|pid| {
                self.layout_nodes
                    .get(*pid)
                    .is_some_and(|ln| ln.pos.y >= cut)
            })?
            .clone();
        if ordered.first() == Some(&target) {
            return None;
        }
        let mut layout_nodes = self.layout_nodes.clone();
        layout_nodes.get_mut(&target)?.gap_above += 1;
        Some(Self {
            graph: self.graph.clone(),
            layout_nodes,
            extent: self.extent,
            sub_layouts: self.sub_layouts.clone(),
        })
    }

    /// The Match whose footprint covers `cell`, if one does.
    ///
    /// What `Shift+Return` asks to know whether the row it is about to open
    /// belongs to an arm stack or to the scope. The footprint and not the
    /// arms themselves, so the answer is the same on an arm, on the Match's
    /// input band, and on the empty rows already held between two arms —
    /// everywhere, that is, that reads as being *inside* the Match.
    ///
    /// At most one can answer: `settle_footprints` pushes every intruder out
    /// of a footprint, and two Matches cannot overlap.
    pub fn match_containing(&self, cell: IVec3) -> Option<crate::model::node::Id> {
        self.layout_nodes
            .keys()
            .filter(|id| self.is_match(id))
            .find(|id| {
                self.match_footprint(id)
                    .is_some_and(|footprint| footprint.contains(cell))
            })
            .cloned()
    }

    /// Grid-space AABB (in this LayoutGraph's local coords) that a Match
    /// container claims. Aggregates all Pattern arms:
    ///   - Y: `sum over patterns of max(1, subgraph_y_extent)` stacked at the
    ///     Pattern's own y (patterns are assumed to occupy consecutive rows).
    ///   - X: union of every Pattern's sub-graph X extent, translated by the
    ///     Pattern's outer position.
    ///   - Z: from the Pattern's own first cell — its gap — out to its branch:
    ///     the branch origin sits `BRANCH_LOCAL_Z` behind the Pattern, so the
    ///     sub-graph Z range is offset by that, plus one cell of padding.
    /// Recursion via `inner_footprint` — inner matches inflate their host
    /// Pattern's sub-graph bbox and thus the outer footprint too.
    pub fn match_footprint(&self, match_id: &crate::model::node::Id) -> Option<AABB> {
        if !self.is_match(match_id) {
            return None;
        }
        let pattern_ids = self.match_pattern_ids(match_id);
        // The Match's own cells (input anchor, and its output behind the
        // branches) come from its shape; the arms are unioned in below.
        let mut bbox: Option<AABB> = self
            .layout_nodes
            .get(match_id)
            .map(|ln| ln.shape.bbox().translated(ln.pos));
        for pid in &pattern_ids {
            let Some(p_ln) = self.layout_nodes.get(pid) else {
                continue;
            };
            let p_pos = p_ln.pos;
            let sub = self.sub_layouts.get(pid);
            let sub_bbox = sub.and_then(|s| s.inner_footprint());
            let arm_y = self.branch_row_height(pid);
            let (x_min, x_max, z_max) = match sub_bbox {
                Some(b) => (b.min.x, b.max.x, b.max.z),
                None => (0, 0, 0),
            };
            let arm = AABB {
                // From the Pattern's own first cell — its gap — out past its
                // branch, plus the one padding cell the Match's output needs.
                min: IVec3::new(p_pos.x + x_min, p_pos.y, p_pos.z),
                max: IVec3::new(
                    p_pos.x + x_max,
                    p_pos.y + arm_y - 1,
                    p_pos.z + BRANCH_LOCAL_Z + z_max + 1,
                ),
            };
            bbox = AABB::union_opt(bbox, Some(arm));
        }
        bbox
    }

    /// Move `node_id` by `delta_pos`, applying the swap constraint: no two
    /// nodes may share a grid position. Existing nodes on the target are
    /// displaced (mirror delta), cascading recursively through matches.
    /// Returns the updated layout and the effective grid position of the
    /// primary node (which differs from `origin + delta` when the move
    /// jumped over a match).
    ///
    /// And `Blocked::Volume` where a face of the volume took the move away, in
    /// whole or on one axis of it — the origin, the far corner, or the entry
    /// and Output rows that bound everyone else in Z. Not where a node's own
    /// pin did: an Input that keeps its row is keeping a rule of its kind, and
    /// telling the user about the volume then would be telling them the wrong
    /// thing. Nor where the cascade gave up (`warn!`), which is an anomaly and
    /// not a refusal.
    pub fn move_node_delta(
        &self,
        node_id: crate::model::node::Id,
        delta_pos: IVec3,
        widening: Widening,
    ) -> (Self, IVec3, Option<Blocked>) {
        let Some(primary_ln) = self.layout_nodes.get(&node_id) else {
            return (self.clone_shape(), IVec3::ZERO, None);
        };
        let primary_origin = primary_ln.pos;
        // How far the node reaches past the cell it is addressed by. What
        // bounds a move is the whole of what a node occupies and not its
        // address: a call's body lies across all of its inputs, and a Match's
        // envelope runs to the back of its deepest branch.
        let span = self
            .node_footprint(&node_id)
            .map(|fp| fp.max - primary_origin)
            .unwrap_or(IVec3::ZERO);
        // The far face, where there is one. `None` is not "unbounded space" but
        // "not this edit's business": see `Widening`.
        let far = match widening {
            Widening::Refused => Some(self.extent),
            Widening::Allowed => None,
        };
        // An arm's row is not its own to set. `respace_match_patterns` derives
        // every arm's row from the arms above it, so writing one here would be
        // overwritten by the next settle — which is exactly what used to
        // happen, and why a Pattern moved up or down sprang straight back.
        //
        // What a vertical move means for an arm is therefore the space above
        // it, not its position, and that is what is edited. Only for a move
        // that is purely vertical: an arm travelling in X or Z is moving the
        // whole stack (see `move_group`) and has nothing to do with spacing.
        if self.is_pattern(&node_id) && delta_pos.x == 0 && delta_pos.z == 0 {
            let (layout, row) = self.with_arm_gap_delta(&node_id, delta_pos.y);
            return (layout, row, None);
        }
        // Inputs are pinned to the entry row (Y=0, Z=0) and may only be
        // reordered along X; a Tunnel is the same thing one scope in, so it
        // takes the same pin. A BranchInput is pinned outright: it must stay
        // at branch-local (0,0,0). The Output is pinned to X=0 and Y=0 (Kap.
        // 3.2.4, Anhang A.2) and keeps only the Z rule below; where it ends up
        // in Z is `settle_output`'s to say. Every other node type has to stay
        // beyond the entry row (Z >= 1). Layout space is non-negative, so X and
        // Y are clamped at 0 as well.
        //
        // `at_face` keeps apart the two kinds of no below: the pins by node
        // type are the node's own rule, the Z rule and the clamp after it are
        // the volume's, and only the second is `Blocked::Volume`.
        let mut at_face = false;
        let delta_pos = match self.graph.nodes.get(&node_id) {
            Some(
                crate::model::node::ENode::Input { .. } | crate::model::node::ENode::Tunnel { .. },
            ) => IVec3::new(delta_pos.x, 0, 0),
            Some(crate::model::node::ENode::BranchInput { .. }) => IVec3::ZERO,
            node => {
                // Z=0 is the entry row and the Output's Z is the Output's alone,
                // so everything else lives strictly between them.
                let target_z = primary_origin.z + delta_pos.z;
                let output_z = self.output_z();
                let z = if target_z <= 0 || output_z.is_some_and(|s| target_z + span.z >= s) {
                    0
                } else {
                    delta_pos.z
                };
                at_face = z != delta_pos.z;
                if matches!(node, Some(crate::model::node::ENode::Output { .. })) {
                    IVec3::new(0, 0, z)
                } else {
                    IVec3::new(delta_pos.x, delta_pos.y, z)
                }
            }
        };
        // The moved node alone, and on both faces now: layout space starts at
        // the origin and the volume ends at its far corner, so a shove against
        // either is simply no shove on that axis — the same answer the pins
        // above give.
        //
        // Z is left to the pin, which is stricter than the extent would be: the
        // last layer belongs to the Output alone, so a node has to stop one short
        // of the far face rather than on it.
        let clamp_axis = |origin: i32, reach: i32, limit: Option<i32>, delta: i32| {
            let target = origin + delta;
            if target < 0 || limit.is_some_and(|l| target + reach > l) {
                0
            } else {
                delta
            }
        };
        let clamped = IVec3::new(
            clamp_axis(primary_origin.x, span.x, far.map(|f| f.x), delta_pos.x),
            clamp_axis(primary_origin.y, span.y, far.map(|f| f.y), delta_pos.y),
            delta_pos.z,
        );
        at_face |= clamped != delta_pos;
        let delta_pos = clamped;
        let blocked = at_face.then_some(Blocked::Volume);
        let occupancy = self.occupancy_map();

        let primary_delta = self.jump_delta(&occupancy, &node_id, primary_origin, delta_pos);

        // Layout space is the non-negative octant and the volume bounds it on
        // the far side; the clamp above speaks for the moved node alone.
        // Everyone else who moves here moves because that one asked for it — a
        // sibling arm carried along, a multi-cell owner riding out of its own
        // cell in the mover's direction — and nothing clamps those. A target
        // where any cell of a node would stand outside is a move that cannot be
        // placed, and no half of it is worth keeping: it is dropped whole, the
        // way a plan conflict is. Without a `warn!`, because it is a refusal
        // and not an anomaly, and `settle_footprints` already reads an
        // unchanged position as "refused" and stops asking — but with the
        // reason, which a shove hands on to the key bar.
        //
        // Cells and not addresses, for the reason `span` gives above. Read from
        // the pre-move footprint and stepped by the move, because that is the
        // same box in a different place — nothing about a move reshapes a node.
        let outside_volume = |id: &crate::model::node::Id, target: IVec3| {
            let Some(fp) = self.node_footprint(id) else {
                return target.cmplt(IVec3::ZERO).any();
            };
            let origin = self
                .layout_nodes
                .get(id)
                .map(|ln| ln.pos)
                .unwrap_or(IVec3::ZERO);
            let step = target - origin;
            (fp.min + step).cmplt(IVec3::ZERO).any()
                || far.is_some_and(|f| (fp.max + step).cmpgt(f).any())
        };

        let mut plan: std::collections::HashMap<crate::model::node::Id, IVec3> =
            std::collections::HashMap::new();
        let mut worklist: std::collections::VecDeque<crate::model::node::Id> =
            std::collections::VecDeque::new();
        for (id, d) in self.move_group(&node_id, primary_delta) {
            let origin = self
                .layout_nodes
                .get(&id)
                .map(|ln| ln.pos)
                .unwrap_or(IVec3::ZERO);
            let target = origin + d;
            if outside_volume(&id, target) {
                return (self.clone_shape(), primary_origin, Some(Blocked::Volume));
            }
            plan.insert(id.clone(), target);
            worklist.push_back(id);
        }

        let mut iterations = 0usize;
        while let Some(cur) = worklist.pop_front() {
            iterations += 1;
            if iterations > 128 {
                warn!("move_node_delta: aborted after 128 iterations");
                return (self.clone_shape(), primary_origin, None);
            }
            let Some(new_pos) = plan.get(&cur).copied() else {
                continue;
            };
            let key = new_pos;
            let Some(occ) = occupancy.get(&key) else {
                continue;
            };
            if *occ == cur || plan.contains_key(occ) {
                continue;
            }
            let occ_origin = self
                .layout_nodes
                .get(occ)
                .map(|ln| ln.pos)
                .unwrap_or(IVec3::ZERO);
            let cur_origin = self
                .layout_nodes
                .get(&cur)
                .map(|ln| ln.pos)
                .unwrap_or(IVec3::ZERO);
            let cur_delta = new_pos - cur_origin;
            // Section-swap for multi-cell owners: the owner rides in the same
            // direction as the intruder so its footprint fully vacates the
            // target cell (mirror delta would leave residual overlap when
            // the owner is wider than the mover's step).
            let occ_is_multi = self
                .node_footprint(occ)
                .map(|b| b.cells().count() > 1)
                .unwrap_or(false);
            let raw_swap = if occ_is_multi { cur_delta } else { -cur_delta };
            let swap_delta = self.jump_delta(&occupancy, occ, occ_origin, raw_swap);
            for (id, d) in self.move_group(occ, swap_delta) {
                if plan.contains_key(&id) {
                    warn!("move_node_delta: plan conflict, aborted");
                    return (self.clone_shape(), primary_origin, None);
                }
                let origin = self
                    .layout_nodes
                    .get(&id)
                    .map(|ln| ln.pos)
                    .unwrap_or(IVec3::ZERO);
                let target = origin + d;
                if outside_volume(&id, target) {
                    return (self.clone_shape(), primary_origin, Some(Blocked::Volume));
                }
                plan.insert(id.clone(), target);
                worklist.push_back(id);
            }
        }

        let moved = Self {
            graph: self.graph.clone(),
            layout_nodes: self
                .layout_nodes
                .iter()
                .map(|(id, ln)| {
                    let new_pos = plan.get(id).copied().unwrap_or(ln.pos);
                    (
                        id.clone(),
                        LayoutNode {
                            node_id: id.clone(),
                            pos: new_pos,
                            shape: ln.shape.clone(),
                            gap_above: ln.gap_above,
                        },
                    )
                })
                .collect(),
            extent: self.extent,
            sub_layouts: self.sub_layouts.clone(),
        };

        let mut match_ids: std::collections::HashSet<crate::model::node::Id> =
            std::collections::HashSet::new();
        for id in plan.keys() {
            if self.is_pattern(id) {
                if let Some(mid) = self.parent_match_of(id) {
                    match_ids.insert(mid);
                }
            }
            if self.is_match(id) {
                match_ids.insert(id.clone());
            }
        }
        let after_recompute = match_ids
            .iter()
            .fold(moved, |acc, mid| acc.recompute_match_pos(mid));

        let effective_primary = plan.get(&node_id).copied().unwrap_or(primary_origin);
        (after_recompute, effective_primary, blocked)
    }

    fn clone_shape(&self) -> Self {
        Self {
            graph: self.graph.clone(),
            layout_nodes: self.layout_nodes.clone(),
            extent: self.extent,
            sub_layouts: self.sub_layouts.clone(),
        }
    }

    /// Every node of this scope whose footprint is more than a single cell, and
    /// which therefore has an inside for something to be in the wrong half of.
    ///
    /// Nearly all of them: a Match, a multi-input call, and equally the two
    /// cells a Tunnel or a Constant claims for what it declares and the anchor
    /// behind it.
    ///
    /// Sorted by id. `settle_footprints` settles the owners one after another,
    /// and every push changes the layout the next owner measures — so the order
    /// is part of the result, and it must not be the hash map's.
    fn multi_cell_owners(&self) -> Vec<crate::model::node::Id> {
        let mut owners: Vec<crate::model::node::Id> = self
            .layout_nodes
            .keys()
            .filter(|id| {
                self.node_footprint(id)
                    .map(|b| b.cells().count() > 1)
                    .unwrap_or(false)
            })
            .cloned()
            .collect();
        owners.sort();
        owners
    }

    /// The node standing in `owner_id`'s footprint that has to give way, if one
    /// is standing there.
    ///
    /// Asked twice and answered once: `settle_footprints` asks in order to push,
    /// `footprints_settled` asks in order to find out whether there is anything
    /// left to push. Two copies of this rule would be two rules.
    ///
    /// Patterns of a Match ride along with their parent, so they are never
    /// intruders — not in their own Match's footprint and not in anyone else's.
    /// `move_node_delta` reads a vertical move of an arm as a change to the
    /// space above it rather than to its row, so an arm offered a push would
    /// absorb it as spacing and sit exactly where it was, and the settle loop
    /// would spin to its cap. For non-match owners there are no other related
    /// ids.
    ///
    /// A BranchInput and an Output are skipped for the same kind of reason:
    /// neither can be displaced, so picking one only spins that loop. A
    /// BranchInput is pinned to its branch origin; the Output is placed by
    /// `settle_output` a moment later, which pulls it behind the deepest footprint
    /// anyway, and `move_node_delta` refuses every move into its row.
    ///
    /// **Two tests, and which one applies is the owner's answer.** A node whose
    /// own position stands inside the footprint is in the wrong place outright,
    /// and that is the rule for every owner. It is also an asymmetric rule,
    /// deliberately: a position is a node's address, a new node is only ever
    /// built on a free cell, and so what is built stays where it was asked for
    /// and what was already there gives way. A node that merely reaches in with
    /// a cell is *not* in the wrong place by that rule — both nodes stand on
    /// free cells and there is nothing to choose between them.
    ///
    /// Unless what it reaches into cannot step aside. The entry row is
    /// furniture — it is where a scope takes its values in, and it is pinned to
    /// Y=0, Z=0 for exactly that reason — so nothing may lie across it, and
    /// since it cannot move out of the way, the other one does. True for the two
    /// kinds that are an entry row: an Input in the root scope, a Tunnel one
    /// scope in.
    ///
    /// When several are in the way, the one with the smallest address goes
    /// first, the id breaking a tie — the order `hop_candidates` uses. Which one
    /// is pushed first decides where the others end up, so the choice is part of
    /// the layout, and it must not be the hash map's.
    fn footprint_intruder(&self, owner_id: &crate::model::node::Id) -> Option<Intruder> {
        let bbox = self.node_footprint(owner_id)?;
        let related: Vec<crate::model::node::Id> = if self.is_match(owner_id) {
            self.match_pattern_ids(owner_id)
        } else {
            vec![]
        };
        let entry_row_owner = matches!(
            self.graph.nodes.get(owner_id),
            Some(
                crate::model::node::ENode::Input { .. } | crate::model::node::ENode::Tunnel { .. }
            )
        );
        self.layout_nodes
            .iter()
            .filter_map(|(id, ln)| {
                if id == owner_id || related.contains(id) || self.is_pattern(id) {
                    return None;
                }
                if matches!(
                    self.graph.nodes.get(id),
                    Some(
                        crate::model::node::ENode::BranchInput { .. }
                            | crate::model::node::ENode::Output { .. }
                    )
                ) {
                    return None;
                }
                let pos = ln.pos;
                let footprint = self.node_footprint(id)?;
                let inside = bbox.contains(pos);
                if inside || (entry_row_owner && bbox.intersects(&footprint)) {
                    Some(Intruder {
                        id: id.clone(),
                        inside,
                        pos,
                        footprint,
                    })
                } else {
                    None
                }
            })
            .min_by(|a, b| {
                (a.pos.x, a.pos.y, a.pos.z, &a.id).cmp(&(b.pos.x, b.pos.y, b.pos.z, &b.id))
            })
    }

    /// Whether every multi-cell footprint in this scope and in every scope
    /// nested in it is clear of intruders.
    ///
    /// What an edit that may not widen is held to, alongside `within_extent`.
    /// `settle_footprints` pushes every intruder out, so this is true after a
    /// pass that finished — and false after one that could not, which with a
    /// bounded volume is a real outcome: a push whose every exit lies outside
    /// the volume is refused, and the intruder stays where it was. Two nodes on
    /// one cell is not a layout to keep, and there is nothing to repair it into,
    /// so the edit that asked for it is dropped whole.
    pub fn footprints_settled(&self) -> bool {
        self.multi_cell_owners()
            .iter()
            .all(|id| self.footprint_intruder(id).is_none())
            && self
                .sub_layouts
                .values()
                .all(|sub| sub.footprints_settled())
    }

    /// Push external nodes out of every multi-cell node footprint, bottom-up.
    /// Applies to any node whose `node_footprint` has volume > 1, which is
    /// nearly all of them: a match, a multi-input call, and equally the two
    /// cells a Tunnel or a Constant claims for what it declares and the anchor
    /// behind it. Recurses into `sub_layouts` first, so inner owners settle
    /// before their container measures its own footprint.
    ///
    /// At each level, for every such owner: ask `footprint_intruder` who is in
    /// the way — that is where *being in the way* is defined, and it is asked
    /// rather than repeated here — and bump them out past the owner's far face,
    /// along the axis on which the intruder's origin lies furthest from the
    /// owner's. Only ever in the positive direction, a tie going Z, then X,
    /// then Y; an Input or a Tunnel only along X, the one axis its pin leaves
    /// it. Every push goes through `move_node_delta`, so cascading collisions
    /// resolve automatically and every push is bound by the same rules a move
    /// is. Iterates until stable (128-step cap).
    ///
    /// `widening` is handed straight to those pushes and decides what happens at
    /// the volume's far face: the cascade of an edit that asked for room may
    /// widen the scope, the cascade of a move may not. Under `Refused` a push
    /// with no exit inside the volume is refused, this loop reads the unchanged
    /// position and stops, and the intruder is left standing — which is why an
    /// edit under that policy is only kept if `footprints_settled` afterwards
    /// says the pass actually finished.
    ///
    /// Between the recursion and the intruder pass, every Match at this level
    /// re-spaces its arms (`respace_match_patterns`) and aligns its branch
    /// Outputs on one back wall (`harmonize_match_outputs`). By then the
    /// branches below have settled, so their heights and depths are final —
    /// that ordering is what carries growth out of nested Matches into their
    /// enclosing ones, and it is why the intruder pass measures every arm as
    /// deep as it will be drawn.
    ///
    /// Under `Flow::Kept` the intruder pass alternates with `restore_flow`,
    /// which pushes consumers back behind what they read, until neither moves
    /// anything (32-round cap). Each can undo the other — a consumer pushed back
    /// may land in a footprint, an intruder pushed out may overtake a consumer —
    /// so one round of each is not enough.
    pub fn settle_footprints(&self, widening: Widening, flow: Flow<'_>) -> Self {
        let settled_subs: std::collections::HashMap<crate::model::node::Id, LayoutGraph> = self
            .sub_layouts
            .iter()
            .map(|(k, v)| (k.clone(), v.settle_footprints(widening, flow)))
            .collect();
        let layout = Self {
            graph: self.graph.clone(),
            layout_nodes: self.layout_nodes.clone(),
            extent: self.extent,
            sub_layouts: settled_subs,
        };
        // Branch heights are final now, so pack every arm stack before any
        // footprint is measured below. Sorted by id, for the reason
        // `multi_cell_owners` gives: each fold step hands its layout to the
        // next, so the order is part of the result.
        let mut match_ids: Vec<crate::model::node::Id> = layout
            .layout_nodes
            .keys()
            .filter(|id| layout.is_match(id))
            .cloned()
            .collect();
        match_ids.sort();
        let mut layout = match_ids
            .iter()
            .fold(layout, |acc, mid| {
                acc.respace_match_patterns(mid).recompute_match_pos(mid)
            })
            .harmonize_match_outputs();
        for _ in 0..32 {
            let next = layout.pushed_out(widening).restore_flow(flow, widening);
            let stable = next.layout_nodes.iter().all(|(id, ln)| {
                layout
                    .layout_nodes
                    .get(id)
                    .is_some_and(|old| old.pos == ln.pos)
            });
            layout = next;
            if stable {
                break;
            }
        }
        layout.settle_output()
    }

    /// One intruder pass of `settle_footprints` over this scope alone: every
    /// multi-cell owner, in id order, has what stands inside it pushed out.
    fn pushed_out(&self, widening: Widening) -> Self {
        let mut layout = self.clone_shape();
        let owner_ids = layout.multi_cell_owners();
        for owner_id in &owner_ids {
            for _ in 0..128 {
                let Some(bbox) = layout.node_footprint(owner_id) else {
                    break;
                };
                let Some(owner_pos) = layout.layout_nodes.get(owner_id).map(|ln| ln.pos) else {
                    break;
                };
                let Some(Intruder {
                    id: intruder_id,
                    inside,
                    pos: ipos,
                    footprint: ibox,
                }) = layout.footprint_intruder(owner_id)
                else {
                    break;
                };
                // What the exit is measured from: the cell the node stands on,
                // where standing there is what is in the way; its whole extent,
                // where the overlap is a cell of it reaching across a line its
                // position is nowhere near. Clearing the first is the shorter
                // move of the two, and it is the one the layout has always
                // made.
                let from = if inside { AABB::point(ipos) } else { ibox };
                // Both kinds that stand on an entry row are pinned to Y=0,
                // Z=0, so X is the only way they can go. Offering them any
                // other direction would have `move_node_delta` refuse it and
                // the intruder stay inside the footprint.
                let on_entry_row = matches!(
                    layout.graph.nodes.get(&intruder_id),
                    Some(
                        crate::model::node::ENode::Input { .. }
                            | crate::model::node::ENode::Tunnel { .. }
                    )
                );
                // The intruder goes on in the direction it already lies from
                // the owner: the axis on which its origin is furthest from the
                // owner's. Compared with sign and not by magnitude, because a
                // displacement only ever runs in the positive direction, and an
                // offset against it is one the push could not follow. A tie
                // goes Z, then X, then Y — deeper is where the dataflow points,
                // sideways keeps the floor, and down crosses rows.
                //
                // One axis and no fallback. A push the rules refuse leaves the
                // intruder where it was, and the edit is judged by that
                // (`footprints_settled`), rather than the push trying the
                // directions the layout did not point it in.
                let axis = if on_entry_row {
                    Axis::X
                } else {
                    let offset = ipos - owner_pos;
                    [Axis::Z, Axis::X, Axis::Y]
                        .into_iter()
                        .reduce(|best, a| {
                            if a.of(offset) > best.of(offset) {
                                a
                            } else {
                                best
                            }
                        })
                        .unwrap_or(Axis::Z)
                };
                // Out past the owner's far face on that axis. Never zero: what
                // is pushed overlaps the footprint, so it starts at or before
                // that face.
                let delta = axis.unit() * (axis.of(bbox.max) + 1 - axis.of(from.min));
                // A push the constraints refuse is not worth repeating —
                // nothing about the next iteration would differ, and the cap
                // is there to catch a runaway, not to poll one.
                let Some(pushed) = layout.pushed(&intruder_id, delta, widening) else {
                    break;
                };
                layout = pushed;
            }
        }
        layout
    }

    /// Push `id` by `delta`, the way the settle pushes: through
    /// `move_node_delta`, so the cascade and every rule a move is bound by come
    /// with it. `None` when the push is refused and `id` did not move.
    ///
    /// The Output's row is the Output's alone, and `move_node_delta` refuses
    /// every move onto or past it. Under `Allowed` the Output is what gives way
    /// to a push back: it is the consumer of everything in its scope, so it
    /// stands behind whatever was pushed — the same thing `settle_output` makes
    /// of it at the end, done first so the push is not refused for it. Under
    /// `Refused` it stays, the push is refused, and so is the edit. A refused
    /// push leaves no step back of the Output behind either: it was room for a
    /// push that did not happen.
    fn pushed(
        &self,
        id: &crate::model::node::Id,
        delta: IVec3,
        widening: Widening,
    ) -> Option<Self> {
        let origin = self.layout_nodes.get(id)?.pos;
        let staged = match self.node_footprint(id) {
            Some(fp) if delta.z > 0 && widening == Widening::Allowed => {
                self.with_output_behind(fp.max.z + delta.z)
            }
            _ => self.clone_shape(),
        };
        let (moved, _, _) = staged.move_node_delta(id.clone(), delta, widening);
        (moved.layout_nodes.get(id).map(|ln| ln.pos) != Some(origin)).then_some(moved)
    }

    /// Push consumers back until every edge in this scope runs forward in Z.
    ///
    /// Kap. 3.2.1: *a node lies at a higher Z than every node whose result it
    /// consumes, directly or indirectly.* Where a push of the settle — or the
    /// growth of a Match's branches — has brought a producer level with or
    /// behind a consumer, the consumer goes back by exactly as much as that
    /// edge needs. Directly is all that is asked; *indirectly* follows by
    /// transitivity, because a consumer pushed back is a producer in its own
    /// right and its own edges are asked next.
    ///
    /// Only the edges whose producer stands in this scope. Their consumer
    /// stands here too, or is a Tunnel one scope in — an edge crosses into a
    /// branch through a Tunnel and nowhere else — and a Tunnel is pinned to its branch's entry row — so what goes back for
    /// it is the Match that owns the branch, and the Tunnel with it. An edge
    /// whose two ends both lie in a branch was the branch's own settle's
    /// business, and nothing at this level moves one end against the other.
    ///
    /// The Output is not pushed here: `settle_output` puts it behind everything
    /// in its scope at the end of every settle, and that includes whatever it
    /// reads.
    ///
    /// A push that is refused leaves that edge running backwards, and the pass
    /// moves on to the next one. Whether that is acceptable is the caller's to
    /// judge — `GraphState::resettle_bounded` holds a shove to *no worse*.
    ///
    /// Edges in sorted order, for the reason `multi_cell_owners` gives.
    fn restore_flow(&self, flow: Flow<'_>, widening: Widening) -> Self {
        let Flow::Kept(edges) = flow else {
            return self.clone_shape();
        };
        let mut sorted: Vec<(&crate::model::anchor::Id, &crate::model::anchor::Id)> =
            edges.iter().map(|(to, from)| (from, to)).collect();
        sorted.sort();
        let mut layout = self.clone_shape();
        let mut unrepaired: std::collections::HashSet<(
            &crate::model::anchor::Id,
            &crate::model::anchor::Id,
        )> = std::collections::HashSet::new();
        for _ in 0..128 {
            let backward = sorted.iter().find_map(|&(from, to)| {
                if unrepaired.contains(&(from, to)) {
                    return None;
                }
                let consumer = layout.consumer_in_scope(from, to)?;
                let from_z = layout.anchor_cell(from)?.z;
                let to_z = layout.anchor_cell(to)?.z;
                (from_z >= to_z).then_some((from, to, consumer, from_z + 1 - to_z))
            });
            let Some((from, to, consumer, dz)) = backward else {
                break;
            };
            match layout.pushed(&consumer, IVec3::new(0, 0, dz), widening) {
                Some(pushed) => layout = pushed,
                None => {
                    unrepaired.insert((from, to));
                }
            }
        }
        layout
    }

    /// The node of this scope that has to go back for the edge `from` → `to`
    /// to run forward, if the edge is this scope's to keep: see
    /// `restore_flow`. `None` for an edge whose producer stands elsewhere, and
    /// for one into the Output.
    fn consumer_in_scope(
        &self,
        from: &crate::model::anchor::Id,
        to: &crate::model::anchor::Id,
    ) -> Option<crate::model::node::Id> {
        let producer = self.try_layout_anchor(from)?.node_id;
        if !self.layout_nodes.contains_key(&producer) {
            return None;
        }
        let consumer = self.try_layout_anchor(to)?.node_id;
        match self.context_of_node(&consumer)?.as_slice() {
            [] if matches!(
                self.graph.nodes.get(&consumer),
                Some(crate::model::node::ENode::Output { .. })
            ) =>
            {
                None
            }
            [] => Some(consumer),
            [pattern] => self.parent_match_of(pattern),
            _ => None,
        }
    }

    /// Pin the Output to the scope's terminal corner: X=0 always, and Z far
    /// enough back that every other node stands in front of it.
    ///
    /// `deepest_z` is the maximum over every non-Output node's `node_footprint`
    /// max.z (so multi-cell owners — function calls, Match footprints
    /// extending into +Z — are contained too). The Output lands one cell beyond
    /// that (`deepest_z + 1`), matching the convention the swap constraint
    /// already produces. Expand-only on Z: the Output never moves back toward
    /// the wall, preserving the room already opened behind the graph.
    ///
    /// X is not a position the Output owns — it marks where the scope ends, not
    /// a column in it — so anything that drifted it sideways (a settle push, a
    /// node move) is undone here.
    fn settle_output(&self) -> Self {
        let Some(output_id) = self.output_id() else {
            return self.clone_shape();
        };
        let Some(output_ln) = self.layout_nodes.get(&output_id) else {
            return self.clone_shape();
        };
        let current_output_z = output_ln.pos.z;

        let mut deepest_z = i32::MIN;
        for id in self.layout_nodes.keys() {
            if *id == output_id {
                continue;
            }
            let Some(fp) = self.node_footprint(id) else {
                continue;
            };
            if fp.max.z > deepest_z {
                deepest_z = fp.max.z;
            }
        }
        let new_output_z = if deepest_z == i32::MIN {
            current_output_z
        } else {
            current_output_z.max(deepest_z + 1)
        };

        let mut layout = self.clone_shape();
        if let Some(ln) = layout.layout_nodes.get_mut(&output_id) {
            ln.pos.x = 0;
            ln.pos.y = 0;
            ln.pos.z = new_output_z;
        }
        // The extent is deliberately *not* written here. The Output stands on the
        // volume's last layer, so one that moved back needs the volume to
        // follow — but whether it may is the edit's answer and not this pass's:
        // `claiming_extent` records it for an edit that asked for room, and
        // `within_extent` refuses the whole edit for one that did not. A
        // normalisation that widened on its own is exactly what §1 is about.
        layout
    }

    /// Move this scope's Output back until it stands behind layer `z`, if it
    /// does not already. Expand-only, the way `settle_output` is, and for the
    /// same reason: the room behind the graph is never taken back.
    ///
    /// Writes no extent, for the reason `settle_output` gives.
    fn with_output_behind(&self, z: i32) -> Self {
        let mut layout = self.clone_shape();
        if let Some(output_id) = layout.output_id() {
            if let Some(ln) = layout.layout_nodes.get_mut(&output_id) {
                ln.pos.z = ln.pos.z.max(z + 1);
            }
        }
        layout
    }

    /// Layout-Z of this scope's Output, if it has one. The Output always sits on
    /// the scope's maximum Z and that row is reserved for it.
    pub fn output_z(&self) -> Option<i32> {
        let output_id = self.output_id()?;
        self.layout_nodes.get(&output_id).map(|ln| ln.pos.z)
    }
    /// The single Output node id of this LayoutGraph, if present.
    pub fn output_id(&self) -> Option<crate::model::node::Id> {
        self.layout_nodes
            .keys()
            .find(|id| {
                matches!(
                    self.graph.nodes.get(*id),
                    Some(crate::model::node::ENode::Output { .. })
                )
            })
            .cloned()
    }

    /// Align the Output of every Pattern under each Match at this level to
    /// a common position: the deepest sibling Output, i.e. the one at the
    /// greatest Z. Copies that reference Output's (x, z) onto every sibling Output
    /// so the match's back wall is a single flat plane and the Outputs stack
    /// exactly above each other (only Y differs). Nested matches are handled by
    /// `settle_footprints`'s recursion, so this only needs to touch matches
    /// owned at this level.
    ///
    /// Only ever outward: the reference is the maximum, so no Output is pulled
    /// forward here. The branch extents that have to follow are written by
    /// `claiming_extent`, for the reason `settle_output` gives.
    fn harmonize_match_outputs(&self) -> Self {
        let mut layout = self.clone_shape();
        let match_ids: Vec<crate::model::node::Id> = layout
            .layout_nodes
            .keys()
            .filter(|id| layout.is_match(id))
            .cloned()
            .collect();
        for match_id in &match_ids {
            let pattern_ids = layout.match_pattern_ids(match_id);
            // Reference = the sibling Output furthest back (largest Z).
            let mut reference: Option<(i32, i32)> = None;
            for pid in &pattern_ids {
                let Some(sub) = layout.sub_layouts.get(pid) else {
                    continue;
                };
                let Some(output_id) = sub.output_id() else {
                    continue;
                };
                let Some(ln) = sub.layout_nodes.get(&output_id) else {
                    continue;
                };
                if reference.map(|(_, z)| ln.pos.z > z).unwrap_or(true) {
                    reference = Some((ln.pos.x, ln.pos.z));
                }
            }
            let Some((ref_x, ref_z)) = reference else {
                continue;
            };
            for pid in &pattern_ids {
                let Some(sub) = layout.sub_layouts.get_mut(pid) else {
                    continue;
                };
                let Some(output_id) = sub.output_id() else {
                    continue;
                };
                if let Some(ln) = sub.layout_nodes.get_mut(&output_id) {
                    ln.pos.x = ref_x;
                    ln.pos.z = ref_z;
                }
            }
        }
        layout
    }

    /// Adjust a Y-direction delta so the mover jumps over the entire Y range
    /// of any Match footprint it would land on. Cascades through nested
    /// matches. For X/Z deltas or non-Match collisions the nominal delta
    /// is returned unchanged. Same-match sibling collisions also pass through
    /// unchanged so an intra-stack Y-swap can happen.
    fn jump_delta(
        &self,
        occupancy: &std::collections::HashMap<IVec3, crate::model::node::Id>,
        mover: &crate::model::node::Id,
        origin: IVec3,
        nominal_delta: IVec3,
    ) -> IVec3 {
        if nominal_delta.y == 0 {
            return nominal_delta;
        }
        let step = if nominal_delta.y > 0 { 1 } else { -1 };
        let mut target = origin + nominal_delta;
        for _ in 0..32 {
            let key = target;
            let Some(occ) = occupancy.get(&key) else {
                return target - origin;
            };
            if occ == mover {
                return target - origin;
            }
            // Resolve which match's footprint we've hit (occ is either the
            // match itself or a Pattern child of one).
            let match_id = if self.is_match(occ) {
                Some(occ.clone())
            } else if self.is_pattern(occ) {
                self.parent_match_of(occ)
            } else {
                None
            };
            let Some(match_id) = match_id else {
                return target - origin;
            };
            // Same-match intra-stack Y-swap: let it through.
            if self.is_pattern(mover) && self.parent_match_of(mover) == Some(match_id.clone()) {
                return target - origin;
            }
            let Some(bbox) = self.match_footprint(&match_id) else {
                return target - origin;
            };
            // Clamp the upward jump at 0: layout space has no negative row.
            target.y = if step > 0 {
                bbox.max.y + step
            } else {
                (bbox.min.y + step).max(0)
            };
        }
        nominal_delta
    }

    /// Compute the co-moving group for a seed node.
    /// - Match seed: seed plus all its Pattern children with the same
    ///   delta (rigid block; sub-layouts follow via Pattern-local coords).
    /// - Non-Pattern seed: `{seed}`.
    /// - Pattern with Y-only delta: `{seed}` (row change is per-pattern).
    /// - Pattern with XZ delta: seed plus all sibling Patterns of the same
    ///   match, all with the XZ delta (siblings without the Y component).
    fn move_group(
        &self,
        seed: &crate::model::node::Id,
        seed_delta: IVec3,
    ) -> Vec<(crate::model::node::Id, IVec3)> {
        if self.is_match(seed) {
            let mut group: Vec<(crate::model::node::Id, IVec3)> = vec![(seed.clone(), seed_delta)];
            for pid in self.match_pattern_ids(seed) {
                group.push((pid, seed_delta));
            }
            return group;
        }
        if !self.is_pattern(seed) {
            return vec![(seed.clone(), seed_delta)];
        }
        let xz_zero = seed_delta.x == 0 && seed_delta.z == 0;
        if xz_zero {
            return vec![(seed.clone(), seed_delta)];
        }
        let Some(match_id) = self.parent_match_of(seed) else {
            return vec![(seed.clone(), seed_delta)];
        };
        // Sibling patterns co-move on XZ, and the parent Match must follow
        // so its footprint stays aligned during the swap-cascade phase.
        let xz_delta = IVec3::new(seed_delta.x, 0, seed_delta.z);
        let mut group: Vec<(crate::model::node::Id, IVec3)> = self
            .match_pattern_ids(&match_id)
            .into_iter()
            .map(|sid| {
                let d = if sid == *seed { seed_delta } else { xz_delta };
                (sid, d)
            })
            .collect();
        group.push((match_id, xz_delta));
        group
    }

    /// Wire `from` into `to`, `to` being an input anchor.
    ///
    /// *Wire*, not *add*. An input anchor takes at most one incoming edge —
    /// a structural invariant of the language, which the graph has to satisfy
    /// at every moment and not merely when the user stops editing — so the new
    /// edge takes the place of whatever already arrives at `to`. The edge table
    /// is keyed by the arriving end and holds one source per input, so that is
    /// what an insert does; nothing has to clear the way first.
    ///
    /// Refusing the drag would satisfy the same invariant and strand the
    /// user: an edge cannot be deleted on its own, only along with one of the
    /// nodes it joins (`ExprGraph::minus_node`), so a wired input could never
    /// be re-aimed at anything. Replacing keeps the invariant true throughout,
    /// which is what the invariant asks for.
    ///
    /// It happens here rather than at the drag, because this is the one door
    /// an edge comes through and a rule kept at the door cannot be walked
    /// past. What used to be allowed through it — a second producer on one
    /// input — left `eval_next_step` comparing a count of edges against a
    /// count of anchors and never finding them equal, so `Next` went dead
    /// with nothing said.
    ///
    /// The second invariant kept here is *no cycles, not even across hierarchy
    /// levels*, and that one is **refused**, not repaired: `None` is an edge
    /// that would close a cycle — or, the third, one that would run against
    /// the flow (`edge_runs_forward`). There is no edge to replace it with that the
    /// user could have meant, and the graph stays valid by staying as it was.
    /// Asked on the flattened program, because a cycle may run out of a Match,
    /// into one of its own branches through a Tunnel, and back out through the
    /// branch's `Output` (see `ExprGraph::producers_of`).
    ///
    /// Before this door kept it, the cycle was caught three times *afterwards*
    /// — as `Pending` in inference, as E6 in the lint, and not at all in the
    /// evaluator. Those stay, but as a net under a bug in the editor, not as
    /// the way the language is kept.
    ///
    /// `self` is the root scope: it is the one that records every edge, and
    /// the only one whose flattened graph holds both ends of a wire into a
    /// branch.
    pub fn plus_edge(
        &self,
        from: crate::model::anchor::Id,
        to: crate::model::anchor::Id,
    ) -> Option<Self> {
        // The half of the stored direction the table cannot state: both ends of
        // an edge are an `anchor::Id`, so only this can tell that `to` is the
        // consuming one. Asked here and not in `ExprGraph::plus_edge` because a
        // Tunnel's input belongs to a scope one level in and is absent from the
        // root graph's own anchor table — `try_layout_anchor` is what reaches
        // across, and it lives here.
        debug_assert!(
            matches!(
                self.try_layout_anchor(&to).map(|a| a.anchor),
                Some(crate::model::anchor::EAnchor::Input(_))
            ),
            "plus_edge: edges are stored output -> input"
        );
        if self.flattened_graph().closes_cycle(&from, &to) || !self.edge_runs_forward(&from, &to) {
            return None;
        }
        Some(Self {
            graph: self.graph.plus_edge(from, to),
            layout_nodes: self.layout_nodes.clone(),
            extent: self.extent,
            sub_layouts: self.sub_layouts.clone(),
        })
    }

    /// Whether an edge from `from` to `to` runs with the flow: the consuming
    /// anchor stands at a strictly higher Z than the producing one, in the
    /// coordinates all scopes share.
    ///
    /// The rule is Kap. 3.2.1's — *a node lies at a higher Z than every node
    /// whose result it consumes* — asked of anchors rather than of positions.
    /// A node reaches over more than one cell: its input anchors stand at its
    /// front and its output anchor at its back. So "the consumer's input behind
    /// the producer's output" is "all of the consumer behind all of the
    /// producer", which is what the picture needs. Measured on positions, a
    /// consumer could stand behind a producer's front and still in front of its
    /// output, and its edge would run backwards.
    ///
    /// Directly is enough. *Directly or indirectly* follows by transitivity, and
    /// the one dependency that is not an edge — a Match on its branches'
    /// `Output`s — the layout already keeps: a Match's output anchor stands
    /// behind its deepest branch (`match_output_z`).
    ///
    /// An anchor the layout cannot place has no Z to be wrong about, so it
    /// passes. Refusing that is another door's business.
    ///
    /// Asked of the root scope, which records every edge and whose
    /// `anchor_cell` reaches into every branch.
    pub fn edge_runs_forward(
        &self,
        from: &crate::model::anchor::Id,
        to: &crate::model::anchor::Id,
    ) -> bool {
        match (self.anchor_cell(from), self.anchor_cell(to)) {
            (Some(from_cell), Some(to_cell)) => from_cell.z < to_cell.z,
            _ => true,
        }
    }

    /// Every edge that runs against the flow, as `(from, to)`.
    ///
    /// A set rather than a yes or no, because what a move is held to is *no
    /// worse*, not *clean*. A move may not turn an edge backwards; but the
    /// graph may already hold one — a graph is never held to a rule it was
    /// built before, and an edit that asked for room keeps the flow only as far
    /// as the volume lets `restore_flow` push — and if any backward edge
    /// anywhere refused every shove, the shove that would mend it would be
    /// refused too.
    pub fn backward_edges(
        &self,
    ) -> std::collections::HashSet<(crate::model::anchor::Id, crate::model::anchor::Id)> {
        self.graph
            .incoming_edge
            .iter()
            .filter(|(to, from)| !self.edge_runs_forward(from, to))
            .map(|(to, from)| (from.clone(), to.clone()))
            .collect()
    }

    /// Merge this scene's graph with every nested sub-layout's graph (recursively)
    /// into one flat `ExprGraph`. Pattern sub-scenes keep their nodes in `sub_layouts`
    /// — invisible to this scene's own `graph` — so evaluation, which walks a
    /// single `ExprGraph`, needs this combined view. The result's `output_node_id` stays
    /// this scene's root Output (folding starts from `self.graph`).
    pub fn flattened_graph(&self) -> crate::model::expr_graph::ExprGraph {
        self.sub_layouts
            .values()
            .fold(self.graph.clone(), |acc, sub| {
                acc.merged_with(sub.flattened_graph())
            })
    }

    pub fn plus_constant(
        &self,
        r#type: crate::model::r#type::EType,
        pos: IVec3,
        node_id_domain: NodeIdDomain,
        anchor_id_domain: AnchorIdDomain,
    ) -> (Self, NodeIdDomain, AnchorIdDomain) {
        let (anchor_id_domain, output_anchor_id) = anchor_id_domain.next_id();
        let (node_id_domain, node_id) = node_id_domain.next_id();
        let graph = self.graph.plus_node(
            node_id.clone(),
            crate::model::node::ENode::Constant {
                r#type,
                output_anchor: output_anchor_id,
            },
        );
        let layout = Self {
            graph,
            layout_nodes: self.layout_nodes.clone(),
            extent: self.extent,
            sub_layouts: self.sub_layouts.clone(),
        }
        ._plus_layout_node(&node_id, pos);
        (layout, node_id_domain, anchor_id_domain)
    }

    pub fn plus_type_cast(
        &self,
        r#type: Option<crate::model::r#type::EType>,
        pos: IVec3,
        node_id_domain: NodeIdDomain,
        anchor_id_domain: AnchorIdDomain,
    ) -> (Self, NodeIdDomain, AnchorIdDomain) {
        let (anchor_id_domain, input_anchor_id) = anchor_id_domain.next_id();
        let (anchor_id_domain, output_anchor_id) = anchor_id_domain.next_id();
        let (node_id_domain, node_id) = node_id_domain.next_id();
        let graph = self.graph.plus_node(
            node_id.clone(),
            crate::model::node::ENode::TypeCast {
                r#type,
                input_anchor: input_anchor_id,
                output_anchor: output_anchor_id,
            },
        );
        let layout = Self {
            graph,
            layout_nodes: self.layout_nodes.clone(),
            extent: self.extent,
            sub_layouts: self.sub_layouts.clone(),
        }
        ._plus_layout_node(&node_id, pos);
        (layout, node_id_domain, anchor_id_domain)
    }

    pub fn plus_function_call(
        &self,
        function_declaration: (
            crate::model::function_declaration::FunctionDeclarationId,
            &crate::model::function_declaration::FunctionDeclaration,
        ),
        pos: IVec3,
        node_id_domain: NodeIdDomain,
        anchor_id_domain: AnchorIdDomain,
    ) -> (Self, NodeIdDomain, AnchorIdDomain) {
        let (anchor_id_domain, input_anchor_ids) =
            function_declaration
                .1
                .inputs
                .iter()
                .fold::<(AnchorIdDomain, Vec<crate::model::anchor::Id>), _>(
                    (anchor_id_domain, vec![]),
                    |(anchor_id_domain, input_anchor_ids), _| {
                        let (anchor_id_domain, new_anchor_id) = anchor_id_domain.next_id();
                        (
                            anchor_id_domain,
                            input_anchor_ids
                                .into_iter()
                                .chain(vec![new_anchor_id])
                                .collect(),
                        )
                    },
                );
        let (anchor_id_domain, output_anchor_id) = anchor_id_domain.next_id();
        let (node_id_domain, node_id) = node_id_domain.next_id();
        let graph = self.graph.plus_node(
            node_id.clone(),
            crate::model::node::ENode::FunctionCall {
                function_declaration_id: function_declaration.0,
                input_anchors: input_anchor_ids,
                output_anchor: output_anchor_id,
            },
        );
        let layout = Self {
            graph,
            layout_nodes: self.layout_nodes.clone(),
            extent: self.extent,
            sub_layouts: self.sub_layouts.clone(),
        }
        ._plus_layout_node(&node_id, pos);
        (layout, node_id_domain, anchor_id_domain)
    }

    /// Create a `Match` container plus its initial `Pattern` child at `pos`.
    /// The Match's synthetic LayoutNode mirrors the lowest Pattern's pos so
    /// rendering can iterate `layout_nodes` uniformly. The Pattern is created
    /// with a fresh sub-graph (BranchInput + Output) and a matching entry in
    /// `sub_layouts[pattern_id]`. The branch volume starts behind the Pattern's
    /// own cells, so branch-local (0,0,0) — the BranchInput — is the cell
    /// adjoining the arm's type in +Z.
    pub fn plus_match(
        &self,
        pos: IVec3,
        node_id_domain: NodeIdDomain,
        anchor_id_domain: AnchorIdDomain,
    ) -> (Self, NodeIdDomain, AnchorIdDomain) {
        let (anchor_id_domain, match_input_anchor_id) = anchor_id_domain.next_id();
        let (anchor_id_domain, match_output_anchor_id) = anchor_id_domain.next_id();
        let (node_id_domain, match_node_id) = node_id_domain.next_id();
        let graph = self.graph.plus_node(
            match_node_id.clone(),
            crate::model::node::ENode::Match {
                patterns: vec![],
                input_anchor: match_input_anchor_id.clone(),
                output_anchor: match_output_anchor_id.clone(),
            },
        );
        let (node_id_domain, pattern_node_id) = node_id_domain.next_id();
        // The sub-graph draws its Output node and anchor ids from the same shared
        // id domains, so every id in the tree stays globally unique.
        let (node_id_domain, anchor_id_domain, pattern_sub_graph, sub_output_id, branch_input_id) =
            crate::model::expr_graph::ExprGraph::new_pattern_sub_graph(
                node_id_domain,
                anchor_id_domain,
                pattern_node_id.clone(),
            );
        let graph = graph.plus_node(
            pattern_node_id.clone(),
            crate::model::node::ENode::Pattern {
                parent_match: match_node_id.clone(),
                // Untyped: the caret lands on the cell that names the arm's
                // type and INSERT stays on, so it is either typed in the next
                // keystrokes or the whole Match goes away with the Escape.
                r#type: None,
                output_node_id: sub_output_id.clone(),
            },
        );
        let pattern_sub_layout =
            Self::initial_pattern_sub_layout(&pattern_sub_graph, &sub_output_id, &branch_input_id);
        let graph = graph.with_node_replaced(
            &match_node_id,
            crate::model::node::ENode::Match {
                patterns: vec![pattern_node_id.clone()],
                input_anchor: match_input_anchor_id,
                output_anchor: match_output_anchor_id,
            },
        );
        let layout = Self {
            graph,
            layout_nodes: self.layout_nodes.clone(),
            extent: self.extent,
            sub_layouts: self
                .sub_layouts
                .clone()
                .into_iter()
                .chain([(pattern_node_id.clone(), pattern_sub_layout)])
                .collect(),
        }
        // The Match keeps `pos` for its input anchor; the Pattern begins one
        // cell behind it — with its gap, then its type — and its branch behind
        // those (`sub_layout_origin`).
        ._plus_layout_node(&pattern_node_id, pos + IVec3::new(0, 0, PATTERN_LOCAL_Z))
        ._plus_layout_node(&match_node_id, pos);
        (layout, node_id_domain, anchor_id_domain)
    }

    /// LayoutGraph for a fresh Pattern's sub-graph: the branch's `BranchInput` at
    /// branch-local (0,0,0) and its Output at (0,0,2).
    ///
    /// Branch-local (0,0,0) is the Pattern's position + `BRANCH_LOCAL_Z` (see
    /// `sub_layout_origin`), so the BranchInput sits directly behind the cell that
    /// names its arm's type. The Output at Z=2 leaves exactly one free working
    /// cell at Z=1 from birth; `settle_output` pushes it further back as the
    /// branch fills up.
    fn initial_pattern_sub_layout(
        sub_graph: &crate::model::expr_graph::ExprGraph,
        sub_output_id: &crate::model::node::Id,
        branch_input_id: &crate::model::node::Id,
    ) -> Self {
        Self {
            graph: sub_graph.clone(),
            layout_nodes: std::collections::HashMap::from([
                (
                    branch_input_id.clone(),
                    LayoutNode::unshaped(branch_input_id.clone(), IVec3::ZERO),
                ),
                (
                    sub_output_id.clone(),
                    LayoutNode::unshaped(
                        sub_output_id.clone(),
                        IVec3::new(0, 0, BRANCH_SCOPE_DEPTH),
                    ),
                ),
            ]),
            extent: IVec3::new(0, 0, BRANCH_SCOPE_DEPTH),
            sub_layouts: std::collections::HashMap::new(),
        }
    }

    /// Insert a new Pattern directly below `selected_pattern_id` in its parent
    /// Match — i.e. into the row at `selected.Y + 1`, since layout `+Y` renders
    /// downward. Works from any Pattern of the stack, not just the topmost.
    ///
    /// Sibling Patterns strictly *after* the selected row shift by +1 to make
    /// room; the selected Pattern itself stays put, so the caret needs no
    /// adjustment. The growing match footprint then displaces any external
    /// neighbours via `settle_footprints`.
    ///
    /// Growth is +Y only, which keeps the stack inside the non-negative octant
    /// and leaves the Pattern at the match's lowest Y as its origin row.
    pub fn plus_pattern_below(
        &self,
        selected_pattern_id: &crate::model::node::Id,
        node_id_domain: NodeIdDomain,
        anchor_id_domain: AnchorIdDomain,
    ) -> (Self, NodeIdDomain, AnchorIdDomain) {
        let (parent_id, selected_pos) = match self.graph.nodes.get(selected_pattern_id) {
            Some(crate::model::node::ENode::Pattern { parent_match, .. }) => {
                let ln = self.layout_nodes.get(selected_pattern_id).unwrap();
                (parent_match.clone(), ln.pos)
            }
            _ => {
                return (
                    Self {
                        graph: self.graph.clone(),
                        layout_nodes: self.layout_nodes.clone(),
                        extent: self.extent,
                        sub_layouts: self.sub_layouts.clone(),
                    },
                    node_id_domain,
                    anchor_id_domain,
                )
            }
        };
        let selected_y = selected_pos.y;
        let column_x = selected_pos.x;
        let column_z = selected_pos.z;
        // Shift only sibling Patterns of the same match strictly below the
        // selected row — the selected Pattern keeps its slot and the new one
        // takes the row right after it. External neighbours are handled by
        // settle_footprints once the new Pattern has grown the footprint.
        let match_pattern_ids: std::collections::HashSet<crate::model::node::Id> =
            self.match_pattern_ids(&parent_id).into_iter().collect();
        let shifted_layout_nodes = self
            .layout_nodes
            .iter()
            .map(|(id, ln)| {
                if !match_pattern_ids.contains(id) {
                    return (id.clone(), ln.clone());
                }
                if ln.pos.y > selected_y {
                    (
                        id.clone(),
                        LayoutNode {
                            node_id: id.clone(),
                            pos: ln.pos + IVec3::Y,
                            shape: ln.shape.clone(),
                            gap_above: ln.gap_above,
                        },
                    )
                } else {
                    (id.clone(), ln.clone())
                }
            })
            .collect();
        let shifted = Self {
            graph: self.graph.clone(),
            layout_nodes: shifted_layout_nodes,
            extent: self.extent,
            sub_layouts: self.sub_layouts.clone(),
        };
        let sibling_ids: Vec<crate::model::node::Id> = match shifted.graph.nodes.get(&parent_id) {
            Some(crate::model::node::ENode::Match { patterns, .. }) => patterns.clone(),
            _ => vec![],
        };
        let (node_id_domain, new_pattern_id) = node_id_domain.next_id();
        // The sub-graph draws its ids from the same shared domains, keeping every
        // id in the tree globally unique (see plus_match).
        let (
            node_id_domain,
            anchor_id_domain,
            new_pattern_sub_graph,
            new_sub_output_id,
            new_branch_input_id,
        ) = crate::model::expr_graph::ExprGraph::new_pattern_sub_graph(
            node_id_domain,
            anchor_id_domain,
            new_pattern_id.clone(),
        );
        let graph = shifted.graph.plus_node(
            new_pattern_id.clone(),
            crate::model::node::ENode::Pattern {
                parent_match: parent_id.clone(),
                // Untyped, like the arm `plus_match` builds: the caret follows
                // to the cell that names it.
                r#type: None,
                output_node_id: new_sub_output_id.clone(),
            },
        );
        let new_pattern_sub_layout = Self::initial_pattern_sub_layout(
            &new_pattern_sub_graph,
            &new_sub_output_id,
            &new_branch_input_id,
        );
        // Directly behind the selected arm, which is where it is drawn.
        // Appending to the end is what this used to do, and this list is the
        // arm order a Match decides by (`eval::eval_pattern_match`), so an arm
        // inserted between two others gave the picture one order and the
        // evaluation another. With overlapping arm types, which the language
        // allows, a Match then took an arm other than the topmost one that
        // matched. `respace_match_patterns` lays the rows out from this list,
        // so placing the id here is the whole of placing the arm.
        let insert_at = sibling_ids
            .iter()
            .position(|pid| pid == selected_pattern_id)
            .map_or(sibling_ids.len(), |index| index + 1);
        let mut new_patterns = sibling_ids;
        new_patterns.insert(insert_at, new_pattern_id.clone());
        let (match_input_anchor, match_output_anchor) = match graph.nodes.get(&parent_id) {
            Some(crate::model::node::ENode::Match {
                input_anchor,
                output_anchor,
                ..
            }) => (input_anchor.clone(), output_anchor.clone()),
            _ => return (shifted, node_id_domain, anchor_id_domain),
        };
        let graph = graph.with_node_replaced(
            &parent_id,
            crate::model::node::ENode::Match {
                patterns: new_patterns,
                input_anchor: match_input_anchor,
                output_anchor: match_output_anchor,
            },
        );
        let with_new = Self {
            graph,
            layout_nodes: shifted.layout_nodes,
            extent: shifted.extent,
            sub_layouts: shifted
                .sub_layouts
                .into_iter()
                .chain([(new_pattern_id.clone(), new_pattern_sub_layout)])
                .collect(),
        }
        ._plus_layout_node(
            &new_pattern_id,
            IVec3::new(column_x, selected_y + 1, column_z),
        );
        let match_ids: Vec<crate::model::node::Id> = with_new
            .graph
            .nodes
            .iter()
            .filter_map(|(id, n)| {
                if matches!(n, crate::model::node::ENode::Match { .. }) {
                    Some(id.clone())
                } else {
                    None
                }
            })
            .collect();
        let layout = match_ids
            .iter()
            .fold(with_new, |acc, mid| acc.recompute_match_pos(mid));
        (layout, node_id_domain, anchor_id_domain)
    }

    /// Refresh a Match's synthetic LayoutNode: same X and lowest sibling Y as
    /// its Patterns, but one cell *before* them in Z, because the Match's own
    /// input anchor owns that cell (`PATTERN_LOCAL_Z`). Needed after any
    /// add/remove/shift of Patterns so the render pass finds the container at
    /// the correct origin.
    pub fn recompute_match_pos(&self, match_id: &crate::model::node::Id) -> Self {
        let pattern_ids: Vec<crate::model::node::Id> = match self.graph.nodes.get(match_id) {
            Some(crate::model::node::ENode::Match { patterns, .. }) => patterns.clone(),
            _ => {
                return Self {
                    graph: self.graph.clone(),
                    layout_nodes: self.layout_nodes.clone(),
                    extent: self.extent,
                    sub_layouts: self.sub_layouts.clone(),
                }
            }
        };
        let lowest_pos = pattern_ids
            .iter()
            .filter_map(|pid| self.layout_nodes.get(pid).map(|ln| ln.pos))
            .min_by_key(|p| p.y);
        let Some(lowest_pos) = lowest_pos else {
            return Self {
                graph: self.graph.clone(),
                layout_nodes: self.layout_nodes.clone(),
                extent: self.extent,
                sub_layouts: self.sub_layouts.clone(),
            };
        };
        let new_pos = lowest_pos - IVec3::new(0, 0, PATTERN_LOCAL_Z);
        Self {
            graph: self.graph.clone(),
            layout_nodes: self
                .layout_nodes
                .iter()
                .map(|(id, ln)| {
                    if id == match_id {
                        (
                            id.clone(),
                            LayoutNode {
                                node_id: id.clone(),
                                pos: new_pos,
                                shape: ln.shape.clone(),
                                gap_above: ln.gap_above,
                            },
                        )
                    } else {
                        (id.clone(), ln.clone())
                    }
                })
                .collect(),
            extent: self.extent,
            sub_layouts: self.sub_layouts.clone(),
        }
    }

    fn _with_match_patterns(
        &self,
        match_id: &crate::model::node::Id,
        new_patterns: Vec<crate::model::node::Id>,
    ) -> Self {
        let (input_anchor, output_anchor) = match self.graph.nodes.get(match_id) {
            Some(crate::model::node::ENode::Match {
                input_anchor,
                output_anchor,
                ..
            }) => (input_anchor.clone(), output_anchor.clone()),
            _ => {
                return Self {
                    graph: self.graph.clone(),
                    layout_nodes: self.layout_nodes.clone(),
                    extent: self.extent,
                    sub_layouts: self.sub_layouts.clone(),
                }
            }
        };
        Self {
            graph: self.graph.with_node_replaced(
                match_id,
                crate::model::node::ENode::Match {
                    patterns: new_patterns,
                    input_anchor,
                    output_anchor,
                },
            ),
            layout_nodes: self.layout_nodes.clone(),
            extent: self.extent,
            sub_layouts: self.sub_layouts.clone(),
        }
    }

    /// This scope's Inputs in lateral order, which is what an Input's index
    /// *is*. It is the one property that is typed nowhere: the order the
    /// Inputs stand in is the order they are numbered in, so moving one
    /// renumbers it and everything it passed.
    ///
    /// X alone decides it — Inputs live on the root wall at Y=0, Z=0, so X is
    /// the only axis they differ on. The node id breaks a tie rather than
    /// leaving one, which keeps the order total even mid-move, when two of them
    /// can briefly share a column.
    pub fn input_order(&self) -> Vec<crate::model::node::Id> {
        let mut inputs: Vec<&LayoutNode> = self
            .layout_nodes
            .values()
            .filter(|layout_node| {
                // Only this scope's own Inputs: a sub-layout numbers nothing,
                // because an Input cannot stand in one.
                matches!(
                    self.graph.nodes.get(&layout_node.node_id),
                    Some(crate::model::node::ENode::Input { .. })
                )
            })
            .collect();
        inputs.sort_by(|a, b| {
            // The id breaks a tie, so two Inputs sharing a column still
            // have one order and not two. X is the whole of where an Input
            // stands — its row and its depth are pinned — and an integer order
            // is total because the type is, so there is nothing else to say.
            let lateral = a.pos.x.cmp(&b.pos.x);
            lateral.then_with(|| a.node_id.cmp(&b.node_id))
        });
        inputs
            .into_iter()
            .map(|layout_node| layout_node.node_id.clone())
            .collect()
    }

    /// Where `node_id` stands in `input_order`; `None` for anything that is
    /// not an Input of this scope.
    pub fn input_index(&self, node_id: &crate::model::node::Id) -> Option<usize> {
        self.input_order().iter().position(|id| id == node_id)
    }

    pub fn plus_input(
        &self,
        pos: IVec3,
        node_id_domain: NodeIdDomain,
        anchor_id_domain: AnchorIdDomain,
    ) -> (Self, NodeIdDomain, AnchorIdDomain) {
        // Inputs live only on the root scope's wall (Y=0, Z=0). Snap defensively.
        let pos = IVec3::new(pos.x, 0, 0);
        let (anchor_id_domain, output_anchor_id) = anchor_id_domain.next_id();
        let (node_id_domain, node_id) = node_id_domain.next_id();
        let graph = self.graph.plus_node(
            node_id.clone(),
            crate::model::node::ENode::Input {
                // Unnamed and untyped, and both for the same reason: a
                // default would put on the node something nobody said. A name
                // like `v` would have to be cleared before the real one could
                // be typed, and a type like `Integer` would stand there as a
                // declaration that was never made — and the prompt, which
                // opens on what a cell already holds, would offer it back as
                // though it were an answer.
                //
                // An empty name still claims a cell, because `name_body_cells`
                // floors at one, so there is a `Name` cell to stand on and type
                // into. The type cell is there whether or not a type is, the
                // way a TypeCast's is.
                name: String::new(),
                r#type: None,
                output_anchor: output_anchor_id,
            },
        );
        let layout = Self {
            graph,
            layout_nodes: self.layout_nodes.clone(),
            extent: self.extent,
            sub_layouts: self.sub_layouts.clone(),
        }
        ._plus_layout_node(&node_id, pos);
        (layout, node_id_domain, anchor_id_domain)
    }

    /// A Tunnel on this scope's entry row, opening it to the graph outside.
    ///
    /// Untyped, the way an Input arrives: the type it lets through is the one
    /// thing it has to be told, and it is told in the keystrokes after this —
    /// the caret is built standing on the cell that declares it.
    pub fn plus_tunnel(
        &self,
        pos: IVec3,
        node_id_domain: NodeIdDomain,
        anchor_id_domain: AnchorIdDomain,
    ) -> (Self, NodeIdDomain, AnchorIdDomain) {
        // The entry row (Y=0, Z=0), the way an Input snaps to the root's.
        // Defensive: `kind_allowed` has already refused every other cell.
        let pos = IVec3::new(pos.x, 0, 0);
        let (anchor_id_domain, input_anchor_id) = anchor_id_domain.next_id();
        let (anchor_id_domain, output_anchor_id) = anchor_id_domain.next_id();
        let (node_id_domain, node_id) = node_id_domain.next_id();
        let graph = self.graph.plus_node(
            node_id.clone(),
            crate::model::node::ENode::Tunnel {
                r#type: None,
                input_anchor: input_anchor_id,
                output_anchor: output_anchor_id,
            },
        );
        let layout = Self {
            graph,
            layout_nodes: self.layout_nodes.clone(),
            extent: self.extent,
            sub_layouts: self.sub_layouts.clone(),
        }
        ._plus_layout_node(&node_id, pos);
        (layout, node_id_domain, anchor_id_domain)
    }

    /// Grid-space origin of `owner_id`'s sub-layout, in this LayoutGraph's own
    /// coordinates.
    ///
    /// A Pattern's branch volume starts behind the Pattern's own cells (+Z):
    /// the Pattern itself stands beside its Match in the enclosing scope and is
    /// no part of the branch, so branch-local (0,0,0) — where the
    /// `BranchInput` sits — lands at `BRANCH_LOCAL_Z`, just past the cell that
    /// names the arm's type. Every other owner (the Root wrapper) contributes
    /// no shift.
    fn sub_layout_origin(&self, owner_id: &crate::model::node::Id) -> IVec3 {
        let base = self
            .layout_nodes
            .get(owner_id)
            .map(|ln| ln.pos)
            .unwrap_or(IVec3::ZERO);
        if matches!(
            self.graph.nodes.get(owner_id),
            Some(crate::model::node::ENode::Pattern { .. })
        ) {
            base + IVec3::new(0, 0, BRANCH_LOCAL_Z)
        } else {
            base
        }
    }

    fn _plus_layout_node(&self, node_id: &crate::model::node::Id, pos: IVec3) -> Self {
        Self {
            graph: self.graph.clone(),
            layout_nodes: self
                .layout_nodes
                .clone()
                .into_iter()
                .chain([(node_id.clone(), LayoutNode::unshaped(node_id.clone(), pos))])
                .collect(),
            extent: self.extent,
            sub_layouts: self.sub_layouts.clone(),
        }
    }

    /// Recursively walk every node in this LayoutGraph and its `sub_layouts`.
    /// Each entry carries the containing LayoutGraph (for anchor lookups), the
    /// LayoutNode, and the accumulated grid-space offset from the outer root.
    ///
    /// Descent into a sub-layout uses the owner node's grid position as the
    /// additional offset. The outer root's `layout_nodes` is expected to be
    /// empty (Root has no LayoutNode) so `sub_layouts[root_id]` is
    /// entered with offset (0,0,0).
    pub fn walk_all(&self) -> Vec<WalkedNode<'_>> {
        let mut out = Vec::new();
        self.walk_all_into(Vec::new(), IVec3::ZERO, &mut out);
        out
    }

    fn walk_all_into<'a>(
        &'a self,
        context: Vec<crate::model::node::Id>,
        offset: IVec3,
        out: &mut Vec<WalkedNode<'a>>,
    ) {
        for layout_node in self.layout_nodes.values() {
            out.push(WalkedNode {
                layout_graph: self,
                layout_node,
                context: context.clone(),
                extra_offset: offset,
            });
        }
        for (owner_id, sub_layout) in &self.sub_layouts {
            let mut sub_context = context.clone();
            sub_context.push(owner_id.clone());
            let sub_offset = offset + self.sub_layout_origin(owner_id);
            sub_layout.walk_all_into(sub_context, sub_offset, out);
        }
    }

    /// Every arm reachable from `self`, by its Pattern id, mapped to the Match
    /// that holds it — the one wall between two scopes that no owner path
    /// names, since a path steps from a scope straight into an arm.
    /// `lod::Lod` reads it to count that wall.
    pub fn arm_matches(
        &self,
    ) -> std::collections::HashMap<crate::model::node::Id, crate::model::node::Id> {
        self.walk_all_graphs()
            .into_iter()
            .flat_map(|walked| {
                walked.layout_graph.sub_layouts.keys().filter_map(|owner| {
                    walked
                        .layout_graph
                        .parent_match_of(owner)
                        .map(|match_id| (owner.clone(), match_id))
                })
            })
            .collect()
    }

    /// Yield every LayoutGraph reachable from `self`, including `self` itself.
    /// Each entry carries the owner path from `self` down to the yielded graph
    /// (empty at `self`) and the accumulated grid-space offset.
    pub fn walk_all_graphs(&self) -> Vec<WalkedGraph<'_>> {
        let mut out = Vec::new();
        self.walk_all_graphs_into(Vec::new(), IVec3::ZERO, &mut out);
        out
    }

    fn walk_all_graphs_into<'a>(
        &'a self,
        context: Vec<crate::model::node::Id>,
        offset: IVec3,
        out: &mut Vec<WalkedGraph<'a>>,
    ) {
        out.push(WalkedGraph {
            layout_graph: self,
            context: context.clone(),
            extra_offset: offset,
        });
        for (owner_id, sub_layout) in &self.sub_layouts {
            let sub_origin = self.sub_layout_origin(owner_id);
            let mut sub_context = context.clone();
            sub_context.push(owner_id.clone());
            sub_layout.walk_all_graphs_into(sub_context, offset + sub_origin, out);
        }
    }

    /// Compute the grid bounds for this graph in its own local coordinates.
    ///
    /// The volume is anchored at the scope origin — `min` is always (0,0,0),
    /// the corner every scope owns — and reaches to `extent`, the far corner the
    /// scope claims. That is the whole of the answer: **the extent is returned,
    /// not derived.** No node is consulted about how far the scope goes, which
    /// is what makes the volume the scope's own rather than the bounding box of
    /// whatever happens to stand in it.
    ///
    /// Both ends of Z are reserved: local Z=0 is the entry row (Inputs in the
    /// root scope, the BranchInput in a branch) and the last layer belongs to
    /// the Output alone. On X and Y the far layer is ordinary space.
    ///
    /// `None` where there is no Output — the outer Root wrapper holds none, and a
    /// scope with no terminal is not a volume yet. It is the one thing still
    /// asked of the nodes, and it is a yes-or-no question rather than a measure.
    ///
    /// Widening goes through `claiming_extent` and nowhere else, so a footprint
    /// can only ever reach past this if an edit that was not allowed to widen
    /// produced it — which `within_extent` catches, and which is the whole of
    /// why that check exists.
    pub fn grid_bounds(&self) -> Option<GridBounds> {
        self.output_id()?;
        Some(GridBounds {
            min: IVec3::ZERO,
            max: self.extent,
        })
    }

    /// The smallest extent that would hold every node of this scope: what it
    /// has to claim for nothing to stand outside it.
    ///
    /// Sub-scopes are in here through their owning Match's footprint — a branch
    /// that grew pushes its arm out, and the arm is a cell of *this* scope —
    /// which is what carries a claim outward through arbitrarily deep nesting.
    fn required_extent(&self) -> IVec3 {
        self.layout_nodes
            .keys()
            .filter_map(|id| self.node_footprint(id))
            .fold(IVec3::ZERO, |acc, fp| acc.max(fp.max))
    }

    /// Whether every node of this scope, and of every scope nested in it,
    /// stands inside its own volume.
    ///
    /// What an edit that may not widen is held to, alongside
    /// `footprints_settled`. Asked *after* the settle, because the settle is
    /// where an arm stack repacks and an Output moves back — a move can reach the
    /// far face through one of those without ever stepping there itself.
    pub fn within_extent(&self) -> bool {
        self.required_extent().cmple(self.extent).all()
            && self.sub_layouts.values().all(|sub| sub.within_extent())
    }

    /// Which of the two checks an edit that may not widen fails, if either:
    /// `within_extent` first, then `footprints_settled`.
    ///
    /// Where both fail the volume is named, because it is the nearer cause: an
    /// intruder is left standing when every way out of its owner's footprint
    /// lies past a face, so room opened at the face answers both.
    pub fn blocked(&self) -> Option<Blocked> {
        if !self.within_extent() {
            Some(Blocked::Volume)
        } else if !self.footprints_settled() {
            Some(Blocked::Room)
        } else {
            None
        }
    }

    /// Grow this scope's extent — and every nested scope's — to hold what
    /// stands in it.
    ///
    /// **The one door the volume ever widens through.** Every other path reads
    /// the extent and none writes it, which is the whole of what makes the
    /// volume the scope's own: it is as big as some edit asked for it to be, and
    /// never as big as the nodes happen to have spread.
    ///
    /// Bottom-up, because an enclosing scope measures its arms against a branch
    /// that has already claimed what it needs.
    ///
    /// Only ever outward. Room made is room kept — the same sentence
    /// `plus_empty_layer` says about a layer it opened — so deleting a node
    /// leaves the whitespace it stood in rather than closing the scope around
    /// the hole.
    pub fn claiming_extent(&self) -> Self {
        let claimed = Self {
            graph: self.graph.clone(),
            layout_nodes: self.layout_nodes.clone(),
            extent: self.extent,
            sub_layouts: self
                .sub_layouts
                .iter()
                .map(|(k, v)| (k.clone(), v.claiming_extent()))
                .collect(),
        };
        let extent = claimed.extent.max(claimed.required_extent());
        Self { extent, ..claimed }
    }

    /// Clamp a global cell address into this graph's volume, i.e. the bounds
    /// every scope nested in it lives inside.
    ///
    /// Caret navigation goes through here: widening the volume — adding empty
    /// cells to move into — is an explicit action and never a side effect of
    /// moving. It holds on all three axes now, and for everything and not only
    /// the caret: `grid_bounds` returns the stored extent, `move_node_delta`
    /// bounds a move against it, and `claiming_extent` is the one thing that
    /// writes it. With no Output there is no volume yet; only the non-negative
    /// half-space constrains the address then.
    pub fn clamp_to_volume(&self, global: IVec3) -> IVec3 {
        match self.grid_bounds() {
            Some(bounds) => global.clamp(bounds.min, bounds.max),
            None => global.max(IVec3::ZERO),
        }
    }

    /// Whether an insert along `axis` carries `id` along, or leaves it where
    /// it is.
    ///
    /// Four node kinds are scope furniture rather than content in it. The
    /// BranchInput marks its branch origin and never moves at all; an Input
    /// marks the root scope's wall, free to slide along X with the other
    /// declarations but never off Y=0 or Z=0. A Tunnel stands on that same
    /// wall one scope in, and takes the Input's rule for the Input's
    /// reason — it is the branch's entry row, and an entry row that drifted
    /// off Z=0 would no longer be one. The Output is the mirror image at the far
    /// end: it rides every depth insert, so the volume gains the cell that was
    /// opened, and holds X=0 for the rest.
    ///
    /// None of them refuses an insert — the layer simply opens around them,
    /// which is what keeps the entry row and the terminal where they belong.
    fn shifts_with(&self, id: &crate::model::node::Id, axis: Axis) -> bool {
        match self.graph.nodes.get(id) {
            Some(crate::model::node::ENode::Output { .. }) => axis == Axis::Z,
            Some(crate::model::node::ENode::BranchInput { .. }) => false,
            Some(
                crate::model::node::ENode::Input { .. } | crate::model::node::ENode::Tunnel { .. },
            ) => axis == Axis::X,
            _ => true,
        }
    }

    /// Open one empty cell at `at`, pushing every node in the same `(x, y)`
    /// column that starts at or behind it one cell deeper. This is INSERT
    /// mode's `Space`: room for a node between two others.
    ///
    /// Only the caret's own column moves — neighbouring columns keep what
    /// stands in them — while the Output rides along, so the scope is one cell
    /// deeper afterwards even if the column was empty.
    pub fn plus_empty_cell(&self, at: IVec3) -> Option<Self> {
        self.plus_empty_layer(Axis::Z, at.z, |fp| {
            fp.min.x <= at.x && at.x <= fp.max.x && fp.min.y <= at.y && at.y <= fp.max.y
        })
    }

    /// Open an empty layer across the whole scope at `cut` on `axis`, pushing
    /// everything at or beyond it one cell outward. This is INSERT mode's
    /// `Return` (X) and `Shift+Return` (Y): a whole new column resp. row, so
    /// the scope volume grows by one cell on that axis.
    ///
    /// `Shift+Return` reaches here only outside a Match. Inside one the row
    /// belongs to the arm stack instead — see `plus_arm_row`.
    pub fn plus_empty_slab(&self, axis: Axis, cut: i32) -> Option<Self> {
        self.plus_empty_layer(axis, cut, |_| true)
    }

    /// Shared body of the INSERT-mode room-makers. Every node the `lane`
    /// predicate selects and whose footprint starts at or beyond `cut` on
    /// `axis` moves one cell outward, leaving an empty layer at `cut`.
    ///
    /// The volume grows by exactly the layer that was opened, whether or not a
    /// node had to move for it: the extent claims one more cell on the axis,
    /// and a depth insert takes the Output along so it keeps standing on the new
    /// last layer. So a layer opens in whitespace just as well as in front of
    /// a node.
    ///
    /// `None` refuses the insert rather than approximating it when a selected
    /// footprint straddles `cut`: a node occupies its cells as one piece and
    /// cannot be stretched around a gap.
    ///
    /// Patterns are never tested on their own: their positions live in this
    /// graph, but the owning Match's footprint already covers them, and a
    /// Pattern moving alone would tear its branch off the arm it belongs to.
    /// They ride along with the Match instead.
    ///
    /// Which is why opening a row *between* two arms is a different call —
    /// `plus_arm_row`, reached when the caret stands inside a Match. A slab
    /// insert grows the scope; an arm row grows the Match.
    ///
    /// The nodes that mark the scope itself — the entry row, the Output — stay
    /// put instead of riding along; `shifts_with` has the rules.
    fn plus_empty_layer(&self, axis: Axis, cut: i32, lane: impl Fn(&AABB) -> bool) -> Option<Self> {
        let mut moved: Vec<crate::model::node::Id> = Vec::new();
        for id in self.layout_nodes.keys() {
            if self.is_pattern(id) {
                continue;
            }
            let Some(fp) = self.node_footprint(id) else {
                continue;
            };
            if !lane(&fp) {
                continue;
            }
            if axis.of(fp.min) >= cut {
                if self.shifts_with(id, axis) {
                    moved.push(id.clone());
                }
            } else if axis.of(fp.max) >= cut {
                return None;
            }
        }
        if axis == Axis::Z {
            // The Output is the scope's back wall, not content, so a depth
            // insert takes it along even when it stands in another column —
            // that is what makes the opened cell real in an empty column,
            // where there is nothing else to push.
            if let Some(output_id) = self.output_id() {
                if !moved.contains(&output_id) {
                    moved.push(output_id);
                }
            }
        }
        if moved.is_empty() && axis == Axis::Z {
            // Without an Output a scope has no depth to open. A slab insert has
            // nothing to prove: its claim on the extent is the insert.
            return None;
        }
        let mut layout = self.clone_shape();
        // Room made is room kept, and this is where the making is said out loud:
        // a layer opened in empty space moves no node at all, so the claim below
        // is the only record that it was opened. `claiming_extent` afterwards
        // covers whatever *did* move; it cannot cover what did not.
        if let Some(prev) = self.grid_bounds() {
            let claim = axis.of(prev.max) + 1;
            match axis {
                Axis::X => layout.extent.x = layout.extent.x.max(claim),
                Axis::Y => layout.extent.y = layout.extent.y.max(claim),
                // Depth claims its layer like the other two now. It used to
                // lean on the Output riding along, which is what made the depth
                // of a volume a property of a node.
                Axis::Z => layout.extent.z = layout.extent.z.max(claim),
            }
        }
        for id in &moved {
            let group = std::iter::once(id.clone()).chain(if self.is_match(id) {
                self.match_pattern_ids(id)
            } else {
                vec![]
            });
            for member in group {
                if let Some(ln) = layout.layout_nodes.get_mut(&member) {
                    ln.pos += axis.unit();
                }
            }
        }
        Some(layout)
    }

    pub fn edges(&self) -> Vec<LayoutEdge> {
        self.graph
            .incoming_edge
            .iter()
            .map(|(to_anchor_id, from_anchor_id)| LayoutEdge {
                from_anchor: self.layout_anchor(from_anchor_id.clone()),
                to_anchor: self.layout_anchor(to_anchor_id.clone()),
            })
            .collect()
    }

    pub fn layout_anchor(&self, anchor_id: crate::model::anchor::Id) -> LayoutAnchor {
        self.try_layout_anchor(&anchor_id).unwrap_or_else(|| {
            panic!(
                "layout_anchor: anchor {:?} not found in any (sub-)graph",
                anchor_id
            )
        })
    }

    /// The non-panicking half of `layout_anchor`, for callers that are asking
    /// *whether* an anchor is there rather than assuming it — the connection
    /// rule has to answer about anchors it is in the middle of rejecting.
    pub fn try_layout_anchor(&self, anchor_id: &crate::model::anchor::Id) -> Option<LayoutAnchor> {
        if let Some(anchor) = self.graph.anchors.get(anchor_id) {
            let node_id = self.graph.anchor_to_node.get(anchor_id).unwrap().clone();
            return Some(LayoutAnchor {
                anchor_id: anchor_id.clone(),
                anchor: anchor.clone(),
                node_id,
            });
        }
        for sub in self.sub_layouts.values() {
            if let Some(la) = sub.try_layout_anchor(anchor_id) {
                return Some(la);
            }
        }
        None
    }

    /// Owner path from this LayoutGraph down to the LayoutGraph whose
    /// `layout_nodes` contains `target`. `Some(vec![])` = target lives in
    /// `self`; `Some(vec![a, b])` = target lives in `self.sub_layouts[a]
    /// .sub_layouts[b]`. `None` = not found.
    pub fn context_of_node(
        &self,
        target: &crate::model::node::Id,
    ) -> Option<Vec<crate::model::node::Id>> {
        if self.layout_nodes.contains_key(target) {
            return Some(vec![]);
        }
        for (owner_id, sub) in &self.sub_layouts {
            if let Some(mut rest) = sub.context_of_node(target) {
                let mut path = vec![owner_id.clone()];
                path.append(&mut rest);
                return Some(path);
            }
        }
        None
    }

    /// Return the LayoutGraph that holds `target` in its `graph.nodes` map, for
    /// the callers that want a node's property without knowing which
    /// sub-layout the node lives in — the prompt opens on what is already
    /// there.
    ///
    /// There is deliberately no `_mut` twin. One existed, and two edits wrote
    /// through it into the stored node; writes now go through
    /// `with_node_replaced_anywhere`, so a node is never changed in place.
    pub fn find_node_graph(&self, target: &crate::model::node::Id) -> Option<&LayoutGraph> {
        if self.graph.nodes.contains_key(target) {
            return Some(self);
        }
        self.sub_layouts
            .values()
            .find_map(|sub| sub.find_node_graph(target))
    }

    /// A copy of the tree with `target`'s node replaced by `new_node`, in
    /// whichever sub-layout it lives — the immutable counterpart of reaching
    /// down to it and writing a field.
    ///
    /// Every graph in the tree is handed the replacement, not just the one that
    /// holds the node: node ids are unique across the whole tree (the id domains
    /// are shared), and `ExprGraph::with_node_replaced` leaves a graph without
    /// `target` as it was, so the others come back as plain copies and the write
    /// needs no search of its own. The layout itself is untouched; what a
    /// changed node claims is the settle's business, which the caller runs next.
    fn with_node_replaced_anywhere(
        &self,
        target: &crate::model::node::Id,
        new_node: &crate::model::node::ENode,
    ) -> Self {
        Self {
            graph: self.graph.with_node_replaced(target, new_node.clone()),
            layout_nodes: self.layout_nodes.clone(),
            extent: self.extent,
            sub_layouts: self
                .sub_layouts
                .iter()
                .map(|(id, sub)| {
                    (
                        id.clone(),
                        sub.with_node_replaced_anywhere(target, new_node),
                    )
                })
                .collect(),
        }
    }

    /// Declare `r#type` on `target`, wherever in the tree it lives. `None` when
    /// there is no such node, or when it is one that declares no type.
    ///
    /// Two shapes of the same field: a Constant always carries a type, because
    /// the literal that built it *is* one, while an Input, a TypeCast, a
    /// Pattern and a Tunnel carry one only once it has been chosen. Declaring
    /// one is exactly the act that makes the second into the first.
    ///
    /// The node is built anew from the old one's other fields and swapped in,
    /// rather than written into, for the reason every `plus_*` builder clones:
    /// the state is a value, and an edit is a new one.
    pub fn with_node_type(
        &self,
        target: &crate::model::node::Id,
        r#type: crate::model::r#type::EType,
    ) -> Option<Self> {
        let retyped = match self.find_node_graph(target)?.graph.nodes.get(target)? {
            crate::model::node::ENode::Constant { output_anchor, .. } => {
                crate::model::node::ENode::Constant {
                    r#type,
                    output_anchor: output_anchor.clone(),
                }
            }
            crate::model::node::ENode::Input {
                name,
                output_anchor,
                ..
            } => crate::model::node::ENode::Input {
                name: name.clone(),
                r#type: Some(r#type),
                output_anchor: output_anchor.clone(),
            },
            crate::model::node::ENode::TypeCast {
                input_anchor,
                output_anchor,
                ..
            } => crate::model::node::ENode::TypeCast {
                r#type: Some(r#type),
                input_anchor: input_anchor.clone(),
                output_anchor: output_anchor.clone(),
            },
            crate::model::node::ENode::Pattern {
                parent_match,
                output_node_id,
                ..
            } => crate::model::node::ENode::Pattern {
                parent_match: parent_match.clone(),
                r#type: Some(r#type),
                output_node_id: output_node_id.clone(),
            },
            crate::model::node::ENode::Tunnel {
                input_anchor,
                output_anchor,
                ..
            } => crate::model::node::ENode::Tunnel {
                r#type: Some(r#type),
                input_anchor: input_anchor.clone(),
                output_anchor: output_anchor.clone(),
            },
            _ => return None,
        };
        Some(self.with_node_replaced_anywhere(target, &retyped))
    }

    /// Rename the Input `target`, wherever in the tree it lives. `None` when
    /// there is no such node or it is not an Input — the one node that has a
    /// name. Built anew and swapped in, as `with_node_type` does.
    pub fn with_input_name(&self, target: &crate::model::node::Id, name: &str) -> Option<Self> {
        let renamed = match self.find_node_graph(target)?.graph.nodes.get(target)? {
            crate::model::node::ENode::Input {
                r#type,
                output_anchor,
                ..
            } => crate::model::node::ENode::Input {
                name: name.to_string(),
                r#type: r#type.clone(),
                output_anchor: output_anchor.clone(),
            },
            _ => return None,
        };
        Some(self.with_node_replaced_anywhere(target, &renamed))
    }

    /// Resolve an owner path (as produced by `context_of_node`) to the
    /// corresponding sub-LayoutGraph reference. Panics if the path names a
    /// key that no longer exists — callers are expected to have obtained
    /// the path from a fresh lookup in the same frame.
    pub fn resolve_context<'a>(&'a self, path: &[crate::model::node::Id]) -> &'a LayoutGraph {
        let mut graph = self;
        for id in path {
            graph = graph.sub_layouts.get(id).unwrap();
        }
        graph
    }

    /// Resolve a global cell address to the scope that owns it.
    ///
    /// Returns the owner path of the **innermost** scope whose volume contains
    /// `global`, together with the address expressed in that scope's own local
    /// coordinates. This is the sole answer to "what does editing act on":
    /// when the caret sits inside a Match branch volume it always resolves to
    /// that branch scope, never to the enclosing parent.
    ///
    /// A scope's volume is its `grid_bounds`, i.e. the whole wall-to-Output
    /// corridor including the cells that are still empty — otherwise the caret
    /// could not be placed where a node is about to be inserted.
    ///
    /// Every scope claims its own entry row at local Z=0. A Pattern is not
    /// part of its branch volume — the branch starts behind the Pattern's own
    /// two cells — so both of them, the gap and the arm's type, stay
    /// addressable in the Match's scope while branch-local Z=0 belongs to the
    /// branch's BranchInput.
    ///
    /// `None` when the address lies outside every scope; callers treat that as
    /// "nothing to edit here".
    pub fn scope_at(&self, global: IVec3) -> Option<(Vec<crate::model::node::Id>, IVec3)> {
        let mut best: Option<(Vec<crate::model::node::Id>, IVec3)> = None;
        for walked in self.walk_all_graphs() {
            let Some(bounds) = walked.layout_graph.grid_bounds() else {
                continue;
            };
            let offset = walked.extra_offset;
            let local = global - offset;
            let inside = local.x >= bounds.min.x
                && local.x <= bounds.max.x
                && local.y >= bounds.min.y
                && local.y <= bounds.max.y
                && local.z >= bounds.min.z
                && local.z <= bounds.max.z;
            if !inside {
                continue;
            }
            // Deeper path wins: sub-scopes are nested inside their parent's
            // volume, and the innermost one is the owner.
            if best
                .as_ref()
                .is_none_or(|(path, _)| walked.context.len() > path.len())
            {
                best = Some((walked.context.clone(), local));
            }
        }
        best
    }

    /// Grid-space origin of the scope named by `path`, i.e. the offset that
    /// turns a scope-local address into a global one.
    pub fn scope_offset(&self, path: &[crate::model::node::Id]) -> IVec3 {
        let mut offset = IVec3::ZERO;
        let mut graph = self;
        for id in path {
            offset += graph.sub_layout_origin(id);
            let Some(next) = graph.sub_layouts.get(id) else {
                break;
            };
            graph = next;
        }
        offset
    }

    /// Mutable counterpart to `resolve_context`.
    pub fn resolve_context_mut<'a>(
        &'a mut self,
        path: &[crate::model::node::Id],
    ) -> Option<&'a mut LayoutGraph> {
        let mut graph = self;
        for id in path {
            graph = graph.sub_layouts.get_mut(id)?;
        }
        Some(graph)
    }
}

/// Concrete literal string on an `model::r#type::EType`, if any. Only the
/// value-carrying variants have an `Option<String>`; the `None` type variant
/// yields no literal.
pub fn value_of_etype(t: &crate::model::r#type::EType) -> Option<String> {
    match t {
        crate::model::r#type::EType::Bool { value }
        | crate::model::r#type::EType::Int { value }
        | crate::model::r#type::EType::String { value }
        | crate::model::r#type::EType::Char { value } => value.clone(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use bevy::prelude::*;

    /// Every node's position in every scope, keyed by the scope path and the
    /// node id and sorted by that key: the layout reduced to what two runs
    /// have to agree on.
    fn positions(
        layout: &super::LayoutGraph,
        scope: &[crate::model::node::Id],
        out: &mut Vec<(Vec<crate::model::node::Id>, crate::model::node::Id, IVec3)>,
    ) {
        for (id, ln) in &layout.layout_nodes {
            out.push((scope.to_vec(), id.clone(), ln.pos));
        }
        for (id, sub) in &layout.sub_layouts {
            let inner: Vec<crate::model::node::Id> =
                scope.iter().cloned().chain([id.clone()]).collect();
            positions(sub, &inner, out);
        }
    }

    fn sorted_positions(
        layout: &super::LayoutGraph,
    ) -> Vec<(Vec<crate::model::node::Id>, crate::model::node::Id, IVec3)> {
        let mut out = Vec::new();
        positions(layout, &[], &mut out);
        out.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
        out
    }

    /// A root scope crowded on purpose: a call, a Match and six constants
    /// built on top of one another, so that the settle has several owners
    /// with several intruders each, and the order it takes them in shows.
    ///
    /// Shaped but not yet settled, the way `GraphState::settle` hands it over.
    fn crowded_program() -> super::LayoutGraph {
        let (outer, root_id, node_ids, anchor_ids) = super::LayoutGraph::empty_with_root();
        let declarations = crate::model::function_declaration::catalogue();
        let plus_id = crate::model::function_declaration::FunctionDeclarationId(0);
        let plus = declarations.get(&plus_id).unwrap();
        let root = outer.sub_layouts.get(&root_id).unwrap().clone();
        let (root, node_ids, anchor_ids) =
            root.plus_function_call((plus_id, plus), IVec3::new(0, 0, 1), node_ids, anchor_ids);
        let (root, node_ids, anchor_ids) =
            root.plus_match(IVec3::new(0, 1, 1), node_ids, anchor_ids);
        let (root, _, _) = [
            IVec3::new(1, 0, 1),
            IVec3::new(0, 0, 2),
            IVec3::new(1, 0, 2),
            IVec3::new(2, 0, 1),
            IVec3::new(0, 1, 2),
            IVec3::new(1, 1, 1),
        ]
        .into_iter()
        .enumerate()
        .fold(
            (root, node_ids, anchor_ids),
            |(root, node_ids, anchor_ids), (i, pos)| {
                root.plus_constant(
                    crate::model::r#type::EType::Int {
                        value: Some(i.to_string()),
                    },
                    pos,
                    node_ids,
                    anchor_ids,
                )
            },
        );
        let mut outer = outer;
        let flat = root.flattened_graph();
        outer.sub_layouts.insert(root_id, root);
        outer.with_shapes(&flat, &declarations)
    }

    /// §6 of `todo.md`: the same program, built the same way, settles into the
    /// same layout.
    ///
    /// Each build makes its maps anew, and each new `HashMap` draws its own
    /// `RandomState`, so every build iterates its nodes in an order of its
    /// own. A settle that depended on that order would disagree with itself
    /// somewhere across the runs.
    #[test]
    fn settle_does_not_depend_on_hash_order() {
        let unsettled = crowded_program();
        assert!(
            !unsettled.footprints_settled(),
            "the program is meant to start with intruders, or there is nothing to settle"
        );
        let settle = |layout: super::LayoutGraph| {
            layout
                .settle_footprints(super::Widening::Allowed, super::Flow::Unkept)
                .claiming_extent()
        };
        let expected = sorted_positions(&settle(unsettled));
        for run in 0..32 {
            let actual = sorted_positions(&settle(crowded_program()));
            assert_eq!(actual, expected, "run {run} settled differently");
        }
    }

    /// §22 of `todo.md`: on a cell several footprints share, `node_at` picks
    /// by the rule `occupancy_map` holds cells by, never by hash order.
    ///
    /// A `+` at the front reaches into the cell one column over and one layer
    /// back, and two constants stand on that cell. The call has the smallest
    /// id and loses anyway, because it only reaches in; of the two that stand,
    /// the smaller id holds the cell. Every build draws new hash seeds, so a
    /// pick that followed the map's order would miss in some run.
    #[test]
    fn node_at_does_not_depend_on_hash_order() {
        let shared = IVec3::new(1, 0, 2);
        let build = || {
            let (outer, root_id, node_ids, anchor_ids) = super::LayoutGraph::empty_with_root();
            let declarations = crate::model::function_declaration::catalogue();
            let plus_id = crate::model::function_declaration::FunctionDeclarationId(0);
            let plus = declarations.get(&plus_id).unwrap();
            let root = outer.sub_layouts.get(&root_id).unwrap().clone();
            let (root, node_ids, anchor_ids) =
                root.plus_function_call((plus_id, plus), IVec3::new(0, 0, 1), node_ids, anchor_ids);
            let (root, _, _) = ["1", "2"].into_iter().fold(
                (root, node_ids, anchor_ids),
                |(root, node_ids, anchor_ids), value| {
                    root.plus_constant(
                        crate::model::r#type::EType::Int {
                            value: Some(value.to_string()),
                        },
                        shared,
                        node_ids,
                        anchor_ids,
                    )
                },
            );
            let mut outer = outer;
            let flat = root.flattened_graph();
            outer.sub_layouts.insert(root_id.clone(), root);
            outer
                .with_shapes(&flat, &declarations)
                .sub_layouts
                .remove(&root_id)
                .unwrap()
        };
        let ids_of = |layout: &super::LayoutGraph, constant: bool| {
            let mut ids: Vec<crate::model::node::Id> = layout
                .graph
                .nodes
                .iter()
                .filter(|(_, node)| match node {
                    crate::model::node::ENode::Constant { .. } => constant,
                    crate::model::node::ENode::FunctionCall { .. } => !constant,
                    _ => false,
                })
                .map(|(id, _)| id.clone())
                .collect();
            ids.sort();
            ids
        };
        let first = build();
        let call = ids_of(&first, false).remove(0);
        let expected = ids_of(&first, true).remove(0);
        assert!(
            first
                .node_footprint(&call)
                .is_some_and(|bbox| bbox.contains(shared)),
            "the call is meant to reach into the shared cell"
        );
        assert!(
            call < expected,
            "the call is meant to have the smaller id, or standing never has to beat it"
        );
        for run in 0..32 {
            let layout = build();
            assert_eq!(
                layout.node_at(shared),
                Some(expected.clone()),
                "run {run} picked another node"
            );
            assert_eq!(
                layout.occupancy_map().get(&shared),
                Some(&expected),
                "run {run}: node_at and occupancy_map disagree"
            );
        }
    }

    /// §17 of `todo.md`: the Output sits at X=0 and Y=0. A shove sideways or
    /// down does not take it there, and one that stands off that row anyway is
    /// put back by the settle.
    #[test]
    fn output_holds_x0_y0() {
        let (outer, root_id, _, _) = super::LayoutGraph::empty_with_root();
        let root = outer.sub_layouts.get(&root_id).unwrap().clone();
        let output_id = root.output_id().unwrap();
        let origin = root.layout_nodes.get(&output_id).unwrap().pos;
        for delta in [IVec3::X, IVec3::Y] {
            let (moved, _, _) =
                root.move_node_delta(output_id.clone(), delta, super::Widening::Allowed);
            assert_eq!(
                moved.layout_nodes.get(&output_id).unwrap().pos,
                origin,
                "a shove by {delta} moved the Output"
            );
        }
        let mut stray = root.clone();
        stray.layout_nodes.get_mut(&output_id).unwrap().pos.y = 2;
        let settled = stray.settle_footprints(super::Widening::Allowed, super::Flow::Unkept);
        let pos = settled.layout_nodes.get(&output_id).unwrap().pos;
        assert_eq!(
            (pos.x, pos.y),
            (0, 0),
            "the settle left the Output at {pos}"
        );
    }

    /// §3 of `todo.md`, the last box: a shove the volume puts back says so,
    /// and a shove a node's own pin puts back does not.
    ///
    /// A constant one layer in from the entry row of a fresh root scope, which
    /// is one column wide and one row high: every way out sideways or down is
    /// a face, and so is the entry row in front of it. One layer back it fits,
    /// and nothing is reported; one more and it would reach the Output's row,
    /// which bounds it in Z. The Output shoved sideways keeps its own column
    /// (§17), and that is its rule rather than the volume's.
    #[test]
    fn move_reports_the_volume() {
        let (outer, root_id, node_ids, anchor_ids) = super::LayoutGraph::empty_with_root();
        let declarations = crate::model::function_declaration::catalogue();
        let root = outer.sub_layouts.get(&root_id).unwrap().clone();
        let (root, _, _) = root.plus_constant(
            crate::model::r#type::EType::Int {
                value: Some("1".to_string()),
            },
            IVec3::new(0, 0, 1),
            node_ids,
            anchor_ids,
        );
        let mut outer = outer;
        let flat = root.flattened_graph();
        outer.sub_layouts.insert(root_id.clone(), root);
        let shaped = outer.with_shapes(&flat, &declarations);
        let root = shaped.sub_layouts.get(&root_id).unwrap();
        let constant = root
            .layout_nodes
            .values()
            .find(|ln| {
                matches!(
                    root.graph.nodes.get(&ln.node_id),
                    Some(crate::model::node::ENode::Constant { .. })
                )
            })
            .map(|ln| ln.node_id.clone())
            .unwrap();
        let origin = root.layout_nodes.get(&constant).unwrap().pos;
        for delta in [IVec3::X, IVec3::NEG_X, IVec3::Y, IVec3::NEG_Y, IVec3::NEG_Z] {
            let (moved, at, blocked) =
                root.move_node_delta(constant.clone(), delta, super::Widening::Refused);
            assert_eq!(
                blocked,
                Some(super::Blocked::Volume),
                "a shove by {delta} was not reported as the volume's"
            );
            assert_eq!(at, origin, "a refused shove by {delta} moved the caret");
            assert_eq!(
                moved.layout_nodes.get(&constant).unwrap().pos,
                origin,
                "a refused shove by {delta} moved the node"
            );
        }
        let (back, at, blocked) =
            root.move_node_delta(constant.clone(), IVec3::Z, super::Widening::Refused);
        assert_eq!(blocked, None, "a shove with room was reported as blocked");
        assert_eq!(at, origin + IVec3::Z);
        let (_, _, blocked) =
            back.move_node_delta(constant.clone(), IVec3::Z, super::Widening::Refused);
        assert_eq!(
            blocked,
            Some(super::Blocked::Volume),
            "a shove into the Output's row was not reported as the volume's"
        );
        let output_id = root.output_id().unwrap();
        let (_, _, blocked) = root.move_node_delta(output_id, IVec3::X, super::Widening::Refused);
        assert_eq!(
            blocked, None,
            "the Output's own pin was reported as the volume"
        );
    }

    /// The two checks a bounded settle is held to, told apart: the crowded
    /// program stands past its scope's one column, then — its extent claimed —
    /// still has intruders, and settled has neither.
    #[test]
    fn blocked_tells_the_volume_from_room() {
        let crowded = crowded_program();
        assert_eq!(crowded.blocked(), Some(super::Blocked::Volume));
        let claimed = crowded.claiming_extent();
        assert_eq!(claimed.blocked(), Some(super::Blocked::Room));
        let settled = crowded
            .settle_footprints(super::Widening::Allowed, super::Flow::Unkept)
            .claiming_extent();
        assert_eq!(settled.blocked(), None);
    }

    /// §3 of `todo.md`: a node the settle pushes back takes its consumers back
    /// with it, so no edge runs against the flow afterwards.
    ///
    /// A `+` at the front, and a constant standing on its body, one column over
    /// and one layer back from the call's address — X and Z tied, so it goes
    /// out the back. A second `+` in the next column reads it, standing just
    /// behind the constant's output and in front of where that output ends up.
    /// The Output is moved out of the way first: the root scope starts four
    /// layers deep, and the consumer has to stand where it would otherwise be.
    #[test]
    fn settle_keeps_edges_forward() {
        let (outer, root_id, node_ids, anchor_ids) = super::LayoutGraph::empty_with_root();
        let declarations = crate::model::function_declaration::catalogue();
        let plus_id = crate::model::function_declaration::FunctionDeclarationId(0);
        let plus = declarations.get(&plus_id).unwrap();
        let root = outer
            .sub_layouts
            .get(&root_id)
            .unwrap()
            .with_output_behind(7);
        let (root, node_ids, anchor_ids) = root.plus_function_call(
            (plus_id.clone(), plus),
            IVec3::new(0, 0, 1),
            node_ids,
            anchor_ids,
        );
        let consumer_pos = IVec3::new(2, 0, 4);
        let (root, node_ids, anchor_ids) =
            root.plus_function_call((plus_id, plus), consumer_pos, node_ids, anchor_ids);
        let (root, _, _) = root.plus_constant(
            crate::model::r#type::EType::Int {
                value: Some("1".to_string()),
            },
            IVec3::new(1, 0, 2),
            node_ids,
            anchor_ids,
        );
        let produced = root
            .graph
            .nodes
            .values()
            .find_map(|node| match node {
                crate::model::node::ENode::Constant { output_anchor, .. } => {
                    Some(output_anchor.clone())
                }
                _ => None,
            })
            .unwrap();
        let consumed = root
            .layout_nodes
            .values()
            .find(|ln| ln.pos == consumer_pos)
            .and_then(|ln| match root.graph.nodes.get(&ln.node_id) {
                Some(crate::model::node::ENode::FunctionCall { input_anchors, .. }) => {
                    input_anchors.first().cloned()
                }
                _ => None,
            })
            .unwrap();
        let root = root.plus_edge(produced, consumed).unwrap();
        let edges = root.graph.incoming_edge.clone();
        let mut outer = outer;
        let flat = root.flattened_graph();
        outer.sub_layouts.insert(root_id.clone(), root);
        let shaped = outer.with_shapes(&flat, &declarations);
        let backward = |layout: &super::LayoutGraph| {
            layout.sub_layouts.get(&root_id).unwrap().backward_edges()
        };
        assert!(
            backward(&shaped).is_empty(),
            "the edge is meant to start out running forward"
        );
        let unkept = shaped.settle_footprints(super::Widening::Allowed, super::Flow::Unkept);
        assert!(
            !backward(&unkept).is_empty(),
            "the push is meant to overtake the consumer, or there is nothing to keep"
        );
        let kept = shaped.settle_footprints(super::Widening::Allowed, super::Flow::Kept(&edges));
        assert!(kept.footprints_settled());
        assert!(
            backward(&kept).is_empty(),
            "an edge runs backwards after the settle: {:?}",
            backward(&kept)
        );
    }

    /// §14 of `todo.md`: declaring a type is an edit like any other — it
    /// reaches a node one scope down from where it is asked, and it leaves the
    /// tree it was asked of as it was.
    ///
    /// A Pattern is asked for from the outermost tree, which holds it only
    /// through the root scope, so the write has to descend to it.
    #[test]
    fn retyping_returns_a_new_tree() {
        let (outer, root_id, node_ids, anchor_ids) = super::LayoutGraph::empty_with_root();
        let root = outer.sub_layouts.get(&root_id).unwrap().clone();
        let (root, _, _) = root.plus_match(IVec3::new(0, 0, 1), node_ids, anchor_ids);
        let find = |kind: fn(&crate::model::node::ENode) -> bool| {
            root.graph
                .nodes
                .iter()
                .find(|(_, node)| kind(node))
                .map(|(id, _)| id.clone())
                .unwrap()
        };
        let pattern_id = find(|node| matches!(node, crate::model::node::ENode::Pattern { .. }));
        let match_id = find(|node| matches!(node, crate::model::node::ENode::Match { .. }));
        let mut before = outer;
        before.sub_layouts.insert(root_id.clone(), root);
        let declared = |layout: &super::LayoutGraph| match layout
            .find_node_graph(&pattern_id)
            .and_then(|scope| scope.graph.nodes.get(&pattern_id))
        {
            Some(crate::model::node::ENode::Pattern { r#type, .. }) => r#type.clone(),
            _ => panic!("the Pattern is gone"),
        };
        let after = before
            .with_node_type(
                &pattern_id,
                crate::model::r#type::EType::Int { value: None },
            )
            .expect("a Pattern declares a type");
        assert!(matches!(
            declared(&after),
            Some(crate::model::r#type::EType::Int { value: None })
        ));
        assert!(
            declared(&before).is_none(),
            "the tree the edit was asked of changed with it"
        );
        assert!(
            before
                .with_node_type(&match_id, crate::model::r#type::EType::None {})
                .is_none(),
            "a Match declares no type of its own"
        );
    }
}
