#[derive(Clone)]
pub struct State {
    pub node_ids_to_values: std::collections::HashMap<crate::model::node::Id, EValue>,
    /// Why a node produced `none`; an entry only where the node itself failed, not where it
    /// passed one on. Written only by `with_produced`, always together with a value.
    pub trace: std::collections::HashMap<crate::model::node::Id, String>,
}

#[derive(Clone)]
pub enum EValue {
    Bool(bool),
    Int(i32),
    String(String),
    Char(char),
    None,
}

/// A produced value and, only when it is `none`, the reason for it.
pub struct Produced {
    value: EValue,
    reason: Option<String>,
}

impl From<EValue> for Produced {
    fn from(value: EValue) -> Self {
        Self {
            value,
            reason: None,
        }
    }
}

impl Produced {
    fn none_because(reason: String) -> Self {
        Self {
            value: EValue::None,
            reason: Some(reason),
        }
    }
}

impl State {
    fn empty() -> Self {
        Self {
            node_ids_to_values: std::collections::HashMap::new(),
            trace: std::collections::HashMap::new(),
        }
    }

    /// The step before the first: prompt answers wait outside the Inputs and nothing is read yet.
    pub fn nothing_yet() -> Self {
        Self::empty()
    }

    pub fn eval_next_step(
        &self,
        graph: &crate::model::expr_graph::ExprGraph,
        user_input_values: &std::collections::HashMap<crate::model::node::Id, EValue>,
        (visitor_node_id, visitor_node): (crate::model::node::Id, crate::model::node::ENode),
        function_declarations: &std::collections::HashMap<
            crate::model::function_declaration::FunctionDeclarationId,
            crate::model::function_declaration::FunctionDeclaration,
        >,
    ) -> Result<Self, Vec<String>> {
        if self.node_ids_to_values.contains_key(&visitor_node_id) {
            Ok(self.clone())
        } else {
            let input_anchor_ids_to_node_ids = graph.source_nodes_by_input(&visitor_node_id);
            let input_anchor_ids_to_values = input_anchor_ids_to_node_ids
                .iter()
                .filter_map(|(anchor_id, node_id)| {
                    self.node_ids_to_values
                        .get(node_id)
                        .map(|value| (anchor_id.clone(), value.clone()))
                })
                .collect::<std::collections::HashMap<_, _>>();
            // Comparable because an input anchor carries at most one incoming edge.
            if input_anchor_ids_to_node_ids.len() == input_anchor_ids_to_values.len() {
                self.eval_value_for_node(
                    &visitor_node_id,
                    visitor_node,
                    input_anchor_ids_to_values,
                    user_input_values,
                    graph,
                    function_declarations,
                )
            } else {
                let next_step_sub_evals = input_anchor_ids_to_node_ids
                    .into_iter()
                    .map(|(_, node_id)| match graph.nodes.get(&node_id).cloned() {
                        Some(node) => self.eval_next_step(
                            graph,
                            user_input_values,
                            (node_id, node),
                            function_declarations,
                        ),
                        None => Err(vec![format!("node {} not found", node_id)]),
                    })
                    .collect::<Vec<Result<Self, Vec<String>>>>();
                let errors = next_step_sub_evals
                    .iter()
                    .filter_map(|result| result.as_ref().err())
                    .flatten()
                    .cloned()
                    .collect::<Vec<String>>();
                if errors.is_empty() {
                    Ok(next_step_sub_evals
                        .into_iter()
                        .filter_map(Result::ok)
                        .fold(self.clone(), Self::merged_with))
                } else {
                    Err(errors)
                }
            }
        }
    }

    /// Record what `node_id` produced; a reason only when the node itself failed.
    fn with_produced(&self, node_id: &crate::model::node::Id, produced: Produced) -> Self {
        Self {
            node_ids_to_values: self
                .node_ids_to_values
                .clone()
                .into_iter()
                .chain(vec![(node_id.clone(), produced.value)])
                .collect(),
            trace: self
                .trace
                .clone()
                .into_iter()
                .chain(produced.reason.map(|reason| (node_id.clone(), reason)))
                .collect(),
        }
    }

