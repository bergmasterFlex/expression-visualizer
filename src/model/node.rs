#[derive(Debug, Clone, Eq, PartialEq, Hash, PartialOrd, Ord)]
pub struct Id(usize);

impl crate::common::TId for Id {
    fn zero() -> Self {
        Self(0)
    }

    fn next_id(&self) -> Self {
        Self(self.0 + 1)
    }
}

impl std::fmt::Display for Id {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Id({})", self.0)
    }
}

/// The node kinds. `Input`, `Output` and `BranchInput` are a volume's inside view of the
/// enclosing node's anchors, hence the shared names.
#[derive(Debug, Clone)]
pub enum ENode {
    /// Layout-only owner of the outermost scope; not a node kind of the language.
    Root {},
    Output {
        input_anchor: super::anchor::Id,
    },
    FunctionCall {
        function_declaration_id: super::function_declaration::FunctionDeclarationId,
        input_anchors: Vec<super::anchor::Id>,
        output_anchor: super::anchor::Id,
    },
    Constant {
        r#type: super::r#type::EType,
        output_anchor: super::anchor::Id,
    },
    TypeCast {
        /// Target type or literal; `None` until chosen (drawn as `Pending`).
        r#type: Option<super::r#type::EType>,
        input_anchor: super::anchor::Id,
        output_anchor: super::anchor::Id,
    },
    Input {
        name: String,
        /// Declared type of the values handed in; `None` only while the node is being built.
        r#type: Option<super::r#type::EType>,
        output_anchor: super::anchor::Id,
    },
    Match {
        /// The arms in check order, which is also their top-to-bottom draw order.
        patterns: Vec<super::node::Id>,
        input_anchor: super::anchor::Id,
        output_anchor: super::anchor::Id,
    },
    /// One arm of a Match. Lives beside the Match, not in its branch, and carries no anchor.
    Pattern {
        parent_match: super::node::Id,
        /// The type this arm matches; `None` until chosen, matching nothing.
        r#type: Option<super::r#type::EType>,
        output_node_id: super::node::Id,
    },
    /// The single entry of a Match branch, at branch-local (0,0,0), carrying the matched value.
    BranchInput {
        pattern: super::node::Id,
        output_anchor: super::anchor::Id,
    },
    /// The only way a value other than the matched one enters a branch; passes one declared
    /// type through unchanged (a mismatch is lint E8).
    Tunnel {
        /// `None` only while the node is being built.
        r#type: Option<super::r#type::EType>,
        input_anchor: super::anchor::Id,
        output_anchor: super::anchor::Id,
    },
}

impl ENode {
    pub fn anchors(&self) -> Vec<(super::anchor::Id, super::anchor::EAnchor)> {
        match self {
            ENode::FunctionCall {
                input_anchors,
                output_anchor,
                ..
            } => input_anchors
                .clone()
                .into_iter()
                .enumerate()
                .map(|(i, anchor_id)| {
                    (
                        anchor_id,
                        super::anchor::EAnchor::Input(super::anchor::InputAnchor { order_num: i }),
                    )
                })
                .chain(vec![(
                    output_anchor.clone(),
                    super::anchor::EAnchor::Output,
                )])
                .collect(),
            ENode::Output { input_anchor } => vec![(
                input_anchor.clone(),
                super::anchor::EAnchor::Input(super::anchor::InputAnchor { order_num: 0 }),
            )],
            ENode::Constant { output_anchor, .. } => {
                vec![(output_anchor.clone(), super::anchor::EAnchor::Output)]
            }
            ENode::TypeCast {
                input_anchor,
                output_anchor,
                ..
            } => vec![
                (
                    input_anchor.clone(),
                    super::anchor::EAnchor::Input(super::anchor::InputAnchor { order_num: 0 }),
                ),
                (output_anchor.clone(), super::anchor::EAnchor::Output),
            ],
            ENode::Input { output_anchor, .. } => {
                vec![(output_anchor.clone(), super::anchor::EAnchor::Output)]
            }
            ENode::Match {
                input_anchor,
                output_anchor,
                ..
            } => vec![
                (
                    input_anchor.clone(),
                    super::anchor::EAnchor::Input(super::anchor::InputAnchor { order_num: 0 }),
                ),
                (output_anchor.clone(), super::anchor::EAnchor::Output),
            ],
            ENode::BranchInput { output_anchor, .. } => {
                vec![(output_anchor.clone(), super::anchor::EAnchor::Output)]
            }
            // Real anchors, so an edge can end on a Tunnel's input.
            ENode::Tunnel {
                input_anchor,
                output_anchor,
                ..
            } => vec![
                (
                    input_anchor.clone(),
                    super::anchor::EAnchor::Input(super::anchor::InputAnchor { order_num: 0 }),
                ),
                (output_anchor.clone(), super::anchor::EAnchor::Output),
            ],
            ENode::Pattern { .. } | ENode::Root { .. } => vec![],
        }
    }

    pub fn input_anchors(&self) -> Vec<(super::anchor::Id, super::anchor::InputAnchor)> {
        self.anchors()
            .iter()
            .filter_map(|(id, anchor)| {
                if let super::anchor::EAnchor::Input(input_anchor) = anchor {
                    Some((id.clone(), input_anchor.clone()))
                } else {
                    None
                }
            })
            .collect()
    }
}
