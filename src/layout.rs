use bevy::prelude::*;

type NodeIdDomain = crate::common::IdDomain<crate::model::node::Id>;
type AnchorIdDomain = crate::common::IdDomain<crate::model::anchor::Id>;
type FunctionDeclarations = std::collections::HashMap<
    crate::model::function_declaration::FunctionDeclarationId,
    crate::model::function_declaration::FunctionDeclaration,
>;

/// What a single cell of a node stands for; an address names at most one thing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CellRole {
    /// Row `leaf` of input anchor number `index`.
    InputAnchor { index: usize, leaf: usize },
    /// Row `leaf` of the output anchor.
    OutputAnchor { leaf: usize },
    /// The node's own property: the type it declares, or the function it calls.
    Body,
    /// The name written along an Input's body (a FunctionCall's name cells stay `Body`).
    Name,
    /// A cell the node claims without naming a property: room held open.
    /// A Pattern owns its gap because that is where the next arm is added.
    Gap,
}

/// Node-local cell layout: every cell a node claims, and what each one means.
/// Depends only on types and wiring, never on positions.
#[derive(Debug, Clone)]
pub struct NodeShape {
    cells: Vec<(IVec3, CellRole)>,
}

impl NodeShape {
    pub fn new(cells: Vec<(IVec3, CellRole)>) -> Self {
        Self { cells }
    }

    /// A single body cell at the origin, for a node not shaped yet.
    pub fn placeholder() -> Self {
        Self::new(vec![(IVec3::ZERO, CellRole::Body)])
    }

    pub fn cells(&self) -> &[(IVec3, CellRole)] {
        &self.cells
    }

    /// Node-local bounding box; never empty.
    pub fn bbox(&self) -> Aabb {
        self.cells
            .iter()
            .fold(None, |acc, (c, _)| {
                Aabb::union_opt(acc, Some(Aabb::point(*c)))
            })
            .unwrap_or(Aabb::point(IVec3::ZERO))
    }

    /// What the node-local cell `local` stands for, if it belongs to the node.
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
    /// Refreshed by `LayoutGraph::with_shapes`; independent of `pos`.
    pub shape: NodeShape,
    /// Empty rows held open above this node, in cells; non-zero only on a Pattern.
    /// Held rather than derived from `pos.y` so it survives a branch growing into it.
    /// The topmost arm's is never read.
    pub gap_above: i32,
}

impl LayoutNode {
    pub fn unshaped(node_id: crate::model::node::Id, pos: IVec3) -> Self {
        Self {
            node_id,
            pos,
            shape: NodeShape::placeholder(),
            gap_above: 0,
        }
    }
}

/// Match-local Z where a Pattern begins, one cell behind the Match's input anchor.
pub const PATTERN_LOCAL_Z: i32 = 1;
/// Pattern-local Z of the arm's type cell; local 0 is the gap where the next arm is added.
pub const PATTERN_TYPE_LOCAL_Z: i32 = 1;
/// Pattern-local Z where the branch volume begins, directly behind the type.
const BRANCH_LOCAL_Z: i32 = PATTERN_TYPE_LOCAL_Z + 1;

/// Node-local Z addresses of a `TypeCast`: the Match's rhythm with one arm and no branch.
pub const CAST_TYPE_Z: i32 = 2;
/// One cell behind the arm, where a Match would start its branch.
pub const CAST_OUTPUT_Z: i32 = CAST_TYPE_Z + 1;

/// Node-local Z of an `Input`'s declared type; the name starts directly behind it.
pub const INPUT_TYPE_Z: i32 = 0;
pub const INPUT_NAME_Z: i32 = INPUT_TYPE_Z + 1;

/// Node-local Z of a `Tunnel`'s declared type; its input claims no cell (it hangs at Z = -1).
pub const TUNNEL_TYPE_Z: i32 = 0;
pub const TUNNEL_OUTPUT_Z: i32 = TUNNEL_TYPE_Z + 1;
/// Monospace characters that fit across one cell along the axis a name is written on.
pub const NAME_CHARS_PER_CELL: usize = 3;

/// Cells a body claims along +Z to carry a name, at least one.
/// Counts chars, not bytes, to match the prompt and the rasteriser.
pub fn name_body_cells(name: &str) -> i32 {
    // On `usize`, because `i32::div_ceil` is not stable.
    name.chars().count().div_ceil(NAME_CHARS_PER_CELL).max(1) as i32
}