    /// Record a value passed on from elsewhere, so without a reason.
    fn with_value(&self, node_id: &crate::model::node::Id, value: EValue) -> Self {
        self.with_produced(node_id, value.into())
    }

    fn merged_with(self, other: Self) -> Self {
        Self {
            node_ids_to_values: self
                .node_ids_to_values
                .into_iter()
                .chain(other.node_ids_to_values)
                .collect(),
            trace: self.trace.into_iter().chain(other.trace).collect(),
        }
    }

    pub fn eval_value_for_node(
        &self,
        node_id: &crate::model::node::Id,
        node: crate::model::node::ENode,
        input_anchor_ids_to_values: std::collections::HashMap<crate::model::anchor::Id, EValue>,
        user_input_values: &std::collections::HashMap<crate::model::node::Id, EValue>,
        graph: &crate::model::expr_graph::ExprGraph,
        function_declarations: &std::collections::HashMap<
            crate::model::function_declaration::FunctionDeclarationId,
            crate::model::function_declaration::FunctionDeclaration,
        >,
    ) -> Result<Self, Vec<String>> {
        match node {
            crate::model::node::ENode::Root {} => {
                Err(vec!["cannot get value of a root node".to_string()])
            }
            crate::model::node::ENode::Output { input_anchor } => input_anchor_ids_to_values
                .get(&input_anchor)
                .cloned()
                .map(|value| self.with_value(node_id, value))
                .ok_or_else(|| vec!["no value found for input anchor for output".to_string()]),
            crate::model::node::ENode::FunctionCall {
                function_declaration_id,
                input_anchors,
                ..
            } => {
                let mut sorted_input_anchors = input_anchors.clone();
                sorted_input_anchors.sort_by_key(|anchor_id| match graph.anchors.get(anchor_id) {
                    Some(crate::model::anchor::EAnchor::Input(input_anchor)) => {
                        input_anchor.order_num
                    }
                    _ => usize::MAX,
                });
                sorted_input_anchors
                    .iter()
                    .map(|anchor_id| {
                        input_anchor_ids_to_values
                            .get(anchor_id)
                            .cloned()
                            .ok_or(format!("no value found for input anchor {:?}", anchor_id))
                    })
                    .collect::<Result<Vec<EValue>, String>>()
                    .and_then(|arguments| {
                        function_declarations
                            .get(&function_declaration_id)
                            .ok_or(format!(
                                "function declaration with id {} not found",
                                function_declaration_id.0
                            ))
                            .and_then(|function_declaration| {
                                Self::eval_value_for_function_call(function_declaration, arguments)
                            })
                    })
                    .map(|produced| self.with_produced(node_id, produced))
                    .map_err(|error| vec![error])
            }
            crate::model::node::ENode::Constant { r#type, .. } => Self::eval_value_for_type(r#type)
                .map(|produced| self.with_produced(node_id, produced))
                .map_err(|error| vec![error]),
            crate::model::node::ENode::TypeCast {
                r#type,
                input_anchor,
                ..
            } => r#type
                // No target is a half-built node: a graph error, not a `none`.
                .ok_or_else(|| vec!["type cast has no declared type".to_string()])
                .and_then(|r#type| {
                    input_anchor_ids_to_values
                        .get(&input_anchor)
                        .ok_or_else(|| {
                            vec!["no value found for input anchor for type cast".to_string()]
                        })
                        .map(|value| {
                            self.with_produced(
                                node_id,
                                Self::eval_value_for_type_cast(value.clone(), r#type),
                            )
                        })
                }),
            crate::model::node::ENode::Input { name, .. } => user_input_values
                .get(node_id)
                .cloned()
                .map(|value| self.with_value(node_id, value))
                .ok_or_else(|| vec![format!("no value for input provided: {}", name)]),
            crate::model::node::ENode::Match {
                patterns,
                input_anchor,
                ..
            } => input_anchor_ids_to_values
                .get(&input_anchor)
                .cloned()
                .ok_or_else(|| vec!["no value found for input anchor for match".to_string()])
                .and_then(|input_value| {
                    Self::eval_pattern_match(patterns, graph, input_value)
                        .map_err(|error| vec![error])
                })
                .and_then(
                    |matching_pattern_id| match graph.nodes.get(&matching_pattern_id) {
                        Some(crate::model::node::ENode::Pattern { output_node_id, .. }) => {
                            match self.node_ids_to_values.get(output_node_id) {
                                Some(output_value) => {
                                    Ok(self.with_value(node_id, output_value.clone()))
                                }
                                None => match graph.nodes.get(output_node_id).cloned() {
                                    Some(output_node) => self.eval_next_step(
                                        graph,
                                        user_input_values,
                                        (output_node_id.clone(), output_node),
                                        function_declarations,
                                    ),
                                    None => Err(vec![format!("node {} not found", output_node_id)]),
                                },
                            }
                        }
                        Some(_) => Err(vec![format!(
                            "matched node {} is not a pattern",
                            matching_pattern_id
                        )]),
                        None => Err(vec![format!("node {} not found", matching_pattern_id)]),
                    },
                ),
            // A Pattern produces no value; the Match evaluates the branch's Output directly.
            crate::model::node::ENode::Pattern { .. } => {
                Err(vec!["a pattern produces no value".to_string()])
            }
            // Hand through the value at the owning Match's input (only reached once it selected
            // this branch).
            crate::model::node::ENode::BranchInput { pattern, .. } => {
                let parent_match = match graph.nodes.get(&pattern) {
                    Some(crate::model::node::ENode::Pattern { parent_match, .. }) => {
                        parent_match.clone()
                    }
                    Some(_) => {
                        return Err(vec![format!("node {} is not a pattern", pattern)]);
                    }
                    None => return Err(vec![format!("pattern {} not found", pattern)]),
                };
                match graph.nodes.get(&parent_match) {
                    Some(crate::model::node::ENode::Match { input_anchor, .. }) => graph
                        .source_node_for_input(input_anchor)
                        .and_then(|source_node_id| {
                            self.node_ids_to_values.get(&source_node_id).cloned()
                        })
                        .map(|value| self.with_value(node_id, value))
                        .ok_or_else(|| {
                            vec![format!(
                                "no value at parent match input anchor for branch input {}",
                                node_id
                            )]
                        }),
                    Some(_) => Err(vec![format!(
                        "parent match {} of pattern {} is not a match node",
                        parent_match, pattern
                    )]),
                    None => Err(vec![format!("parent match {} not found", parent_match)]),
                }
            }
            // Hand through whatever the enclosing graph put on the input.
            crate::model::node::ENode::Tunnel { input_anchor, .. } => graph
                .source_node_for_input(&input_anchor)
                .and_then(|source_node_id| self.node_ids_to_values.get(&source_node_id).cloned())
                .map(|value| self.with_value(node_id, value))
                .ok_or_else(|| vec![format!("nothing arrives at tunnel {}", node_id)]),
        }
    }

    /// The first arm, in `patterns` (= drawing) order, whose declared type admits the value.
    fn eval_pattern_match(
        patterns: Vec<crate::model::node::Id>,
        graph: &crate::model::expr_graph::ExprGraph,
        input_value: EValue,
    ) -> Result<crate::model::node::Id, String> {
        patterns
            .into_iter()
            .find(|pattern_id| match graph.nodes.get(pattern_id) {
                // An arm that declares nothing matches nothing.
                Some(crate::model::node::ENode::Pattern {
                    r#type: Some(r#type),
                    ..
                }) => Self::value_matches_type(&input_value, r#type),
                _ => false,
            })
            // Unreachable for a linted graph (E7, E8); kept as a net against checker bugs.
            .ok_or_else(|| format!("no pattern matched value {}", input_value))
    }

    fn value_matches_type(
        input_value: &EValue,
        pattern_type: &crate::model::r#type::EType,
    ) -> bool {
        match (pattern_type, input_value) {
            (crate::model::r#type::EType::Bool { value }, EValue::Bool(b)) => value
                .as_ref()
                .is_none_or(|v| v.parse::<bool>().ok() == Some(*b)),
            (crate::model::r#type::EType::Int { value }, EValue::Int(i)) => value
                .as_ref()
                .is_none_or(|v| v.parse::<i32>().ok() == Some(*i)),
            (crate::model::r#type::EType::String { value }, EValue::String(s)) => {
                value.as_ref().is_none_or(|v| v == s)
            }
            (crate::model::r#type::EType::Char { value }, EValue::Char(c)) => value
                .as_ref()
                .is_none_or(|v| v.parse::<char>().ok() == Some(*c)),
            (crate::model::r#type::EType::None { .. }, EValue::None) => true,
            _ => false,
        }
    }

    fn eval_value_for_type(r#type: crate::model::r#type::EType) -> Result<Produced, String> {
        match r#type {
            crate::model::r#type::EType::Bool { value } => value
                .ok_or("bool type did not have a specific value!".to_string())
                .and_then(|v| {
                    v.parse::<bool>()
                        .map(|v| EValue::Bool(v).into())
                        .map_err(|_| format!("could not parse \"{}\" as Bool", v))
                }),
            crate::model::r#type::EType::Int { value } => value
                .ok_or("int type did not have a specific value!".to_string())
                .and_then(|v| {
                    v.parse::<i32>()
                        .map(|v| EValue::Int(v).into())
                        .map_err(|_| format!("could not parse \"{}\" as Integer", v))
                }),
            crate::model::r#type::EType::String { value } => value
                .map(|v| EValue::String(v).into())
                .ok_or("string type did not have a specific value!".to_string()),
            crate::model::r#type::EType::Char { value } => value
                .ok_or("char type did not have a specific value!".to_string())
                .and_then(|v| {
                    v.parse::<char>()
                        .map(|v| EValue::Char(v).into())
                        .map_err(|_| format!("could not parse \"{}\" as Char", v))
                }),
            // `none`'s value is its type.
            crate::model::r#type::EType::None {} => Ok(EValue::None.into()),
        }
    }

    /// Value equality as `=` and `!=` see it: total, different kinds are unequal.
    fn values_equal(a: &EValue, b: &EValue) -> bool {
        match (a, b) {
            (EValue::Bool(a), EValue::Bool(b)) => a == b,
            (EValue::Int(a), EValue::Int(b)) => a == b,
            (EValue::String(a), EValue::String(b)) => a == b,
            (EValue::Char(a), EValue::Char(b)) => a == b,
            (EValue::None, EValue::None) => true,
            _ => false,
        }
    }

    /// The text a `Char | String` argument stands for, `None` for any other kind.
    fn text_of(value: &EValue) -> Option<String> {
        match value {
            EValue::String(s) => Some(s.clone()),
            EValue::Char(c) => Some(c.to_string()),
            _ => None,
        }
    }

    fn eval_value_for_function_call(
        function_declaration: &crate::model::function_declaration::FunctionDeclaration,
        arguments: Vec<EValue>,
    ) -> Result<Produced, String> {
        match (function_declaration.name.as_str(), arguments.as_slice()) {
            // Arithmetic. Integer overflow wraps.
            ("+", [EValue::Int(a), EValue::Int(b)]) => Ok(EValue::Int(a.wrapping_add(*b)).into()),
            ("-", [EValue::Int(a), EValue::Int(b)]) => Ok(EValue::Int(a.wrapping_sub(*b)).into()),
            ("*", [EValue::Int(a), EValue::Int(b)]) => Ok(EValue::Int(a.wrapping_mul(*b)).into()),
            ("/", [EValue::Int(a), EValue::Int(b)]) => Ok(if *b == 0 {
                Produced::none_because("division by zero".to_string())
            } else {
                EValue::Int(a.wrapping_div(*b)).into()
            }),
            ("mod", [EValue::Int(a), EValue::Int(b)]) => Ok(if *b == 0 {
                Produced::none_because("division by zero".to_string())
            } else {
                EValue::Int(a.wrapping_rem(*b)).into()
            }),
            ("neg", [EValue::Int(a)]) => Ok(EValue::Int(a.wrapping_neg()).into()),
            // Comparison
            ("=", [a, b]) => Ok(EValue::Bool(Self::values_equal(a, b)).into()),
            ("!=", [a, b]) => Ok(EValue::Bool(!Self::values_equal(a, b)).into()),
            ("<", [EValue::Int(a), EValue::Int(b)]) => Ok(EValue::Bool(a < b).into()),
            (">", [EValue::Int(a), EValue::Int(b)]) => Ok(EValue::Bool(a > b).into()),
            ("<=", [EValue::Int(a), EValue::Int(b)]) => Ok(EValue::Bool(a <= b).into()),
            (">=", [EValue::Int(a), EValue::Int(b)]) => Ok(EValue::Bool(a >= b).into()),
            // Logic. Both operands are already evaluated, so no short-circuit.
            ("&&", [EValue::Bool(a), EValue::Bool(b)]) => Ok(EValue::Bool(*a && *b).into()),
            ("||", [EValue::Bool(a), EValue::Bool(b)]) => Ok(EValue::Bool(*a || *b).into()),
            ("!", [EValue::Bool(a)]) => Ok(EValue::Bool(!a).into()),
            // String. Indices count characters, not bytes.
            ("len", [EValue::String(s)]) => Ok(EValue::Int(s.chars().count() as i32).into()),
            ("charAt", [EValue::String(s), EValue::Int(i)]) => {
                match usize::try_from(*i).ok().and_then(|i| s.chars().nth(i)) {
                    Some(c) => Ok(EValue::Char(c).into()),
                    None => Ok(Produced::none_because(format!(
                        "charAt: index {} out of bounds for string of length {}",
                        i,
                        s.chars().count()
                    ))),
                }
            }
            ("concat", [left, right]) => match (Self::text_of(left), Self::text_of(right)) {
                (Some(left), Some(right)) => Ok(EValue::String(left + &right).into()),
                // Unreachable for a linted graph (E8); a net against checker bugs.
                _ => Err(Self::argument_error(function_declaration, &arguments)),
            },
            ("substr", [EValue::String(s), EValue::Int(begin), EValue::Int(length)]) => {
                let chars = s.chars().collect::<Vec<char>>();
                // Out of range is `none`, not a clamped substring.
                let range = usize::try_from(*begin).ok().and_then(|start| {
                    let end = start.checked_add(usize::try_from(*length).ok()?)?;
                    (end <= chars.len()).then_some(start..end)
                });
                match range {
                    Some(range) => Ok(EValue::String(chars[range].iter().collect()).into()),
                    None => Ok(Produced::none_because(format!(
                        "substr: {}..{} out of bounds for string of length {}",
                        begin,
                        begin.saturating_add(*length),
                        chars.len()
                    ))),
                }
            }
            // Math
            ("min", [EValue::Int(a), EValue::Int(b)]) => Ok(EValue::Int(*a.min(b)).into()),
            ("max", [EValue::Int(a), EValue::Int(b)]) => Ok(EValue::Int(*a.max(b)).into()),
            ("abs", [EValue::Int(a)]) => Ok(EValue::Int(a.wrapping_abs()).into()),
            // Unreachable for a linted graph (E5, E8): a bug, so an error rather than `none`.
            _ => Err(Self::argument_error(function_declaration, &arguments)),
        }
    }

    fn argument_error(
        function_declaration: &crate::model::function_declaration::FunctionDeclaration,
        arguments: &[EValue],
    ) -> String {
        format!(
            "function {} cannot be applied to ({})",
            function_declaration.name,
            arguments
                .iter()
                .map(EValue::type_name)
                .collect::<Vec<_>>()
                .join(", ")
        )
    }

    /// Cast one value; must agree with `infer::cast_kind`. `none` passes through first, then the
    /// base-type table, then for a literal target a comparison via `value_matches_type`.
    fn eval_value_for_type_cast(
        input_value: EValue,
        target_type: crate::model::r#type::EType,
    ) -> Produced {
        if matches!(input_value, EValue::None) {
            return EValue::None.into();
        }
        let produced = Self::cast_to_base_type(input_value, &target_type);
        if crate::layout::value_of_etype(&target_type).is_none() {
            return produced;
        }
        // A failed conversion keeps its own reason.
        if matches!(produced.value, EValue::None) {
            return produced;
        }
        if Self::value_matches_type(&produced.value, &target_type) {
            produced
        } else {
            Produced::none_because(format!(
                "cast produced {} which is not {}",
                produced.value, target_type
            ))
        }
    }

    /// The casting table on the target's base type. A Char casts to the digit it spells, not its
    /// code point, and Bool is only `0`/`1` (never "non-zero").
    fn cast_to_base_type(
        input_value: EValue,
        target_type: &crate::model::r#type::EType,
    ) -> Produced {
        match target_type {
            crate::model::r#type::EType::Bool { .. } => match input_value {
                EValue::Bool(b) => EValue::Bool(b).into(),
                EValue::Int(0) => EValue::Bool(false).into(),
                EValue::Int(1) => EValue::Bool(true).into(),
                EValue::Int(i) => {
                    Produced::none_because(format!("cannot cast Integer {} to Bool", i))
                }
                EValue::Char('0') => EValue::Bool(false).into(),
                EValue::Char('1') => EValue::Bool(true).into(),
                EValue::Char(c) => {
                    Produced::none_because(format!("cannot cast Char '{}' to Bool", c))
                }
                // Case-insensitive for the words only.
                EValue::String(s) => match s.as_str() {
                    "0" => EValue::Bool(false).into(),
                    "1" => EValue::Bool(true).into(),
                    other if other.eq_ignore_ascii_case("false") => EValue::Bool(false).into(),
                    other if other.eq_ignore_ascii_case("true") => EValue::Bool(true).into(),
                    other => {
                        Produced::none_because(format!("cannot cast String \"{}\" to Bool", other))
                    }
                },
                EValue::None => unreachable!("`none` is forwarded before the table is consulted"),
            },
            crate::model::r#type::EType::Int { .. } => match input_value {
                EValue::Bool(b) => EValue::Int(if b { 1 } else { 0 }).into(),
                EValue::Int(i) => EValue::Int(i).into(),
                EValue::Char(c) if c.is_ascii_digit() => {
                    EValue::Int(i32::from(c as u8 - b'0')).into()
                }
                EValue::Char(c) => {
                    Produced::none_because(format!("cannot cast Char '{}' to Integer", c))
                }
                EValue::String(s) => Self::parse_cast_integer(&s)
                    .map(|i| EValue::Int(i).into())
                    .unwrap_or_else(|| {
                        Produced::none_because(format!("cannot cast String \"{}\" to Integer", s))
                    }),
                EValue::None => unreachable!("`none` is forwarded before the table is consulted"),
            },
            crate::model::r#type::EType::Char { .. } => match input_value {
                EValue::Bool(b) => EValue::Char(if b { '1' } else { '0' }).into(),
                EValue::Int(i) if (0..=9).contains(&i) => {
                    EValue::Char(char::from(b'0' + i as u8)).into()
                }
                EValue::Int(i) => {
                    Produced::none_because(format!("cannot cast Integer {} to Char", i))
                }
                EValue::Char(c) => EValue::Char(c).into(),
                EValue::String(s) => s
                    .parse::<char>()
                    .map(|c| EValue::Char(c).into())
                    .unwrap_or_else(|_| {
                        Produced::none_because(format!("cannot cast String \"{}\" to Char", s))
                    }),
                EValue::None => unreachable!("`none` is forwarded before the table is consulted"),
            },
            crate::model::r#type::EType::String { .. } => EValue::String(match input_value {
                EValue::Bool(b) => b.to_string(),
                EValue::Int(i) => i.to_string(),
                EValue::String(s) => s,
                EValue::Char(c) => c.to_string(),
                EValue::None => unreachable!("`none` is forwarded before the table is consulted"),
            })
            .into(),
            crate::model::r#type::EType::None {} => {
                unreachable!("a cast to `none` is refused at the prompt")
            }
        }
    }

    /// Decimal integer text as a cast reads it: optional sign, digits, no leading zeros, so that
    /// `Integer → String → Integer` is the identity.
    fn parse_cast_integer(text: &str) -> Option<i32> {
        let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        if digits.len() > 1 && digits.starts_with('0') {
            return None;
        }
        text.parse::<i32>().ok()
    }

    /// True once the Output node carries a value.
    pub fn is_evaluated(&self, graph: &crate::model::expr_graph::ExprGraph) -> bool {
        self.node_ids_to_values.contains_key(&graph.output_node_id)
    }

    /// Every node that has produced a value, with the literal type that value is.
    pub fn known(&self) -> crate::infer::Known {
        crate::infer::Known::of(literal_types(&self.node_ids_to_values))
    }
}

