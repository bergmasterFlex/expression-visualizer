#[derive(Clone, Debug)]
pub struct ExprGraph {
    pub nodes: std::collections::HashMap<super::node::Id, super::node::ENode>,
    pub anchors: std::collections::HashMap<super::anchor::Id, super::anchor::EAnchor>,
    pub anchor_to_node: std::collections::HashMap<super::anchor::Id, super::node::Id>,
    /// Edges keyed by input anchor, valued by the output feeding it: at most one edge per input.
    pub incoming_edge: std::collections::HashMap<super::anchor::Id, super::anchor::Id>,
    /// The Output node terminating this graph; always present.
    pub output_node_id: super::node::Id,
}

impl ExprGraph {
    /// A graph containing only its terminating `Output` node.
    pub fn new(
        node_id_domain: crate::common::IdDomain<super::node::Id>,
        anchor_id_domain: crate::common::IdDomain<super::anchor::Id>,
    ) -> (
        Self,
        crate::common::IdDomain<super::node::Id>,
        crate::common::IdDomain<super::anchor::Id>,
    ) {
        let (node_id_domain, output_node_id) = node_id_domain.next_id();
        let (anchor_id_domain, output_input_anchor_id) = anchor_id_domain.next_id();
        let graph = Self {
            nodes: std::collections::HashMap::new(),
            anchors: std::collections::HashMap::new(),
            anchor_to_node: std::collections::HashMap::new(),
            incoming_edge: std::collections::HashMap::new(),
            output_node_id: output_node_id.clone(),
        }
        .plus_node(
            output_node_id,
            super::node::ENode::Output {
                input_anchor: output_input_anchor_id,
            },
        );
        (graph, node_id_domain, anchor_id_domain)
    }

    /// Sub-graph for a Match branch: its Output plus the `BranchInput` belonging to `pattern`.
    pub fn new_pattern_sub_graph(
        node_id_domain: crate::common::IdDomain<super::node::Id>,
        anchor_id_domain: crate::common::IdDomain<super::anchor::Id>,
        pattern: super::node::Id,
    ) -> (
        crate::common::IdDomain<super::node::Id>,
        crate::common::IdDomain<super::anchor::Id>,
        Self,
        super::node::Id,
        super::node::Id,
    ) {
        let (sub_graph, node_id_domain, anchor_id_domain) =
            Self::new(node_id_domain, anchor_id_domain);
        let output_node_id = sub_graph.output_node_id.clone();
        let (node_id_domain, branch_input_id) = node_id_domain.next_id();
        let (anchor_id_domain, branch_input_anchor_id) = anchor_id_domain.next_id();
        let sub_graph = sub_graph.plus_node(
            branch_input_id.clone(),
            super::node::ENode::BranchInput {
                pattern,
                output_anchor: branch_input_anchor_id,
            },
        );
        (
            node_id_domain,
            anchor_id_domain,
            sub_graph,
            output_node_id,
            branch_input_id,
        )
    }

    /// Union `other` into this graph, keeping this graph's `output_node_id`.
    /// Only the root graph records edges, so `other.incoming_edge` must be empty.
    pub fn merged_with(self, other: Self) -> Self {
        debug_assert!(
            other.incoming_edge.is_empty(),
            "merged_with: only the root graph records edges"
        );
        Self {
            nodes: self.nodes.into_iter().chain(other.nodes).collect(),
            anchors: self.anchors.into_iter().chain(other.anchors).collect(),
            anchor_to_node: self
                .anchor_to_node
                .into_iter()
                .chain(other.anchor_to_node)
                .collect(),
            incoming_edge: self
                .incoming_edge
                .into_iter()
                .chain(other.incoming_edge)
                .collect(),
            output_node_id: self.output_node_id,
        }
    }

    /// Wire `from` to `to`, replacing whatever arrived at `to`.
    pub fn plus_edge(&self, from: super::anchor::Id, to: super::anchor::Id) -> Self {
        Self {
            anchors: self.anchors.clone(),
            nodes: self.nodes.clone(),
            anchor_to_node: self.anchor_to_node.clone(),
            output_node_id: self.output_node_id.clone(),
            incoming_edge: self
                .incoming_edge
                .clone()
                .into_iter()
                .chain(vec![(to, from)])
                .collect(),
        }
    }

    /// Keep only edges whose both ends are in `live`; sweeps edges left dangling by removals in
    /// sub-graphs, since every edge is recorded on the root.
    pub fn retaining_edges(&self, live: &std::collections::HashSet<super::anchor::Id>) -> Self {
        Self {
            nodes: self.nodes.clone(),
            anchors: self.anchors.clone(),
            anchor_to_node: self.anchor_to_node.clone(),
            output_node_id: self.output_node_id.clone(),
            incoming_edge: self
                .incoming_edge
                .clone()
                .into_iter()
                .filter(|(to, from)| live.contains(to) && live.contains(from))
                .collect(),
        }
    }

    pub fn plus_node(&self, node_id: super::node::Id, n: super::node::ENode) -> Self {
        let anchors = n.anchors();
        Self {
            anchors: self
                .anchors
                .clone()
                .into_iter()
                .chain(anchors.clone())
                .collect(),
            nodes: self
                .nodes
                .clone()
                .into_iter()
                .chain(vec![(node_id.clone(), n)])
                .collect(),
            anchor_to_node: self
                .anchor_to_node
                .clone()
                .into_iter()
                .chain(anchors.into_iter().map(|(id, _)| (id, node_id.clone())))
                .collect(),
            incoming_edge: self.incoming_edge.clone(),
            output_node_id: self.output_node_id.clone(),
        }
    }

