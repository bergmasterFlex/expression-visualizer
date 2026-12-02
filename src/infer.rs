/// A type as the inferer sees it. Unlike `model::r#type::EType` (what a node declares) it adds
/// sums and `Pending`. A pinned literal (kept as typed text) is a narrower type: `1|2` is not `Integer`.
#[derive(Debug, Clone)]
pub enum EType {
    Int(Option<String>),
    Bool(Option<String>),
    String(Option<String>),
    Char(Option<String>),
    /// Not decided yet (incomplete Match, unwired Match/TypeCast); never a final type.
    Pending,
    None,
    SumType(Vec<EType>),
}

impl std::fmt::Display for EType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text = match self {
            EType::Int(value) => value.clone().unwrap_or_else(|| "Integer".to_string()),
            EType::Bool(value) => value.clone().unwrap_or_else(|| "Bool".to_string()),
            EType::String(value) => value
                .as_deref()
                .map(|literal| spell_literal(self, literal))
                .unwrap_or_else(|| "String".to_string()),
            EType::Char(value) => value
                .as_deref()
                .map(|literal| spell_literal(self, literal))
                .unwrap_or_else(|| "Char".to_string()),
            EType::Pending => "pending".to_string(),
            EType::None => "None".to_string(),
            EType::SumType(sub_types) => sub_types
                .iter()
                .map(|sub_type| sub_type.to_string())
                .collect::<Vec<_>>()
                .join("|"),
        };
        f.write_str(&text)
    }
}

/// A literal as written on screen: strings in double quotes, chars in single quotes.
pub fn spell_literal(leaf: &EType, literal: &str) -> String {
    match leaf {
        EType::String(_) => format!("\"{}\"", literal),
        EType::Char(_) => format!("'{}'", literal),
        _ => literal.to_string(),
    }
}

/// The literal a leaf is pinned to; always `None` for `none`, whose value is its type.
pub fn leaf_literal(t: &EType) -> Option<&str> {
    match t {
        EType::Int(value) | EType::Bool(value) | EType::String(value) | EType::Char(value) => {
            value.as_deref()
        }
        _ => Option::None,
    }
}

/// Lift a declared type into the inferer's `EType`, literal included.
pub fn from_model_type(t: &crate::model::r#type::EType) -> EType {
    let value = crate::layout::value_of_etype(t);
    match t {
        crate::model::r#type::EType::Bool { .. } => EType::Bool(value),
        crate::model::r#type::EType::Int { .. } => EType::Int(value),
        crate::model::r#type::EType::Char { .. } => EType::Char(value),
        crate::model::r#type::EType::String { .. } => EType::String(value),
        crate::model::r#type::EType::None { .. } => EType::None,
    }
}

pub fn flatten_type(t: &EType) -> Vec<EType> {
    match t {
        EType::SumType(sub_types) => sub_types.iter().flat_map(flatten_type).collect(),
        other => vec![other.clone()],
    }
}

/// Leaves of `t` that each claim their own row; `Pending` claims none.
pub fn row_leaves(t: &EType) -> Vec<EType> {
    flatten_type(t)
        .into_iter()
        .filter(|leaf| {
            matches!(
                leaf,
                EType::Bool(_) | EType::Char(_) | EType::Int(_) | EType::String(_) | EType::None
            )
        })
        .collect()
}

/// The vertical slice of one leaf row a value set claims, as fractions of the row's height
/// (`0.0` top edge, `1.0` bottom edge). Unbounded types' literals take zero height.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RowSpan {
    pub top: f32,
    pub bottom: f32,
}

impl RowSpan {
    /// What a base type, or `none`, claims.
    pub const FULL: RowSpan = RowSpan {
        top: 0.0,
        bottom: 1.0,
    };
    /// What `true` claims of a Bool band. Casts reuse the halves as an arbitrary drawing split,
    /// which value-set reasoning (`spans_cover_band`, `normalize_leaves`) must never see.
    pub const TOP_HALF: RowSpan = RowSpan {
        top: 0.0,
        bottom: 0.5,
    };
    /// What `false` claims.
    pub const BOTTOM_HALF: RowSpan = RowSpan {
        top: 0.5,
        bottom: 1.0,
    };
    /// Zero height at the top edge: where a literal of an unbounded type attaches.
    pub const TOP_EDGE: RowSpan = RowSpan {
        top: 0.0,
        bottom: 0.0,
    };

