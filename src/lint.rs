//! Static checks on a graph before a run: every node is checked, reachable or not, and each
//! diagnostic names the node it is about. Unreachability is reported once per dangling run, at its end.

type FunctionDeclarations = std::collections::HashMap<
    crate::model::function_declaration::FunctionDeclarationId,
    crate::model::function_declaration::FunctionDeclaration,
>;

/// How much a diagnostic is worth stopping for; sorted worst first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    /// The run cannot start: something is missing, or a value could not get through (E7, E8).
    Error,
    /// The run starts, but something in it is provably dead.
    Warning,
    /// True of the graph and worth saying, but nothing to fix.
    // Nothing produces one yet (likely source: a `CastKind::Partial` cast).
    #[allow(dead_code)]
    Note,
}

impl Severity {
    /// The glyph the panel marks a row with.
    pub fn glyph(&self) -> &'static str {
        match self {
            Severity::Error => "●",
            Severity::Warning => "▲",
            Severity::Note => "○",
        }
    }
}

/// One thing that is wrong, and where.
#[derive(Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub severity: Severity,
    /// The node it is about; currently always `Some`.
    pub node: Option<crate::model::node::Id>,
    pub message: String,
}

/// Everything wrong with `root`, worst first. Checks run on the flattened graph, since a
/// Tunnel's input is wired from the enclosing scope.
pub fn check(root: &crate::layout::LayoutGraph, decls: &FunctionDeclarations) -> Vec<Diagnostic> {
    let graph = root.flattened_graph();
    let mut out: Vec<Diagnostic> = Vec::new();

    // E1.
    if !crate::infer::output_has_input(&root.graph) {
        out.push(Diagnostic {
            severity: Severity::Error,
            // The root's own Output, not a branch's.
            node: Some(root.graph.output_node_id.clone()),
            message: "Nothing is connected to the Output".to_string(),
        });
    }

    let reachable = reachable_from_outputs(&graph);
    let tails = unreachable_tails(&graph, &reachable);

    // E6 first: a cycle makes every type behind it `Pending`.
    for id in cyclic_nodes(&graph) {
        out.push(Diagnostic {
            severity: Severity::Error,
            message: format!(
                "{} feeds itself, through its inputs or its branches",
                label(&graph, &id, decls)
            ),
            node: Some(id),
        });
    }

    // Sorted so the list does not reshuffle every frame.
    let mut ids: Vec<crate::model::node::Id> = graph.nodes.keys().cloned().collect();
    ids.sort();

    for id in ids {
        let Some(node) = graph.nodes.get(&id) else {
            continue;
        };
        // W5: only the tail of each unreachable run.
        if tails.contains(&id) {
            out.push(Diagnostic {
                severity: Severity::Warning,
                message: format!("Unreachable node: {}", label(&graph, &id, decls)),
                node: Some(id.clone()),
            });
        }

        check_node(&graph, &id, node, decls, &mut out);
    }

    // Stable sort, so equal severities keep the id order.
    out.sort_by_key(|d| d.severity);
    out
}