    /// Replace `n_id`'s node; the replacement must have the same anchors.
    pub fn with_node_replaced(&self, n_id: &super::node::Id, new_node: super::node::ENode) -> Self {
        Self {
            nodes: self
                .nodes
                .clone()
                .into_iter()
                .map(|(id, n)| {
                    if id == *n_id {
                        (id, new_node.clone())
                    } else {
                        (id, n)
                    }
                })
                .collect(),
            anchors: self.anchors.clone(),
            anchor_to_node: self.anchor_to_node.clone(),
            incoming_edge: self.incoming_edge.clone(),
            output_node_id: self.output_node_id.clone(),
        }
    }

    pub fn minus_node(&self, n_id: &super::node::Id) -> Self {
        let anchor_ids = self
            .nodes
            .get(n_id)
            .unwrap()
            .anchors()
            .into_iter()
            .map(|(id, _)| id)
            .collect::<Vec<_>>();
        Self {
            nodes: self
                .nodes
                .clone()
                .into_iter()
                .filter(|(id, _)| id != n_id)
                .collect(),
            anchors: self
                .anchors
                .clone()
                .into_iter()
                .filter(|(id, _)| !anchor_ids.contains(id))
                .collect(),
            anchor_to_node: self
                .anchor_to_node
                .clone()
                .into_iter()
                .filter(|(id, _)| !anchor_ids.contains(id))
                .collect(),
            incoming_edge: self
                .incoming_edge
                .clone()
                .into_iter()
                .filter(|(to, from)| !anchor_ids.contains(to) && !anchor_ids.contains(from))
                .collect(),
            output_node_id: self.output_node_id.clone(),
        }
    }

    /// The node producing the value that arrives at `input`, if any.
    /// Panics if the producing anchor belongs to no node (an unswept dangling edge).
    pub fn source_node_for_input(&self, input: &super::anchor::Id) -> Option<super::node::Id> {
        self.incoming_edge
            .get(input)
            .map(|from| self.anchor_to_node.get(from).unwrap().clone())
    }

    /// Every wired input of `node_id` with the node it arrives from.
    pub fn source_nodes_by_input(
        &self,
        node_id: &super::node::Id,
    ) -> Vec<(super::anchor::Id, super::node::Id)> {
        self.nodes
            .get(node_id)
            .into_iter()
            .flat_map(|node| node.input_anchors())
            .filter_map(|(anchor_id, _)| {
                self.source_node_for_input(&anchor_id)
                    .map(|node_id| (anchor_id, node_id))
            })
            .collect()
    }

    /// Every node whose value `node_id` needs first: its wired inputs, plus each branch `Output`
    /// for a `Match` and the Match input's producer for a `BranchInput`.
    /// Tolerates broken graphs (used by `lint`).
    pub fn producers_of(&self, node_id: &super::node::Id) -> Vec<super::node::Id> {
        let Some(node) = self.nodes.get(node_id) else {
            return Vec::new();
        };
        let producer_at = |input: &super::anchor::Id| {
            self.incoming_edge
                .get(input)
                .and_then(|from| self.anchor_to_node.get(from))
                .cloned()
        };
        let wired = node
            .input_anchors()
            .into_iter()
            .filter_map(|(anchor_id, _)| producer_at(&anchor_id));
        let nested: Vec<super::node::Id> = match node {
            super::node::ENode::Match { patterns, .. } => patterns
                .iter()
                .filter_map(|pattern| match self.nodes.get(pattern) {
                    Some(super::node::ENode::Pattern { output_node_id, .. }) => {
                        Some(output_node_id.clone())
                    }
                    _ => None,
                })
                .collect(),
            super::node::ENode::BranchInput { pattern, .. } => match self.nodes.get(pattern) {
                Some(super::node::ENode::Pattern { parent_match, .. }) => {
                    match self.nodes.get(parent_match) {
                        Some(super::node::ENode::Match { input_anchor, .. }) => {
                            producer_at(input_anchor).into_iter().collect()
                        }
                        _ => Vec::new(),
                    }
                }
                _ => Vec::new(),
            },
            _ => Vec::new(),
        };
        wired.chain(nested).collect()
    }

    /// Whether `consumer` transitively needs `producer`; not reflexive, terminates on cycles.
    pub fn depends_on(&self, consumer: &super::node::Id, producer: &super::node::Id) -> bool {
        let mut visited: std::collections::HashSet<super::node::Id> =
            std::collections::HashSet::new();
        let mut stack = self.producers_of(consumer);
        while let Some(id) = stack.pop() {
            if id == *producer {
                return true;
            }
            if visited.insert(id.clone()) {
                stack.extend(self.producers_of(&id));
            }
        }
        false
    }

    /// Whether wiring `from` into `to` would close a cycle; ask it of the flattened graph.
    pub fn closes_cycle(&self, from: &super::anchor::Id, to: &super::anchor::Id) -> bool {
        match (self.anchor_to_node.get(from), self.anchor_to_node.get(to)) {
            (Some(producer), Some(consumer)) => {
                producer == consumer || self.depends_on(producer, consumer)
            }
            _ => false,
        }
    }
}