    pub fn height(&self) -> f32 {
        self.bottom - self.top
    }

    pub fn is_degenerate(&self) -> bool {
        self.height() <= f32::EPSILON
    }

    /// The part of the row this span leaves, or `None` if nothing is left or the span floats
    /// mid-band (two pieces).
    pub fn complement(&self) -> Option<RowSpan> {
        let touches_top = self.top <= f32::EPSILON;
        let touches_bottom = self.bottom >= 1.0 - f32::EPSILON;
        if self.is_degenerate() {
            return Some(RowSpan::FULL);
        }
        match (touches_top, touches_bottom) {
            (true, true) => Option::None,
            (true, false) => Some(RowSpan {
                top: self.bottom,
                bottom: 1.0,
            }),
            (false, true) => Some(RowSpan {
                top: 0.0,
                bottom: self.top,
            }),
            (false, false) => Option::None,
        }
    }

    /// Two degenerate spans at the same edge do not overlap: `1` and `2` are distinct arms.
    // Not called yet; meant for a Match exhaustiveness check.
    #[allow(dead_code)]
    pub fn overlaps(&self, other: &RowSpan) -> bool {
        self.top.max(other.top) < self.bottom.min(other.bottom)
    }
}

/// The share of `leaf`'s band a value claims; no `literal` means the whole type.
/// Bool text that is neither `true` nor `false` claims nothing.
pub fn literal_row_span(leaf: &EType, literal: Option<&str>) -> RowSpan {
    let Some(literal) = literal else {
        return RowSpan::FULL;
    };
    match leaf {
        // `none`'s value is its type.
        EType::None => RowSpan::FULL,
        EType::Bool(_) => match literal {
            "true" => RowSpan::TOP_HALF,
            "false" => RowSpan::BOTTOM_HALF,
            _ => RowSpan::TOP_EDGE,
        },
        // Unbounded: one value out of infinitely many is 0% of the band.
        EType::Int(_) | EType::Char(_) | EType::String(_) => RowSpan::TOP_EDGE,
        // Never asked (no row of their own); answered for totality.
        EType::Pending | EType::SumType(_) => RowSpan::FULL,
    }
}

/// True when `wider` admits every value `narrower` admits. Unlike `types_match`, literals count
/// (`Integer` admits `1`, not vice versa). `Pending` subsumes and is subsumed by nothing.
pub fn subsumes(wider: &EType, narrower: &EType) -> bool {
    let wide_leaves = flatten_type(wider);
    flatten_type(narrower).iter().all(|leaf| {
        wide_leaves
            .iter()
            .any(|wide| leaf_subsumes_leaf(wide, leaf))
    })
}

/// Same kind, and `wider` is unpinned or pinned to the same literal.
fn leaf_subsumes_leaf(wider: &EType, narrower: &EType) -> bool {
    if matches!(wider, EType::Pending) || matches!(narrower, EType::Pending) {
        return false;
    }
    if !types_match(wider, narrower) {
        return false;
    }
    match leaf_literal(wider) {
        Option::None => true,
        Some(wide) => leaf_literal(narrower) == Some(wide),
    }
}

/// Collapse leaves into the narrowest type admitting all of them: (1) dedupe, (2) a base type
/// swallows its own literals, (3) literals covering their band become the base type.
pub fn normalize_leaves(leaves: Vec<EType>) -> Vec<EType> {
    // Rule 1.
    let mut out: Vec<EType> = Vec::new();
    for leaf in leaves {
        if !out.iter().any(|seen| leaf_subsumes_leaf(seen, &leaf)) {
            out.push(leaf);
        }
    }
    // Rule 3, before rule 2 so the base type it adds does the swallowing there.
    let covered: Vec<EType> = out
        .iter()
        .filter(|leaf| leaf_literal(leaf).is_some())
        .filter(|leaf| {
            let spans: Vec<RowSpan> = out
                .iter()
                .filter(|other| types_match(other, leaf))
                .filter_map(|other| leaf_literal(other).map(|v| literal_row_span(other, Some(v))))
                .collect();
            spans_cover_band(&spans)
        })
        .map(base_type_of)
        .collect();
    out.extend(covered);
    // Rule 2.
    let bases: Vec<EType> = out
        .iter()
        .filter(|leaf| leaf_literal(leaf).is_none())
        .cloned()
        .collect();
    out.retain(|leaf| {
        leaf_literal(leaf).is_none() || !bases.iter().any(|base| leaf_subsumes_leaf(base, leaf))
    });
    // Rule 1 again: rule 3 may add the same base type more than once.
    let mut deduped: Vec<EType> = Vec::new();
    for leaf in out {
        if !deduped.iter().any(|seen| leaf_subsumes_leaf(seen, &leaf)) {
            deduped.push(leaf);
        }
    }
    deduped
}