/// Values as their literal types; shared by both channels into `infer::Known`.
pub fn literal_types(
    values: &std::collections::HashMap<crate::model::node::Id, EValue>,
) -> impl Iterator<Item = (crate::model::node::Id, crate::infer::EType)> + '_ {
    values
        .iter()
        .map(|(node_id, value)| (node_id.clone(), value.literal_type()))
}

impl std::fmt::Display for EValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EValue::Bool(value) => write!(f, "{}", value),
            EValue::Int(value) => write!(f, "{}", value),
            // Quoted like their literal types, so a String "3" never reads as the Integer 3.
            EValue::String(value) => write!(f, "\"{}\"", value),
            EValue::Char(value) => write!(f, "'{}'", value),
            EValue::None => write!(f, "none"),
        }
    }
}

impl EValue {
    /// Parse a user-typed string into a value of the declared type. The INSERT prompt uses it
    /// too, so what the prompt accepts cannot fail later.
    pub fn parse(target: &crate::model::r#type::EType, raw: &str) -> Result<EValue, String> {
        match target {
            crate::model::r#type::EType::Bool { .. } => raw
                .parse::<bool>()
                .map(EValue::Bool)
                .map_err(|_| format!("could not parse \"{}\" as Bool", raw)),
            crate::model::r#type::EType::Int { .. } => raw
                .parse::<i32>()
                .map(EValue::Int)
                .map_err(|_| format!("could not parse \"{}\" as Integer", raw)),
            crate::model::r#type::EType::String { .. } => Ok(EValue::String(raw.to_string())),
            crate::model::r#type::EType::Char { .. } => raw
                .parse::<char>()
                .map(EValue::Char)
                .map_err(|_| format!("could not parse \"{}\" as Char", raw)),
            // A `none` Input has exactly one possible value; the typed text is dropped.
            crate::model::r#type::EType::None { .. } => Ok(EValue::None),
        }
    }

    /// The type this value is: its kind, pinned to its own spelling (`none` pins nothing).
    pub fn literal_type(&self) -> crate::infer::EType {
        match self {
            EValue::Bool(value) => crate::infer::EType::Bool(Some(value.to_string())),
            EValue::Int(value) => crate::infer::EType::Int(Some(value.to_string())),
            EValue::String(value) => crate::infer::EType::String(Some(value.clone())),
            EValue::Char(value) => crate::infer::EType::Char(Some(value.to_string())),
            EValue::None => crate::infer::EType::None,
        }
    }

    fn type_name(&self) -> &'static str {
        match self {
            EValue::Bool(_) => "Bool",
            EValue::Int(_) => "Integer",
            EValue::String(_) => "String",
            EValue::Char(_) => "Char",
            EValue::None => "None",
        }
    }
}