fn check_node(
    graph: &crate::model::expr_graph::ExprGraph,
    id: &crate::model::node::Id,
    node: &crate::model::node::ENode,
    decls: &FunctionDeclarations,
    out: &mut Vec<Diagnostic>,
) {
    let name = label(graph, id, decls);

    // E3. Nodes built before they are typed.
    let untyped = match node {
        crate::model::node::ENode::Input { r#type, .. } => r#type.is_none().then_some("Input"),
        crate::model::node::ENode::TypeCast { r#type, .. } => {
            r#type.is_none().then_some("TypeCast")
        }
        crate::model::node::ENode::Pattern { r#type, .. } => r#type.is_none().then_some("Arm"),
        crate::model::node::ENode::Tunnel { r#type, .. } => r#type.is_none().then_some("Tunnel"),
        _ => None,
    };
    if let Some(kind) = untyped {
        out.push(Diagnostic {
            severity: Severity::Error,
            node: Some(id.clone()),
            message: format!("{} declares no type", kind),
        });
    }

    // E4.
    if let crate::model::node::ENode::Match { patterns, .. } = node {
        if patterns.is_empty() {
            out.push(Diagnostic {
                severity: Severity::Error,
                node: Some(id.clone()),
                message: "Match has no arms".to_string(),
            });
        }
    }

    // E5. Before any message that would name the function, which would panic.
    if let crate::model::node::ENode::FunctionCall {
        function_declaration_id,
        ..
    } = node
    {
        if !decls.contains_key(function_declaration_id) {
            out.push(Diagnostic {
                severity: Severity::Error,
                node: Some(id.clone()),
                message: "Call names a function the catalogue does not hold".to_string(),
            });
            return;
        }
    }

    // E2. The outermost Output's input is E1's to report.
    let inputs = if *id == graph.output_node_id {
        Vec::new()
    } else {
        node.input_anchors()
    };
    for (anchor_id, anchor) in inputs {
        if crate::infer::source_anchor_for_input(graph, &anchor_id).is_some() {
            continue;
        }
        out.push(Diagnostic {
            severity: Severity::Error,
            node: Some(id.clone()),
            message: match input_name(node, &anchor, decls) {
                Some(param) => format!("{}: input \"{}\" is not connected", name, param),
                None => format!("{}: input is not connected", name),
            },
        });
    }

    match node {
        crate::model::node::ENode::TypeCast {
            r#type: Some(target),
            input_anchor,
            ..
        } => check_cast(graph, id, &name, target, input_anchor, decls, out),
        crate::model::node::ENode::Match {
            patterns,
            input_anchor,
            ..
        } => check_match(graph, id, patterns, input_anchor, decls, out),
        crate::model::node::ENode::Tunnel {
            r#type: Some(declared),
            input_anchor,
            ..
        } => {
            // No `base_type_of`: a Tunnel is only ever given a base type.
            let declared = crate::infer::from_model_type(declared);
            // E8 for a Tunnel: it converts nothing, so an uncovered value would stop the run
            // at a Match downstream.
            if let Some(arriving) = crate::infer::incoming_anchor_type(graph, input_anchor, decls) {
                if !arriving_agrees(&declared, &arriving) {
                    out.push(Diagnostic {
                        severity: Severity::Error,
                        node: Some(id.clone()),
                        message: format!(
                            "Tunnel lets through {} but {} arrives",
                            declared.to_string(),
                            arriving.to_string()
                        ),
                    });
                }
            }
        }
        crate::model::node::ENode::FunctionCall {
            function_declaration_id,
            input_anchors,
            ..
        } => {
            // E8 for a call. Untyped parameters (`=`, `!=`) are unconstrained and skipped.
            let Some(declaration) = decls.get(function_declaration_id) else {
                return;
            };
            for (index, anchor_id) in input_anchors.iter().enumerate() {
                let Some(parameter) = declaration.inputs.get(index) else {
                    continue;
                };
                let Some(expected) = parameter.r#type.as_ref() else {
                    continue;
                };
                let Some(arriving) = crate::infer::incoming_anchor_type(graph, anchor_id, decls)
                else {
                    continue;
                };
                if !arriving_agrees(expected, &arriving) {
                    out.push(Diagnostic {
                        severity: Severity::Error,
                        node: Some(id.clone()),
                        message: format!(
                            "{}: \"{}\" takes {} but {} arrives",
                            name,
                            parameter.name,
                            expected.to_string(),
                            arriving.to_string()
                        ),
                    });
                }
            }
        }
        _ => {}
    }
}

/// Whether what arrives is covered by what is declared; `Pending` counts as agreeing (it is
/// reported elsewhere).
fn arriving_agrees(declared: &crate::infer::EType, arriving: &crate::infer::EType) -> bool {
    if crate::infer::row_leaves(arriving).is_empty() {
        return true;
    }
    crate::infer::subsumes(declared, arriving)
}

/// W3. A cast every one of whose input rows becomes `none`.
fn check_cast(
    graph: &crate::model::expr_graph::ExprGraph,
    id: &crate::model::node::Id,
    name: &str,
    target: &crate::model::r#type::EType,
    input_anchor: &crate::model::anchor::Id,
    decls: &FunctionDeclarations,
    out: &mut Vec<Diagnostic>,
) {
    let target = crate::infer::from_model_type(target);
    let Some(arriving) = crate::infer::incoming_anchor_type(graph, input_anchor, decls) else {
        return;
    };
    let rows = crate::infer::row_leaves(&arriving);
    if rows.is_empty() {
        return;
    }
    if rows
        .iter()
        .all(|row| crate::infer::cast_kind(row, &target) == crate::infer::CastKind::AlwaysNone)
    {
        out.push(Diagnostic {
            severity: Severity::Warning,
            node: Some(id.clone()),
            message: format!(
                "{}: nothing arriving as {} can become {}",
                name,
                arriving.to_string(),
                target.to_string()
            ),
        });
    }
}

/// E7 and W2, using the same span arithmetic the renderer draws from.
fn check_match(
    graph: &crate::model::expr_graph::ExprGraph,
    id: &crate::model::node::Id,
    patterns: &[crate::model::node::Id],
    input_anchor: &crate::model::anchor::Id,
    decls: &FunctionDeclarations,
    out: &mut Vec<Diagnostic>,
) {
    let Some(scrutinee) = crate::infer::incoming_anchor_type(graph, input_anchor, decls) else {
        return;
    };
    // An untyped arm is E3's business and claims nothing here.
    let arms: Vec<(crate::model::node::Id, crate::infer::EType)> = patterns
        .iter()
        .filter_map(|pattern_id| match graph.nodes.get(pattern_id) {
            Some(crate::model::node::ENode::Pattern {
                r#type: Some(t), ..
            }) => Some((pattern_id.clone(), crate::infer::from_model_type(t))),
            _ => None,
        })
        .collect();
    if arms.is_empty() {
        return;
    }

    for row in crate::infer::row_leaves(&scrutinee) {
        let claimed: Vec<Option<crate::infer::RowSpan>> = arms
            .iter()
            .map(|(_, arm)| crate::infer::claimed_span(&row, arm))
            .collect();

        // E7.
        let spans: Vec<crate::infer::RowSpan> = claimed.iter().flatten().copied().collect();
        if !crate::infer::spans_cover_band(&spans) {
            out.push(Diagnostic {
                severity: Severity::Error,
                node: Some(id.clone()),
                message: format!("Non-exhaustive Match: {} not covered", row.to_string()),
            });
        }

        // W2. An arm is redundant where a single earlier arm already claims all of it. Arms that
        // only jointly cover it go unreported.
        for (index, span) in claimed.iter().enumerate() {
            let Some(span) = span else { continue };
            if span.is_degenerate() {
                continue;
            }
            let shadowed = claimed[..index]
                .iter()
                .flatten()
                .any(|earlier| covers(earlier, span));
            if shadowed {
                out.push(Diagnostic {
                    severity: Severity::Warning,
                    node: Some(arms[index].0.clone()),
                    message: format!(
                        "Arm {} is never reached: an arm above it already takes every {}",
                        arms[index].1.to_string(),
                        row.to_string()
                    ),
                });
            }
        }
    }
}

/// Whether `outer` takes the whole of what `inner` takes.
fn covers(outer: &crate::infer::RowSpan, inner: &crate::infer::RowSpan) -> bool {
    outer.top <= inner.top + f32::EPSILON && outer.bottom >= inner.bottom - f32::EPSILON
}

/// Every node some `Output`'s input reaches, walking backwards along input edges. Each scope's
/// Output is a seed; a Match does not reach into its arms.
fn reachable_from_outputs(
    graph: &crate::model::expr_graph::ExprGraph,
) -> std::collections::HashSet<crate::model::node::Id> {
    let mut seen = std::collections::HashSet::new();
    let mut stack = vec![graph.output_node_id.clone()];
    stack.extend(graph.nodes.values().filter_map(|node| match node {
        crate::model::node::ENode::Pattern { output_node_id, .. } => Some(output_node_id.clone()),
        _ => None,
    }));
    while let Some(id) = stack.pop() {
        if !seen.insert(id.clone()) {
            continue;
        }
        let Some(node) = graph.nodes.get(&id) else {
            continue;
        };
        for (anchor_id, _) in node.input_anchors() {
            let Some(source) = crate::infer::source_anchor_for_input(graph, &anchor_id) else {
                continue;
            };
            if let Some(producer) = graph.anchor_to_node.get(&source) {
                stack.push(producer.clone());
            }
        }
    }
    seen
}

/// Which unreachable nodes are worth a line: the last of each dangling run. Root, Pattern and
/// BranchInput never are.
fn unreachable_tails(
    graph: &crate::model::expr_graph::ExprGraph,
    reachable: &std::collections::HashSet<crate::model::node::Id>,
) -> std::collections::HashSet<crate::model::node::Id> {
    let speaks_for_itself = |id: &crate::model::node::Id| {
        if reachable.contains(id) {
            return false;
        }
        !matches!(
            graph.nodes.get(id),
            None | Some(
                crate::model::node::ENode::Root { .. }
                    | crate::model::node::ENode::Pattern { .. }
                    | crate::model::node::ENode::BranchInput { .. }
            )
        )
    };
    // A producer feeding another unreachable node is not the end of its run.
    let mut feeds_the_dead: std::collections::HashSet<crate::model::node::Id> =
        std::collections::HashSet::new();
    for (to, from) in &graph.incoming_edge {
        let Some(producer) = graph.anchor_to_node.get(from) else {
            continue;
        };
        if !speaks_for_itself(producer) {
            continue;
        }
        if graph
            .anchor_to_node
            .get(to)
            .is_some_and(|consumer| speaks_for_itself(consumer))
        {
            feeds_the_dead.insert(producer.clone());
        }
    }
    graph
        .nodes
        .keys()
        .filter(|id| speaks_for_itself(id) && !feeds_the_dead.contains(*id))
        .cloned()
        .collect()
}

/// Nodes on a cycle of input edges or hierarchy dependencies (`ExprGraph::producers_of`).
/// The editor refuses cycles; this is a net, as the evaluator would overflow the stack on one.
fn cyclic_nodes(graph: &crate::model::expr_graph::ExprGraph) -> Vec<crate::model::node::Id> {
    let mut on_cycle = std::collections::BTreeSet::new();
    let mut settled = std::collections::HashSet::new();
    let mut ids: Vec<&crate::model::node::Id> = graph.nodes.keys().collect();
    ids.sort();
    for id in ids {
        walk(graph, id, &mut Vec::new(), &mut settled, &mut on_cycle);
    }
    on_cycle.into_iter().collect()
}

fn walk(
    graph: &crate::model::expr_graph::ExprGraph,
    id: &crate::model::node::Id,
    path: &mut Vec<crate::model::node::Id>,
    settled: &mut std::collections::HashSet<crate::model::node::Id>,
    on_cycle: &mut std::collections::BTreeSet<crate::model::node::Id>,
) {
    if let Some(at) = path.iter().position(|seen| seen == id) {
        // Everything from the revisit onward is the loop itself.
        on_cycle.extend(path[at..].iter().cloned());
        return;
    }
    if settled.contains(id) {
        return;
    }
    if !graph.nodes.contains_key(id) {
        return;
    }
    path.push(id.clone());
    for producer in graph.producers_of(id) {
        walk(graph, &producer, path, settled, on_cycle);
    }
    path.pop();
    settled.insert(id.clone());
}

/// What a parameter is called; `None` unless the node is a FunctionCall with a known declaration.
fn input_name(
    node: &crate::model::node::ENode,
    anchor: &crate::model::anchor::InputAnchor,
    decls: &FunctionDeclarations,
) -> Option<String> {
    let crate::model::node::ENode::FunctionCall {
        function_declaration_id,
        ..
    } = node
    else {
        return None;
    };
    decls
        .get(function_declaration_id)
        .and_then(|declaration| declaration.inputs.get(anchor.order_num))
        .map(|parameter| parameter.name.clone())
}

/// How a node is named in a diagnostic. Never panics, even on a graph E5 reports.
fn label(
    graph: &crate::model::expr_graph::ExprGraph,
    id: &crate::model::node::Id,
    decls: &FunctionDeclarations,
) -> String {
    let Some(node) = graph.nodes.get(id) else {
        return "Node".to_string();
    };
    match node {
        crate::model::node::ENode::Root {} => "Root".to_string(),
        crate::model::node::ENode::Output { .. } => "Output".to_string(),
        crate::model::node::ENode::FunctionCall {
            function_declaration_id,
            ..
        } => decls
            .get(function_declaration_id)
            .map(|declaration| declaration.name.clone())
            .unwrap_or_else(|| "Call".to_string()),
        crate::model::node::ENode::Constant { r#type, .. } => r#type.to_string(),
        crate::model::node::ENode::Input { name, .. } if !name.is_empty() => {
            format!("Input \"{}\"", name)
        }
        crate::model::node::ENode::Input { .. } => "Input".to_string(),
        crate::model::node::ENode::TypeCast { .. } => "TypeCast".to_string(),
        crate::model::node::ENode::Match { .. } => "Match".to_string(),
        crate::model::node::ENode::Pattern { .. } => "Arm".to_string(),
        crate::model::node::ENode::BranchInput { .. } => "Branch input".to_string(),
        crate::model::node::ENode::Tunnel { .. } => "Tunnel".to_string(),
    }
}