pub fn base_type_of(leaf: &EType) -> EType {
    match leaf {
        EType::Int(_) => EType::Int(Option::None),
        EType::Bool(_) => EType::Bool(Option::None),
        EType::String(_) => EType::String(Option::None),
        EType::Char(_) => EType::Char(Option::None),
        other => other.clone(),
    }
}

/// True when `spans` cover `0.0..1.0`; degenerate spans contribute nothing.
pub fn spans_cover_band(spans: &[RowSpan]) -> bool {
    let mut ordered: Vec<&RowSpan> = spans.iter().filter(|s| !s.is_degenerate()).collect();
    ordered.sort_by(|a, b| {
        a.top
            .partial_cmp(&b.top)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut reached = 0.0_f32;
    for span in ordered {
        if span.top > reached + f32::EPSILON {
            return false;
        }
        reached = reached.max(span.bottom);
    }
    reached >= 1.0 - f32::EPSILON
}

/// The share of row `row` that `claimant` takes, or `None` where the two never share a value.
pub fn claimed_span(row: &EType, claimant: &EType) -> Option<RowSpan> {
    if leaf_subsumes_leaf(claimant, row) {
        Some(RowSpan::FULL)
    } else if leaf_subsumes_leaf(row, claimant) {
        Some(literal_row_span(row, leaf_literal(claimant)))
    } else {
        Option::None
    }
}

/// What becomes of the values arriving on one row of a cast's input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CastKind {
    /// Every value of the row arrives as the target.
    Total,
    /// Some values arrive and the rest become `none`.
    Partial,
    /// No value arrives; only a `none` source row.
    AlwaysNone,
}

/// Whether a cast from the leaf row `source` to `target` can fail. A cast converts rather
/// than selects, so this is not subsumption: `"42"` casts to `42`.
///
/// ```text
///  from \ to | Bool     Integer  Char     String
/// -----------+----------------------------------
///  Bool      | id       total    total    total
///  Integer   | partial  id       partial  total
///  Char      | partial  partial  id       total
///  String    | partial  partial  partial  id
///  None      | -------- always none --------------
/// ```
///
/// Same-kind literals are decided exactly; a literal target makes a cast at best `Partial`;
/// a literal source is not looked at (that would be constant folding).
pub fn cast_kind(source: &EType, target: &EType) -> CastKind {
    // `none` passes through every cast untouched.
    if matches!(source, EType::None) {
        return if matches!(target, EType::None) {
            CastKind::Total
        } else {
            CastKind::AlwaysNone
        };
    }
    if matches!(target, EType::None) {
        return CastKind::AlwaysNone;
    }
    // Same kind and both pinned: subtyping, and exactly decidable.
    if types_match(source, target) {
        match (leaf_literal(source), leaf_literal(target)) {
            (Some(from), Some(to)) if from == to => return CastKind::Total,
            (Some(_), Some(_)) => return CastKind::AlwaysNone,
            _ => {}
        }
    }
    // Literal target: convert, then compare, and the comparison can fail.
    if leaf_literal(target).is_some() {
        return CastKind::Partial;
    }
    base_cast_kind(source, target)
}

/// Cast kind between bare kinds; literals and `none` are settled by `cast_kind`.
fn base_cast_kind(source: &EType, target: &EType) -> CastKind {
    match (source, target) {
        // Everything has a textual form.
        (_, EType::String(_))
        // Both Bool values map somewhere in every target.
        | (EType::Bool(_), _)
        // The diagonal.
        | (EType::Int(_), EType::Int(_))
        | (EType::Char(_), EType::Char(_)) => CastKind::Total,

        (EType::Int(_), EType::Bool(_) | EType::Char(_))
        | (EType::Char(_), EType::Bool(_) | EType::Int(_))
        | (EType::String(_), EType::Bool(_) | EType::Int(_) | EType::Char(_)) => CastKind::Partial,

        // `Pending` and `SumType` are never asked.
        _ => CastKind::Partial,
    }
}

/// The shares of one input row that reach the cast's target and its `none`. `None` means no
/// strand at all, not a zero-height one. Apart from a base type cast to its own literal,
/// `Partial` is drawn as arbitrary halves.
pub fn cast_row_split(source: &EType, target: &EType) -> (Option<RowSpan>, Option<RowSpan>) {
    match cast_kind(source, target) {
        CastKind::Total => (Some(RowSpan::FULL), Option::None),
        CastKind::AlwaysNone => (Option::None, Some(RowSpan::FULL)),
        // Only a base type meeting a literal of its own kind is divided exactly.
        CastKind::Partial => match (types_match(source, target), leaf_literal(target)) {
            (true, Some(literal)) => {
                let claimed = literal_row_span(source, Some(literal));
                (Some(claimed), claimed.complement())
            }
            _ => (Some(RowSpan::TOP_HALF), Some(RowSpan::BOTTOM_HALF)),
        },
    }
}

/// How many cells an anchor occupies along Y, at least one. Unconstrained inputs take the height
/// of what is wired in, so connecting an edge requires a re-settle.
pub fn anchor_rows(
    graph: &crate::model::expr_graph::ExprGraph,
    anchor_id: &crate::model::anchor::Id,
    function_declarations: &FunctionDeclarations,
) -> usize {
    let declared = anchor_type(graph, anchor_id, function_declarations);
    let rows = match declared {
        Some(t) => row_leaves(&t).len(),
        None => match graph.anchors.get(anchor_id) {
            Some(crate::model::anchor::EAnchor::Input(_)) => {
                incoming_anchor_type(graph, anchor_id, function_declarations)
                    .map(|t| row_leaves(&t).len())
                    .unwrap_or(0)
            }
            _ => 0,
        },
    };
    rows.max(1)
}

/// Type flowing into `input` from its connected source anchor, if any.
pub fn incoming_anchor_type(
    graph: &crate::model::expr_graph::ExprGraph,
    input: &crate::model::anchor::Id,
    function_declarations: &FunctionDeclarations,
) -> Option<EType> {
    incoming_type(
        graph,
        input,
        function_declarations,
        &mut std::collections::HashSet::new(),
    )
}
/// Every Input in the graph as `(node_id, name)`, sorted by id.
pub fn collect_inputs(
    graph: &crate::model::expr_graph::ExprGraph,
) -> Vec<(crate::model::node::Id, String)> {
    let mut out: Vec<_> = graph
        .nodes
        .iter()
        .filter_map(|(id, node)| match node {
            crate::model::node::ENode::Input { name, .. } => Some((id.clone(), name.clone())),
            _ => None,
        })
        .collect();
    out.sort_by(|(a, _), (b, _)| a.cmp(b));
    out
}

/// True if any `Output` has an edge on its input anchor.
pub fn output_has_input(graph: &crate::model::expr_graph::ExprGraph) -> bool {
    graph.nodes.values().any(|node| match node {
        crate::model::node::ENode::Output { input_anchor } => {
            graph.source_node_for_input(input_anchor).is_some()
        }
        _ => false,
    })
}

type FunctionDeclarations = std::collections::HashMap<
    crate::model::function_declaration::FunctionDeclarationId,
    crate::model::function_declaration::FunctionDeclaration,
>;

/// The type an anchor carries. Outputs always answer (`Pending` if undecided); inputs answer
/// `None` when the node does not constrain them. `graph` must be the flattened graph.
pub fn anchor_type(
    graph: &crate::model::expr_graph::ExprGraph,
    anchor_id: &crate::model::anchor::Id,
    function_declarations: &FunctionDeclarations,
) -> Option<EType> {
    anchor_type_guarded(
        graph,
        anchor_id,
        function_declarations,
        &mut std::collections::HashSet::new(),
    )
}

/// `visiting` resolves cycles to `Pending` (the editor refuses them; this only prevents a hang).
fn anchor_type_guarded(
    graph: &crate::model::expr_graph::ExprGraph,
    anchor_id: &crate::model::anchor::Id,
    function_declarations: &FunctionDeclarations,
    visiting: &mut std::collections::HashSet<crate::model::anchor::Id>,
) -> Option<EType> {
    if !visiting.insert(anchor_id.clone()) {
        return Some(EType::Pending);
    }
    let result = anchor_type_uncycled(graph, anchor_id, function_declarations, visiting);
    visiting.remove(anchor_id);
    result
}

fn anchor_type_uncycled(
    graph: &crate::model::expr_graph::ExprGraph,
    anchor_id: &crate::model::anchor::Id,
    function_declarations: &FunctionDeclarations,
    visiting: &mut std::collections::HashSet<crate::model::anchor::Id>,
) -> Option<EType> {
    let node_id = graph.anchor_to_node.get(anchor_id)?;
    match graph.nodes.get(node_id)? {
        // A Constant's literal narrows its type.
        crate::model::node::ENode::Constant {
            r#type,
            output_anchor,
        } => (anchor_id == output_anchor).then(|| from_model_type(r#type)),
        // An Input's literal does not narrow (the value comes from the prompt).
        crate::model::node::ENode::Input {
            r#type,
            output_anchor,
            ..
        } => (anchor_id == output_anchor).then(|| {
            r#type
                .as_ref()
                .map(|t| base_type_of(&from_model_type(t)))
                .unwrap_or(EType::Pending)
        }),
        // Carries its Pattern's declared type: the narrowing the Match performs.
        crate::model::node::ENode::BranchInput {
            pattern,
            output_anchor,
        } => {
            if anchor_id != output_anchor {
                return None;
            }
            match graph.nodes.get(pattern)? {
                crate::model::node::ENode::Pattern { r#type, .. } => Some(
                    r#type
                        .as_ref()
                        .map(from_model_type)
                        .unwrap_or(EType::Pending),
                ),
                _ => None,
            }
        }
        // Both ends answer with the declared type; what is wired in is not consulted.
        crate::model::node::ENode::Tunnel {
            r#type,
            input_anchor,
            output_anchor,
        } => (anchor_id == input_anchor || anchor_id == output_anchor).then(|| {
            // No `base_type_of`: a Tunnel is only ever given a base type.
            r#type
                .as_ref()
                .map(from_model_type)
                .unwrap_or(EType::Pending)
        }),
        crate::model::node::ENode::FunctionCall {
            function_declaration_id,
            input_anchors,
            output_anchor,
        } => {
            let declaration = function_declarations.get(function_declaration_id)?;
            if anchor_id == output_anchor {
                return Some(declaration.output_type.clone());
            }
            let index = input_anchors.iter().position(|a| a == anchor_id)?;
            // An untyped parameter constrains nothing.
            declaration.inputs.get(index).and_then(|p| p.r#type.clone())
        }
        crate::model::node::ENode::TypeCast {
            r#type,
            input_anchor,
            output_anchor,
        } => (anchor_id == output_anchor).then(|| {
            type_cast_output_type(
                graph,
                r#type.as_ref(),
                input_anchor,
                function_declarations,
                visiting,
            )
        }),
        crate::model::node::ENode::Match {
            patterns,
            input_anchor,
            output_anchor,
        } => (anchor_id == output_anchor).then(|| {
            match_output_type(
                graph,
                patterns,
                input_anchor,
                function_declarations,
                visiting,
            )
        }),
        // An `Output`'s input takes anything; Pattern and Root have no anchors.
        crate::model::node::ENode::Output { .. }
        | crate::model::node::ENode::Pattern { .. }
        | crate::model::node::ENode::Root {} => None,
    }
}

/// `target` if every incoming row casts totally, else `target | none`. `Pending` while the
/// target, the input, or any incoming leaf is undecided.
fn type_cast_output_type(
    graph: &crate::model::expr_graph::ExprGraph,
    target: Option<&crate::model::r#type::EType>,
    input_anchor: &crate::model::anchor::Id,
    function_declarations: &FunctionDeclarations,
    visiting: &mut std::collections::HashSet<crate::model::anchor::Id>,
) -> EType {
    let Some(target) = target else {
        return EType::Pending;
    };
    let target = from_model_type(target);
    let incoming = match incoming_type(graph, input_anchor, function_declarations, visiting) {
        None | Some(EType::Pending) => return EType::Pending,
        Some(incoming) => incoming,
    };
    if flatten_type(&incoming)
        .iter()
        .any(|leaf| matches!(leaf, EType::Pending))
    {
        return EType::Pending;
    }
    if row_leaves(&incoming)
        .iter()
        .all(|leaf| matches!(cast_kind(leaf, &target), CastKind::Total))
    {
        target
    } else {
        EType::SumType(vec![target, EType::None])
    }
}

/// The normalized union of all branch types; `Pending` while the input or any branch is undecided.
fn match_output_type(
    graph: &crate::model::expr_graph::ExprGraph,
    patterns: &[crate::model::node::Id],
    input_anchor: &crate::model::anchor::Id,
    function_declarations: &FunctionDeclarations,
    visiting: &mut std::collections::HashSet<crate::model::anchor::Id>,
) -> EType {
    if patterns.is_empty() {
        return EType::Pending;
    }
    match incoming_type(graph, input_anchor, function_declarations, visiting) {
        None | Some(EType::Pending) => return EType::Pending,
        Some(_) => {}
    }
    let mut leaves: Vec<EType> = Vec::new();
    for pattern_id in patterns {
        let branch = match branch_type(graph, pattern_id, function_declarations, visiting) {
            None | Some(EType::Pending) => return EType::Pending,
            Some(t) => t,
        };
        leaves.extend(flatten_type(&branch));
    }
    // Narrowed, not flattened: `1` beside `2` stays `1|2`.
    let mut leaves = normalize_leaves(leaves);
    match leaves.len() {
        0 => EType::Pending,
        1 => leaves.remove(0),
        _ => EType::SumType(leaves),
    }
}

/// Type a Pattern's branch produces: whatever reaches the branch's own Output.
fn branch_type(
    graph: &crate::model::expr_graph::ExprGraph,
    pattern_id: &crate::model::node::Id,
    function_declarations: &FunctionDeclarations,
    visiting: &mut std::collections::HashSet<crate::model::anchor::Id>,
) -> Option<EType> {
    let crate::model::node::ENode::Pattern { output_node_id, .. } = graph.nodes.get(pattern_id)?
    else {
        return None;
    };
    let crate::model::node::ENode::Output { input_anchor } = graph.nodes.get(output_node_id)?
    else {
        return None;
    };
    incoming_type(graph, input_anchor, function_declarations, visiting)
}

/// Type flowing into `input` from the connected source anchor. `None` when the
/// input is unconnected or the source carries no type.
fn incoming_type(
    graph: &crate::model::expr_graph::ExprGraph,
    input: &crate::model::anchor::Id,
    function_declarations: &FunctionDeclarations,
    visiting: &mut std::collections::HashSet<crate::model::anchor::Id>,
) -> Option<EType> {
    let source = source_anchor_for_input(graph, input)?;
    anchor_type_guarded(graph, &source, function_declarations, visiting)
}

/// The output anchor feeding into `input`, if connected (edges are stored output → input).
pub fn source_anchor_for_input(
    graph: &crate::model::expr_graph::ExprGraph,
    input: &crate::model::anchor::Id,
) -> Option<crate::model::anchor::Id> {
    graph.incoming_edge.get(input).cloned()
}

/// What a run has proved about the graph, as literal types: `proved` per evaluated node,
/// `offered` the prompt answers waiting at Inputs. It never changes row counts, only what is drawn.
pub struct Known {
    proved: std::collections::HashMap<crate::model::node::Id, EType>,
    offered: std::collections::HashMap<crate::model::node::Id, EType>,
}

impl Known {
    /// No run, or none that has reached anything yet: the graph as written.
    pub fn nothing() -> Self {
        Self {
            proved: std::collections::HashMap::new(),
            offered: std::collections::HashMap::new(),
        }
    }

    /// Build from what a run produced.
    pub fn of(entries: impl IntoIterator<Item = (crate::model::node::Id, EType)>) -> Self {
        Self {
            proved: entries.into_iter().collect(),
            offered: std::collections::HashMap::new(),
        }
    }

    /// Add the prompt's answers, by Input node.
    pub fn offering(
        mut self,
        entries: impl IntoIterator<Item = (crate::model::node::Id, EType)>,
    ) -> Self {
        self.offered = entries.into_iter().collect();
        self
    }

    /// What is waiting outside `node_id`, if it is an Input and the prompt has
    /// been answered.
    pub fn offered_at(&self, node_id: &crate::model::node::Id) -> Option<&EType> {
        self.offered.get(node_id)
    }

    /// The type a run proved at `anchor_id`; output anchors only.
    pub fn at_output(
        &self,
        graph: &crate::model::expr_graph::ExprGraph,
        anchor_id: &crate::model::anchor::Id,
    ) -> Option<&EType> {
        let node_id = graph.anchor_to_node.get(anchor_id)?;
        let is_output = graph
            .nodes
            .get(node_id)?
            .anchors()
            .into_iter()
            .any(|(id, anchor)| {
                matches!(anchor, crate::model::anchor::EAnchor::Output) && &id == anchor_id
            });
        if !is_output {
            return Option::None;
        }
        self.proved.get(node_id)
    }

    /// The type a run proved for whatever feeds `input`.
    pub fn at_input(
        &self,
        graph: &crate::model::expr_graph::ExprGraph,
        input: &crate::model::anchor::Id,
    ) -> Option<&EType> {
        let source = source_anchor_for_input(graph, input)?;
        self.at_output(graph, &source)
    }
}

/// Literal an anchor's type is pinned to, if any; a run's proved value takes precedence.
pub fn anchor_literal(
    graph: &crate::model::expr_graph::ExprGraph,
    anchor_id: &crate::model::anchor::Id,
    known: &Known,
) -> Option<String> {
    if let Some(proved) = known.at_output(graph, anchor_id) {
        return leaf_literal(proved).map(str::to_string);
    }
    let node_id = graph.anchor_to_node.get(anchor_id)?;
    match graph.nodes.get(node_id)? {
        crate::model::node::ENode::Constant {
            r#type,
            output_anchor,
        } => (anchor_id == output_anchor)
            .then(|| crate::layout::value_of_etype(r#type))
            .flatten(),
        crate::model::node::ENode::Input {
            r#type,
            output_anchor,
            ..
        } => (anchor_id == output_anchor)
            .then(|| r#type.as_ref().and_then(crate::layout::value_of_etype))
            .flatten(),
        crate::model::node::ENode::TypeCast {
            r#type,
            input_anchor,
            output_anchor,
        } => (anchor_id == input_anchor || anchor_id == output_anchor)
            .then(|| r#type.as_ref().and_then(crate::layout::value_of_etype))
            .flatten(),
        crate::model::node::ENode::BranchInput {
            pattern,
            output_anchor,
        } => {
            if anchor_id != output_anchor {
                return None;
            }
            match graph.nodes.get(pattern)? {
                crate::model::node::ENode::Pattern { r#type, .. } => {
                    r#type.as_ref().and_then(crate::layout::value_of_etype)
                }
                _ => None,
            }
        }
        // FunctionCall, Match, Pattern, Output and Root carry no graph-level literal.
        _ => None,
    }
}
/// Literal of whatever feeds `input`, if any.
pub fn incoming_anchor_literal(
    graph: &crate::model::expr_graph::ExprGraph,
    input: &crate::model::anchor::Id,
    known: &Known,
) -> Option<String> {
    source_anchor_for_input(graph, input).and_then(|source| anchor_literal(graph, &source, known))
}

/// Structural type equality ignoring literals; sum members pair one to one, in any order.
pub fn types_match(a: &EType, b: &EType) -> bool {
    match (a, b) {
        (EType::Int(_), EType::Int(_))
        | (EType::Bool(_), EType::Bool(_))
        | (EType::String(_), EType::String(_))
        | (EType::Char(_), EType::Char(_))
        | (EType::None, EType::None)
        | (EType::Pending, EType::Pending) => true,
        (EType::SumType(x), EType::SumType(y)) => {
            let mut unpaired: Vec<&EType> = y.iter().collect();
            x.len() == y.len()
                && x.iter().all(|p| {
                    let Some(index) = unpaired.iter().position(|q| types_match(p, q)) else {
                        return false;
                    };
                    unpaired.swap_remove(index);
                    true
                })
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn sum_types_match_in_any_order() {
        let sum = super::EType::SumType;
        let int = || super::EType::Int(Option::None);
        let bool = || super::EType::Bool(Option::None);
        let none = || super::EType::None;
        assert!(super::types_match(
            &sum(vec![int(), none()]),
            &sum(vec![none(), int()])
        ));
        assert!(super::types_match(
            &sum(vec![int(), bool(), none()]),
            &sum(vec![none(), int(), bool()])
        ));
        assert!(
            !super::types_match(&sum(vec![int(), int()]), &sum(vec![int(), none()])),
            "one Integer member cannot answer for two"
        );
        assert!(
            !super::types_match(&sum(vec![int(), none()]), &sum(vec![none(), int(), none()])),
            "a member is left over"
        );
    }
}