/// Cells an anchor claims: one per `infer::anchor_rows`, growing along +Y from row 0.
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

/// The node-local cells `anchor` claims, read back from the shape (inverse of `anchor_cells`).
/// A Tunnel input has no cell in the shape and answers Z = -1 directly.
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

/// A node from `LayoutGraph::walk_all`, with its owning graph and accumulated grid offset.
pub struct WalkedNode<'a> {
    pub layout_graph: &'a LayoutGraph,
    pub layout_node: &'a LayoutNode,
    /// Owner path from the walk root to this node's graph; empty at the outermost graph.
    pub context: Vec<crate::model::node::Id>,
    pub extra_offset: IVec3,
}

pub struct WalkedGraph<'a> {
    pub layout_graph: &'a LayoutGraph,
    /// Owner path from the walk root to this graph; empty at the outermost graph.
    pub context: Vec<crate::model::node::Id>,
    /// Accumulated grid-space offset from the root to this graph's origin.
    pub extra_offset: IVec3,
}

/// Bounds of a graph grid in its local coordinates, both corners inclusive.
/// The Y span is the rows the scope owns, which also bounds a caret address.
#[derive(Debug, Clone, Copy)]
pub struct GridBounds {
    pub min: IVec3,
    pub max: IVec3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    X,
    Y,
    Z,
}

impl Axis {
    fn of(self, v: IVec3) -> i32 {
        match self {
            Axis::X => v.x,
            Axis::Y => v.y,
            Axis::Z => v.z,
        }
    }

    fn unit(self) -> IVec3 {
        match self {
            Axis::X => IVec3::X,
            Axis::Y => IVec3::Y,
            Axis::Z => IVec3::Z,
        }
    }
}

/// A node standing where another node's footprint is.
struct Intruder {
    id: crate::model::node::Id,
    /// Its own position lies inside the footprint, not just one of its cells.
    inside: bool,
    pos: IVec3,
    footprint: Aabb,
}

/// Whether a displacement may push the volume's far face outward.
/// Edits that ask for room allow it; a move does not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Widening {
    Allowed,
    Refused,
}

/// Whether a settle pushes consumers back behind what they read (`LayoutGraph::restore_flow`).
/// `Kept` carries the root's edge table, since only the root records edges.
#[derive(Debug, Clone, Copy)]
pub enum Flow<'a> {
    Kept(&'a std::collections::HashMap<crate::model::anchor::Id, crate::model::anchor::Id>),
    Unkept,
}

/// Why the volume put a move back, under `Widening::Refused`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blocked {
    /// Some cell of what moves would stand outside the volume.
    Volume,
    /// Something the settle pushed out of a footprint had nowhere inside the volume to go.
    Room,
}

/// Inclusive 3D bounding box in grid cells.
#[derive(Debug, Clone, Copy)]
pub struct Aabb {
    pub min: IVec3,
    pub max: IVec3,
}

/// Layout space is the non-negative octant; a negative address is a placement bug.
fn debug_assert_non_negative(min: IVec3) {
    debug_assert!(
        min.x >= 0 && min.y >= 0 && min.z >= 0,
        "layout AABB reaches into negative space: min={:?}",
        min
    );
}

impl Aabb {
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

    /// Do the two boxes share at least one cell? Inclusive on both faces.
    pub fn intersects(&self, other: &Aabb) -> bool {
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

/// Depth the program scope is born with: its Output on Z=4, three working layers in front.
const ROOT_SCOPE_DEPTH: i32 = 4;
/// Depth a fresh branch is born with (see `initial_pattern_sub_layout`).
const BRANCH_SCOPE_DEPTH: i32 = 2;

#[derive(Clone)]
pub struct LayoutGraph {
    pub graph: crate::model::expr_graph::ExprGraph,
    pub layout_nodes: std::collections::HashMap<crate::model::node::Id, LayoutNode>,
    /// Per-owner nested layouts, keyed by the Root or Pattern node id.
    /// `sub_layouts[root_id]` is the top-level scope; the Root's own `graph` stays empty.
    pub sub_layouts: std::collections::HashMap<crate::model::node::Id, LayoutGraph>,
    /// Inclusive maximum cell address of this scope; `min` is always the origin.
    /// Stored rather than derived so opened whitespace stays open.
    pub extent: IVec3,
}

impl LayoutGraph {
    /// A LayoutGraph holding only its terminating `Output`, placed at the default depth.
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

    /// A root LayoutGraph holding a single Root node whose sub-layout is the program scope.
    pub fn empty_with_root() -> (Self, crate::model::node::Id, NodeIdDomain, AnchorIdDomain) {
        let node_id_domain = NodeIdDomain::new();
        let anchor_id_domain = AnchorIdDomain::new();
        let (node_id_domain, root_id) = node_id_domain.next_id();
        // The outer wrapper's Output is never rendered or evaluated.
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
    /// Run from the root: every edge is recorded there, but nodes live in their own scopes.
    pub fn minus_dangling_edges(&self) -> Self {
        self.retaining_edges_of(&self.all_anchor_ids())
    }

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

    /// The node whose footprint contains `pos`, if any; a `Match` itself is never picked.
    /// Shared cells are resolved by `claim_precedence`, like in `occupancy_map`.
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

    /// Local AABB a node claims; a Match's also covers its Patterns and branches.
    pub fn node_footprint(&self, id: &crate::model::node::Id) -> Option<Aabb> {
        if matches!(
            self.graph.nodes.get(id),
            Some(crate::model::node::ENode::Match { .. })
        ) {
            return self.match_footprint(id);
        }
        let ln = self.layout_nodes.get(id)?;
        Some(ln.shape.bbox().translated(ln.pos))
    }

    /// Every global cell an anchor claims, in row order, in root coordinates.
    /// A Tunnel input claims no cell but answers with the outer-scope cell it is drawn at.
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

    /// The anchor's first row, the cell used for distances.
    pub fn anchor_cell(&self, anchor: &crate::model::anchor::Id) -> Option<IVec3> {
        self.anchor_cells_of(anchor)?.into_iter().next()
    }

    /// The Tunnel input drawn on the global cell `global`, if any (inverse of `anchor_cells_of`).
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

    /// `grid position -> node id` over all selectable nodes; shared cells go by `claim_precedence`.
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

    /// How strongly `id` claims `cell`; the greater key holds it.
    /// Non-Match beats Match, standing beats reaching in, then the smaller id wins.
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
    /// `flat_graph` must be the flattened graph; run before `settle_footprints`, never during it.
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
    /// Cell layout of one node in node-local coordinates; an anchor grows along +Y from its row.
    /// A Match's Patterns and branches are separate nodes, unioned in by `match_footprint`.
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
            // The type, then the name along the body, then the output.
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
            // One anchor and nothing else; its type comes from its Pattern.
            crate::model::node::ENode::BranchInput { output_anchor, .. } => {
                cells.extend(anchor_cells(flat_graph, fds, output_anchor, 0, 0, |leaf| {
                    CellRole::OutputAnchor { leaf }
                }));
            }
            // Its input claims no cell: it hangs at local Z = -1, on the enclosing scope's face.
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
                // The Match's rhythm (input anchor, gap, arm), one arm wide.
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
                // The body spans the full input width, as deep as the called function's name needs.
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
            // A gap (where the next arm is added), then the arm's type.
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

    /// Match-local Z of the output anchor, one empty cell behind the deepest branch.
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

    /// Union of all visible cells in local coords, including reserved extent and sub-layouts.
    pub fn inner_footprint(&self) -> Option<Aabb> {
        let mut bbox: Option<Aabb> = (self.extent != IVec3::ZERO).then_some(Aabb {
            min: IVec3::ZERO,
            max: self.extent,
        });
        for (id, ln) in &self.layout_nodes {
            let node_bbox = if self.is_match(id) {
                self.match_footprint(id)
            } else {
                Some(ln.shape.bbox().translated(ln.pos))
            };
            bbox = Aabb::union_opt(bbox, node_bbox);
        }
        for (owner_id, sub) in &self.sub_layouts {
            let owner_pos = self.sub_layout_origin(owner_id);
            let sub_bbox = sub.inner_footprint().map(|b| b.translated(owner_pos));
            bbox = Aabb::union_opt(bbox, sub_bbox);
        }
        bbox
    }

    /// Y rows a Pattern's branch occupies; a nested Match makes it as tall as its arm stack.
    fn branch_row_height(&self, pattern_id: &crate::model::node::Id) -> i32 {
        self.sub_layouts
            .get(pattern_id)
            .and_then(|s| s.inner_footprint())
            .map(|b| (b.max.y - b.min.y + 1).max(1))
            .unwrap_or(1)
    }

    /// Re-space a Match's Patterns, in `patterns` order, so each arm clears the branch above it.
    /// The first arm keeps its row; every later one adds its `gap_above`.
    fn respace_match_patterns(&self, match_id: &crate::model::node::Id) -> Self {
        let ordered = self.match_pattern_ids(match_id);
        // An arm listed without a layout node cannot be placed and is skipped.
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
    /// Returns the row the arm will stand on after the settle; the topmost arm refuses.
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

    /// Hold one more empty row open above the arm at or below `cut` (in-Match `Shift+Return`).
    /// `None` below the last arm or at the topmost one.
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

    /// The Match whose footprint covers `cell`, if one does (at most one can).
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

    /// Local AABB a Match claims: its own cells plus every arm out to the back of its branch.
    pub fn match_footprint(&self, match_id: &crate::model::node::Id) -> Option<Aabb> {
        if !self.is_match(match_id) {
            return None;
        }
        let pattern_ids = self.match_pattern_ids(match_id);
        let mut bbox: Option<Aabb> = self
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
            let arm = Aabb {
                // One padding cell behind the branch for the Match's output.
                min: IVec3::new(p_pos.x + x_min, p_pos.y, p_pos.z),
                max: IVec3::new(
                    p_pos.x + x_max,
                    p_pos.y + arm_y - 1,
                    p_pos.z + BRANCH_LOCAL_Z + z_max + 1,
                ),
            };
            bbox = Aabb::union_opt(bbox, Some(arm));
        }
        bbox
    }

    /// Move `node_id` by `delta_pos`; nodes on the target are displaced, cascading through matches.
    /// Returns the layout, the primary's new position, and `Blocked::Volume` if a face stops it.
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
        // How far the node reaches past its address; the whole footprint bounds a move.
        let span = self
            .node_footprint(&node_id)
            .map(|fp| fp.max - primary_origin)
            .unwrap_or(IVec3::ZERO);
        let far = match widening {
            Widening::Refused => Some(self.extent),
            Widening::Allowed => None,
        };
        // A purely vertical arm move edits the space above it, since arm rows are derived.
        if self.is_pattern(&node_id) && delta_pos.x == 0 && delta_pos.z == 0 {
            let (layout, row) = self.with_arm_gap_delta(&node_id, delta_pos.y);
            return (layout, row, None);
        }
        // Inputs and Tunnels keep the entry row, a BranchInput stays put, the Output keeps X=Y=0;
        // everything else lives strictly between the entry row and the Output in Z.
        // `at_face` marks only the volume's refusals, not the per-kind pins.
        let mut at_face = false;
        let delta_pos = match self.graph.nodes.get(&node_id) {
            Some(
                crate::model::node::ENode::Input { .. } | crate::model::node::ENode::Tunnel { .. },
            ) => IVec3::new(delta_pos.x, 0, 0),
            Some(crate::model::node::ENode::BranchInput { .. }) => IVec3::ZERO,
            node => {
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
        // Clamp the moved node to the volume in X and Y; Z is left to the stricter pin above.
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

        // Every node the move drags along must fit in the volume too, or the move is dropped.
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
            // A multi-cell owner rides in the mover's direction so it fully vacates the cell.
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

    /// Multi-cell nodes of this scope, sorted by id because the settle order is part of the result.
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

    /// The node standing in `owner_id`'s footprint that has to give way, if any.
    /// Patterns, BranchInputs and Outputs never are; an entry-row owner also evicts reaching nodes.
    /// Ties go to the smallest address, then the smallest id.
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

    /// Whether every multi-cell footprint, here and in nested scopes, is clear of intruders.
    pub fn footprints_settled(&self) -> bool {
        self.multi_cell_owners()
            .iter()
            .all(|id| self.footprint_intruder(id).is_none())
            && self
                .sub_layouts
                .values()
                .all(|sub| sub.footprints_settled())
    }

    /// Push external nodes out of every multi-cell footprint, inner scopes first.
    /// Arm stacks are re-spaced first; under `Flow::Kept` the pass alternates with `restore_flow`.
    /// Under `Widening::Refused` a push may fail, so check `footprints_settled` afterwards.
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
        // Branch heights are final now; sorted by id because each fold step feeds the next.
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

    /// One intruder pass over this scope alone.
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
                // Exit from the intruder's own cell if it stands inside, else from its extent.
                let from = if inside { Aabb::point(ipos) } else { ibox };
                // Entry-row kinds are pinned to Y=0, Z=0, so X is their only way out.
                let on_entry_row = matches!(
                    layout.graph.nodes.get(&intruder_id),
                    Some(
                        crate::model::node::ENode::Input { .. }
                            | crate::model::node::ENode::Tunnel { .. }
                    )
                );
                // Along the axis its origin lies furthest from the owner's (signed; ties Z, X, Y).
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
                // Out past the owner's far face on that axis; never zero.
                let delta = axis.unit() * (axis.of(bbox.max) + 1 - axis.of(from.min));
                // A refused push would be refused again.
                let Some(pushed) = layout.pushed(&intruder_id, delta, widening) else {
                    break;
                };
                layout = pushed;
            }
        }
        layout
    }

    /// Push `id` by `delta` through `move_node_delta`; `None` when refused.
    /// Under `Widening::Allowed` the Output is moved behind the push first.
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

    /// Push consumers back until every edge whose producer stands here runs forward in Z.
    /// A Tunnel consumer moves its owning Match; the Output is left to `settle_output`.
    /// A refused push leaves that edge backwards for the caller to judge.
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

    /// The node that has to go back for `from` → `to` to run forward, if this scope owns the edge.
    /// `None` if the producer stands elsewhere or the consumer is the Output.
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

    /// Pin the Output to X=0, Y=0, one cell behind the deepest footprint; never moves forward.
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
        // The extent is not written here: `claiming_extent` or `within_extent` decide per edit.
        layout
    }

    /// Move this scope's Output back behind layer `z`; expand-only, writes no extent.
    fn with_output_behind(&self, z: i32) -> Self {
        let mut layout = self.clone_shape();
        if let Some(output_id) = layout.output_id() {
            if let Some(ln) = layout.layout_nodes.get_mut(&output_id) {
                ln.pos.z = ln.pos.z.max(z + 1);
            }
        }
        layout
    }

    /// Layout-Z of this scope's Output; that layer is reserved for it.
    pub fn output_z(&self) -> Option<i32> {
        let output_id = self.output_id()?;
        self.layout_nodes.get(&output_id).map(|ln| ln.pos.z)
    }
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

    /// Align every Pattern Output under each Match at this level to the deepest one's (x, z).
    /// Only ever outward, so the Match's back wall is one flat plane.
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

    /// Adjust a Y delta so the mover jumps over any Match footprint it would land on.
    /// Same-match sibling collisions pass unchanged so an intra-stack Y-swap can happen.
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

    /// The nodes that move together with `seed`: a Match takes its Patterns along;
    /// a Pattern moved in X/Z takes its siblings and Match, a Y-only move is its own.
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
        // The parent Match follows so its footprint stays aligned during the cascade.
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

    /// Wire `from` into `to` (an input anchor), replacing whatever already arrives at `to`.
    /// `None` if the edge would close a cycle (on the flattened program) or run against the flow.
    /// `self` must be the root scope, which records every edge.
    pub fn plus_edge(
        &self,
        from: crate::model::anchor::Id,
        to: crate::model::anchor::Id,
    ) -> Option<Self> {
        // Checked here: a Tunnel input is absent from the root graph's own anchor table.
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

    /// Whether the consuming anchor stands at a strictly higher global Z than the producing one.
    /// An anchor the layout cannot place passes.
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

    /// Merge this scene's graph with every nested sub-layout's graph into one flat `ExprGraph`.
    /// Its `output_node_id` stays this scene's Output.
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

    /// Create a `Match` plus its initial `Pattern` (with a fresh branch sub-layout) at `pos`.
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
                // Untyped: typed in the next keystrokes, or the Match goes away with Escape.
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
        // The Pattern begins one cell behind the Match's input anchor, its branch behind that.
        ._plus_layout_node(&pattern_node_id, pos + IVec3::new(0, 0, PATTERN_LOCAL_Z))
        ._plus_layout_node(&match_node_id, pos);
        (layout, node_id_domain, anchor_id_domain)
    }

    /// A fresh branch: `BranchInput` at the origin, Output `BRANCH_SCOPE_DEPTH` behind it.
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

    /// Insert a new Pattern directly below `selected_pattern_id` (`+Y` renders downward).
    /// Later siblings shift down by one; the selected Pattern stays put.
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
        // Shift only sibling Patterns strictly below the selected row; the settle moves outsiders.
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
                r#type: None,
                output_node_id: new_sub_output_id.clone(),
            },
        );
        let new_pattern_sub_layout = Self::initial_pattern_sub_layout(
            &new_pattern_sub_graph,
            &new_sub_output_id,
            &new_branch_input_id,
        );
        // Directly after the selected arm: this list is the arm order a Match evaluates by.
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

    /// Refresh a Match's LayoutNode: its Patterns' lowest row, `PATTERN_LOCAL_Z` in front.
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

    /// This scope's Inputs in X order, which is what an Input's index is; ties go by id.
    pub fn input_order(&self) -> Vec<crate::model::node::Id> {
        let mut inputs: Vec<&LayoutNode> = self
            .layout_nodes
            .values()
            .filter(|layout_node| {
                matches!(
                    self.graph.nodes.get(&layout_node.node_id),
                    Some(crate::model::node::ENode::Input { .. })
                )
            })
            .collect();
        inputs.sort_by(|a, b| {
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
                // Unnamed and untyped: a default would be a declaration nobody made.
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

    /// An untyped Tunnel on this scope's entry row, opening it to the graph outside.
    pub fn plus_tunnel(
        &self,
        pos: IVec3,
        node_id_domain: NodeIdDomain,
        anchor_id_domain: AnchorIdDomain,
    ) -> (Self, NodeIdDomain, AnchorIdDomain) {
        // Snap to the entry row; `kind_allowed` already refused every other cell.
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

    /// Grid-space origin of `owner_id`'s sub-layout in local coordinates.
    /// A Pattern's branch starts `BRANCH_LOCAL_Z` behind it; other owners add no shift.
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

    /// Every node in this LayoutGraph and its `sub_layouts`, with accumulated offsets.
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

    /// Every arm reachable from `self`, by Pattern id, mapped to the Match that holds it.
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

    /// Every LayoutGraph reachable from `self`, including itself, with owner path and offset.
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

    /// The scope's volume: the origin to the stored `extent`, never derived from nodes.
    /// `None` where there is no Output (the Root wrapper).
    pub fn grid_bounds(&self) -> Option<GridBounds> {
        self.output_id()?;
        Some(GridBounds {
            min: IVec3::ZERO,
            max: self.extent,
        })
    }

    /// The smallest extent that would hold every node of this scope (branches via their Match).
    fn required_extent(&self) -> IVec3 {
        self.layout_nodes
            .keys()
            .filter_map(|id| self.node_footprint(id))
            .fold(IVec3::ZERO, |acc, fp| acc.max(fp.max))
    }

    /// Whether every node of this scope, and of every nested scope, stands inside its volume.
    pub fn within_extent(&self) -> bool {
        self.required_extent().cmple(self.extent).all()
            && self.sub_layouts.values().all(|sub| sub.within_extent())
    }

    /// Which check a non-widening edit fails, if either; the volume wins when both do.
    pub fn blocked(&self) -> Option<Blocked> {
        if !self.within_extent() {
            Some(Blocked::Volume)
        } else if !self.footprints_settled() {
            Some(Blocked::Room)
        } else {
            None
        }
    }

    /// Grow this scope's extent, and every nested one's, to hold what stands in it.
    /// The only place the extent widens, and only ever outward.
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

    /// Clamp a global cell address into this graph's volume.
    /// Without an Output only the non-negative half-space constrains it.
    pub fn clamp_to_volume(&self, global: IVec3) -> IVec3 {
        match self.grid_bounds() {
            Some(bounds) => global.clamp(bounds.min, bounds.max),
            None => global.max(IVec3::ZERO),
        }
    }

    /// Whether an insert along `axis` carries `id` along.
    /// A BranchInput never moves, an Input or Tunnel only along X, the Output only along Z.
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

    /// Open one empty cell at `at` (INSERT `Space`), pushing its `(x, y)` column back by one.
    /// The Output rides along, so the scope gets one cell deeper.
    pub fn plus_empty_cell(&self, at: IVec3) -> Option<Self> {
        self.plus_empty_layer(Axis::Z, at.z, |fp| {
            fp.min.x <= at.x && at.x <= fp.max.x && fp.min.y <= at.y && at.y <= fp.max.y
        })
    }

    /// Open an empty layer across the scope at `cut` on `axis` (INSERT `Return` / `Shift+Return`).
    /// Inside a Match a row goes through `plus_arm_row` instead.
    pub fn plus_empty_slab(&self, axis: Axis, cut: i32) -> Option<Self> {
        self.plus_empty_layer(axis, cut, |_| true)
    }

    /// Move every `lane` node at or beyond `cut` one cell outward on `axis`; extent grows by one.
    /// `None` if a selected footprint straddles `cut`. Patterns ride with their Match.
    fn plus_empty_layer(&self, axis: Axis, cut: i32, lane: impl Fn(&Aabb) -> bool) -> Option<Self> {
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
            // The Output is the back wall, so a depth insert takes it along from any column.
            if let Some(output_id) = self.output_id() {
                if !moved.contains(&output_id) {
                    moved.push(output_id);
                }
            }
        }
        if moved.is_empty() && axis == Axis::Z {
            // Without an Output a scope has no depth to open.
            return None;
        }
        let mut layout = self.clone_shape();
        // A layer opened in empty space moves nothing, so the extent claim is its only record.
        if let Some(prev) = self.grid_bounds() {
            let claim = axis.of(prev.max) + 1;
            match axis {
                Axis::X => layout.extent.x = layout.extent.x.max(claim),
                Axis::Y => layout.extent.y = layout.extent.y.max(claim),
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

    /// The non-panicking `layout_anchor`.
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

    /// Owner path from `self` to the graph whose `layout_nodes` holds `target`; empty if `self`.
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

    /// The LayoutGraph whose `graph.nodes` holds `target`, wherever in the tree.
    pub fn find_node_graph(&self, target: &crate::model::node::Id) -> Option<&LayoutGraph> {
        if self.graph.nodes.contains_key(target) {
            return Some(self);
        }
        self.sub_layouts
            .values()
            .find_map(|sub| sub.find_node_graph(target))
    }

    /// A copy of the tree with `target`'s node replaced by `new_node`; layout untouched.
    /// Every graph gets the replacement; ids are tree-unique, so the others come back unchanged.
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

    /// Declare `r#type` on `target`, wherever in the tree it lives.
    /// `None` if there is no such node or it declares no type.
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

    /// Rename the Input `target`, wherever it lives; `None` if it is not an Input.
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

    /// Resolve an owner path from `context_of_node` to its sub-LayoutGraph.
    /// Panics if the path names a key that no longer exists.
    pub fn resolve_context<'a>(&'a self, path: &[crate::model::node::Id]) -> &'a LayoutGraph {
        let mut graph = self;
        for id in path {
            graph = graph.sub_layouts.get(id).unwrap();
        }
        graph
    }

    /// The innermost scope whose volume contains `global`, with the address local to it.
    /// A Pattern's own cells stay in the Match's scope; `None` outside every scope.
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
            // Deeper path wins: the innermost scope is the owner.
            if best
                .as_ref()
                .is_none_or(|(path, _)| walked.context.len() > path.len())
            {
                best = Some((walked.context.clone(), local));
            }
        }
        best
    }

    /// Grid-space offset that turns an address local to the scope at `path` into a global one.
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

/// Literal string of a value-carrying `EType`, if any.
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

    /// Every node's position in every scope, keyed by scope path and node id.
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

    /// A call, a Match and six constants piled on one another; shaped, not settled.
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

    /// A call reaching into a cell loses to the constants standing on it; then the smaller id wins.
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

    /// A shove the volume puts back says so; one a node's own pin puts back does not.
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

    /// The crowded program first overflows its volume, then (extent claimed) still has intruders.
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

    /// The constant is pushed back past its consumer; `Flow::Kept` must take the consumer along.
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

    /// Retyping a Pattern one scope down returns a new tree and leaves the old one unchanged.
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
