//! The programs of the thesis figures, built in code and offered by the
//! Examples button.
//!
//! Not persistence: nothing here is read from anywhere or written anywhere. It
//! is a catalogue of examples, so that the screenshots of a figure can be taken
//! again without building its program again by hand (todo §20, §23).
//!
//! **Every example is built through the editor's own entry points** — the
//! caret is put on a cell and `insert_node_kind`, `set_node_type`,
//! `set_input_name`, `apply_room_insert` and `connect_anchors` do the rest,
//! exactly as they do for a key press. No position is ever written. The layout
//! of an example has to be the one the editor itself arrives at, or a
//! screenshot of it would show a picture no user of the prototype ever gets.
//!
//! And no address is written either, only *where relative to what*: "one cell
//! behind the output it reads, in that output's column". Every address is read
//! off the layout as it stands at that step, the way a user reads it off the
//! screen, so a node that grows or a settle that moves things does not leave
//! the rest of the example aiming at cells that are no longer there.

use bevy::prelude::*;

/// One row of the Examples list.
///
/// The thesis is searched by figure, not by program, so there is one entry per
/// figure, and figures that share a program share its `build`.
pub(crate) struct Example {
    /// The figure's LaTeX label, e.g. `fig:eval-before`. The stable key: a
    /// figure keeps its label when the chapters around it change, and its
    /// number does not.
    pub(crate) label: &'static str,
    /// The figure's number as it was when the entry was written. Shown, never
    /// relied on — it drifts whenever a figure is added before this one.
    pub(crate) number: &'static str,
    /// The figure's short caption, as the list of figures prints it.
    pub(crate) title: &'static str,
    /// Builds the program onto a graph that has just been started over, the
    /// same fresh graph a New leaves behind, by walking the caret the way a
    /// user would. `Err` names the step the editor refused.
    pub(crate) build: fn(&mut crate::GraphState, &mut crate::PickState) -> Result<(), String>,
}

/// Every example, in the order of the thesis.
///
/// Numbers as of the `.tex` sources on 2026-11-17. Chapter 3 and 4 take the
/// finished demo program as well: 3.21 asks for the hotel bill of Chapter 5
/// with its nested Match by name, and a program built for those figures alone
/// would be one built for the demonstration rather than for the program.
pub(crate) const CATALOGUE: &[Example] = &[
    Example {
        label: "fig:caret-modes",
        number: "3.17",
        title: "The caret in its two modes",
        build: demo_finished,
    },
    Example {
        label: "fig:projection-default",
        number: "3.18",
        title: "An expression in the default projection",
        build: demo_finished,
    },
    Example {
        label: "fig:camera-query",
        number: "3.19",
        title: "One expression in explore mode",
        build: demo_finished,
    },
    Example {
        label: "fig:crossing-depth-cue",
        number: "3.20",
        title: "A crossing with the depth cue",
        build: demo_finished,
    },
    Example {
        label: "fig:contextual-clipping",
        number: "3.21",
        title: "Contextual clipping around the caret",
        build: demo_finished,
    },
    Example {
        label: "fig:implementation-depthcue",
        number: "4.4",
        title: "The same view without and with the depth cue",
        build: demo_finished,
    },
    Example {
        label: "fig:demo-program",
        number: "5.1",
        title: "The expression this chapter starts from",
        build: demo_start,
    },
    Example {
        label: "fig:demo-clipping",
        number: "5.3",
        title: "Contextual clipping, from inside a branch",
        build: demo_start,
    },
    Example {
        label: "fig:demo-walk",
        number: "5.4",
        title: "From the reported error to its cause",
        build: demo_start,
    },
    Example {
        label: "fig:demo-fix-pattern",
        number: "5.5a",
        title: "The first edit: a pattern for the sad path",
        build: demo_start,
    },
    Example {
        label: "fig:demo-fix-constant",
        number: "5.6a",
        title: "The second edit: the value the sad path answers",
        build: demo_after_pattern,
    },
    Example {
        label: "fig:demo-fix-edge",
        number: "5.7a",
        title: "The third edit: the edge to the branch's output",
        build: demo_after_constant,
    },
    Example {
        label: "fig:demo-steps",
        number: "5.8",
        title: "Evaluating is visibly narrowing",
        build: demo_finished,
    },
    Example {
        label: "fig:demo-runs",
        number: "5.9",
        title: "The two runs, finished",
        build: demo_finished,
    },
];

// ── The demo program of Chapter 5 ───────────────────────────
//
// Built after the construction notes at the head of `05-demo.tex`, whose names
// (`n1`, `b1`, `t3`, …) the variables below keep. Four states, each the one
// before it plus one edit, so none of them can drift from another and the
// notes are translated into code exactly once:
//
//   H0  START, 22 nodes — the outer Match has no `None` arm and is a type error
//   H1  + the `None` pattern, which brings its BranchInput and Output — 24
//   H2  + the Constant "not a number", not wired yet — 25
//   H3  + the edge from it to the branch's Output — 25, FINISHED

/// What the three edits of Chapter 5 need to find again in H0.
struct DemoStart {
    /// The outer Match's one Pattern, `Integer`. The `None` arm goes below it.
    outer_integer_arm: crate::model::node::Id,
}

/// H0. Columns of the root scope: the three Inputs on the entry row; the cast
/// and the outer Match behind `nights`.
///
/// Columns of the outer `Integer` branch: `b1`, `guests` (`t2`), the
/// Constant 3, `isPremium` (`t1`). The tax `nights * guests * 3` runs down the
/// first two columns, the nested Match stands behind `t1` in the fourth with
/// `nights * rate` behind it, and the `+` joining both comes behind the deeper
/// of the two. Each inner branch holds only its rate, so the nested Match
/// answers `70 | 50`.
fn build_demo_start(s: &mut Session) -> Result<DemoStart, String> {
    let root: Vec<crate::model::node::Id> = vec![];

    // The entry row. Opening a column at x = 0 moves every Input standing
    // there one to the right, so they are built last to first and each lands
    // at x = 0 in front of the ones before it.
    //
    // `guests` stands left of `isPremium`, in the order their Tunnels take in
    // the branch (`t2` before `t1`), so the two edges into it do not cross.
    let n2 = s.input(&root, "isPremium", crate::TypeChoice::Bool)?;
    s.open_column("column for guests", &root, 0)?;
    let n3 = s.input(&root, "guests", crate::TypeChoice::Int)?;
    s.open_column("column for nights", &root, 0)?;
    let n1 = s.input(&root, "nights", crate::TypeChoice::String)?;

    let at = s.behind("n4", &root, &[&n1])?;
    let n4 = s.cast(&root, at, crate::TypeChoice::Int)?;
    s.wire("nights -> cast", &n1, &n4, 0)?;

    let at = s.behind("n5", &root, &[&n4])?;
    let (n5, p_integer) = s.match_(&root, at)?;
    s.ty("n5 pattern Integer", &p_integer, crate::TypeChoice::Int, None)?;
    s.wire("cast -> outer match", &n4, &n5, 0)?;
    let s0 = s.output_of("root output", &root)?;
    s.wire("outer match -> output", &n5, &s0, 0)?;

    // ── The outer `Integer` branch ──
    let outer = vec![p_integer.clone()];
    let b1 = s.branch_input("b1", &outer)?;
    for column in ["t2", "c3", "t1"] {
        s.open_column(&format!("column for {column}"), &outer, 0)?;
    }
    let t2 = s.tunnel(&outer, 1, crate::TypeChoice::Int)?;
    s.wire("guests -> t2", &n3, &t2, 0)?;
    let c3 = s.constant(&outer, IVec3::new(2, 0, 1), crate::TypeChoice::Int, "3")?;
    let t1 = s.tunnel(&outer, 3, crate::TypeChoice::Bool)?;
    s.wire("isPremium -> t1", &n2, &t1, 0)?;

    let at = s.behind("f3", &outer, &[&b1, &t2])?;
    let f3 = s.call(&outer, at, "*")?;
    s.wire("b1 -> f3", &b1, &f3, 0)?;
    s.wire("t2 -> f3", &t2, &f3, 1)?;
    let at = s.behind("f4", &outer, &[&f3, &c3])?;
    let f4 = s.call(&outer, at, "*")?;
    s.wire("f3 -> f4", &f3, &f4, 0)?;
    s.wire("c3 -> f4", &c3, &f4, 1)?;

    // ── The nested Match on isPremium ──
    let at = s.behind("n6", &outer, &[&t1])?;
    let (n6, p_true) = s.match_(&outer, at)?;
    s.ty("n6 pattern true", &p_true, crate::TypeChoice::Bool, Some("true"))?;
    s.wire("t1 -> n6", &t1, &n6, 0)?;
    let p_false = s.pattern_below(&outer, &p_true)?;
    s.ty("n6 pattern false", &p_false, crate::TypeChoice::Bool, Some("false"))?;
    for (arm, rate) in [(&p_true, "70"), (&p_false, "50")] {
        build_rate_branch(s, &outer, arm, rate)?;
    }
    // `b1` stands left of `n6`, so `nights` takes the first input.
    let at = s.behind("f1", &outer, &[&n6, &b1])?;
    let f1 = s.call(&outer, at, "*")?;
    s.wire("b1 -> f1", &b1, &f1, 0)?;
    s.wire("n6 -> f1", &n6, &f1, 1)?;

    let at = s.behind("f5", &outer, &[&f4, &f1])?;
    let f5 = s.call(&outer, at, "+")?;
    // The tax first: `f4` stands left of `f1`, so the two edges do not cross.
    s.wire("f4 -> f5", &f4, &f5, 0)?;
    s.wire("f1 -> f5", &f1, &f5, 1)?;
    let s3 = s.output_of("s3", &outer)?;
    s.wire("f5 -> s3", &f5, &s3, 0)?;

    Ok(DemoStart {
        outer_integer_arm: p_integer,
    })
}

/// One arm of the nested Match: the rate, and nothing else — directly behind
/// the BranchInput, as the `None` arm's Constant is in edit 2. The BranchInput
/// (`b2`, `b3`) reads nothing — the half of the mandatory-BranchInput rule the
/// notes want shown.
fn build_rate_branch(
    s: &mut Session,
    outer: &[crate::model::node::Id],
    arm: &crate::model::node::Id,
    rate: &str,
) -> Result<(), String> {
    let branch: Vec<crate::model::node::Id> =
        outer.iter().cloned().chain([arm.clone()]).collect();
    let constant = s.constant(&branch, IVec3::new(0, 0, 1), crate::TypeChoice::Int, rate)?;
    let output = s.output_of("rate branch output", &branch)?;
    s.wire("rate -> rate branch output", &constant, &output, 0)
}

/// Edit 1: the pattern `None` below `Integer`. Brings `b4` and `s4`.
fn edit_pattern(s: &mut Session, start: &DemoStart) -> Result<crate::model::node::Id, String> {
    let root: Vec<crate::model::node::Id> = vec![];
    let p_none = s.pattern_below(&root, &start.outer_integer_arm)?;
    s.ty("pattern None", &p_none, crate::TypeChoice::None, None)?;
    Ok(p_none)
}

/// Edit 2: the Constant `"not a number"` in the new branch, not wired yet.
/// Directly behind the BranchInput, on the branch's one free cell.
fn edit_constant(
    s: &mut Session,
    p_none: &crate::model::node::Id,
) -> Result<crate::model::node::Id, String> {
    let branch = vec![p_none.clone()];
    s.constant(
        &branch,
        IVec3::new(0, 0, 1),
        crate::TypeChoice::String,
        "not a number",
    )
}

/// Edit 3: the edge from that Constant to the branch's Output.
fn edit_edge(
    s: &mut Session,
    p_none: &crate::model::node::Id,
    c4: &crate::model::node::Id,
) -> Result<(), String> {
    let branch = vec![p_none.clone()];
    let s4 = s.output_of("s4", &branch)?;
    s.wire("c4 -> s4", c4, &s4, 0)
}

/// H0, START.
fn demo_start(state: &mut crate::GraphState, pick: &mut crate::PickState) -> Result<(), String> {
    let mut s = Session { state, pick };
    build_demo_start(&mut s).map(|_| ())
}

/// H1, after edit 1.
fn demo_after_pattern(
    state: &mut crate::GraphState,
    pick: &mut crate::PickState,
) -> Result<(), String> {
    let mut s = Session { state, pick };
    let start = build_demo_start(&mut s)?;
    edit_pattern(&mut s, &start).map(|_| ())
}

/// H2, after edit 2.
fn demo_after_constant(
    state: &mut crate::GraphState,
    pick: &mut crate::PickState,
) -> Result<(), String> {
    let mut s = Session { state, pick };
    let start = build_demo_start(&mut s)?;
    let p_none = edit_pattern(&mut s, &start)?;
    edit_constant(&mut s, &p_none).map(|_| ())
}

/// H3, FINISHED.
fn demo_finished(state: &mut crate::GraphState, pick: &mut crate::PickState) -> Result<(), String> {
    let mut s = Session { state, pick };
    let start = build_demo_start(&mut s)?;
    let p_none = edit_pattern(&mut s, &start)?;
    let c4 = edit_constant(&mut s, &p_none)?;
    edit_edge(&mut s, &p_none, &c4)
}

// ── The session: a user at the keyboard, in code ────────────

/// The editor and its caret, driven one step at a time.
///
/// Every method is one thing a user does — put the caret somewhere and press
/// something — and answers `Err` naming the step where the editor said no.
/// Scopes are owner paths as `scope_at` gives them: empty for the program's
/// own scope, one Pattern id per level of branch below it.
struct Session<'a> {
    state: &'a mut crate::GraphState,
    pick: &'a mut crate::PickState,
}

impl Session<'_> {
    // ── Looking ──

    fn node(&self, id: &crate::model::node::Id) -> Result<crate::model::node::ENode, String> {
        self.state
            .root_graph()
            .find_node_graph(id)
            .and_then(|graph| graph.graph.nodes.get(id))
            .cloned()
            .ok_or_else(|| format!("node {id} is gone"))
    }

    fn output_anchor(
        &self,
        id: &crate::model::node::Id,
    ) -> Result<crate::model::anchor::Id, String> {
        self.node(id)?
            .anchors()
            .into_iter()
            .find(|(_, anchor)| matches!(anchor, crate::model::anchor::EAnchor::Output))
            .map(|(anchor, _)| anchor)
            .ok_or_else(|| format!("node {id} has no output anchor"))
    }

    fn input_anchor(
        &self,
        id: &crate::model::node::Id,
        index: usize,
    ) -> Result<crate::model::anchor::Id, String> {
        self.node(id)?
            .input_anchors()
            .into_iter()
            .find(|(_, anchor)| anchor.order_num == index)
            .map(|(anchor, _)| anchor)
            .ok_or_else(|| format!("node {id} has no input {index}"))
    }

    fn scope_graph(&self, scope: &[crate::model::node::Id]) -> &crate::layout::LayoutGraph {
        self.state.root_graph().resolve_context(scope)
    }

    fn ids_in(
        &self,
        scope: &[crate::model::node::Id],
    ) -> std::collections::BTreeSet<crate::model::node::Id> {
        self.scope_graph(scope).graph.nodes.keys().cloned().collect()
    }

    /// The scope's own Output.
    fn output_of(
        &self,
        what: &str,
        scope: &[crate::model::node::Id],
    ) -> Result<crate::model::node::Id, String> {
        self.scope_graph(scope)
            .output_id()
            .ok_or_else(|| format!("{what}: the scope has no Output"))
    }

    /// The branch's own BranchInput.
    fn branch_input(
        &self,
        what: &str,
        branch: &[crate::model::node::Id],
    ) -> Result<crate::model::node::Id, String> {
        self.scope_graph(branch)
            .graph
            .nodes
            .iter()
            .find(|(_, node)| matches!(node, crate::model::node::ENode::BranchInput { .. }))
            .map(|(id, _)| id.clone())
            .ok_or_else(|| format!("{what}: the branch has no BranchInput"))
    }

    /// Where a node reading `producers` goes: in the column of the first of
    /// them, one cell behind the deepest of their outputs. All of them have to
    /// stand in `scope`.
    ///
    /// Behind and not merely after: an edge runs forward in Z or the editor
    /// refuses it (`LayoutGraph::edge_runs_forward`).
    fn behind(
        &self,
        what: &str,
        scope: &[crate::model::node::Id],
        producers: &[&crate::model::node::Id],
    ) -> Result<IVec3, String> {
        let root = self.state.root_graph();
        let offset = root.scope_offset(scope);
        let mut cells = Vec::new();
        for producer in producers {
            let anchor = self.output_anchor(producer)?;
            let cell = root
                .anchor_cell(&anchor)
                .ok_or_else(|| format!("{what}: the output of {producer} has no cell"))?;
            cells.push(cell - offset);
        }
        let column = cells
            .first()
            .ok_or_else(|| format!("{what}: nothing to stand behind"))?
            .x;
        let depth = cells.iter().map(|cell| cell.z).max().unwrap_or(0) + 1;
        Ok(IVec3::new(column, 0, depth))
    }

    // ── Moving ──

    /// Put the caret on `local` in `scope`, and make sure that is what it
    /// addresses: a cell of a deeper scope, or of none, would have every key
    /// after it act somewhere else.
    fn caret(
        &mut self,
        what: &str,
        scope: &[crate::model::node::Id],
        local: IVec3,
    ) -> Result<(), String> {
        let root = self.state.root_graph();
        let global = root.scope_offset(scope) + local;
        match root.scope_at(global) {
            Some((path, at)) if path.as_slice() == scope && at == local => {
                self.pick.selected_pos = global;
                Ok(())
            }
            _ => Err(format!(
                "{what}: {local} is not a cell of the scope it was meant for"
            )),
        }
    }

    // ── Making room ──

    /// A column at `x`: what stands there and to the right of it steps right.
    fn open_column(
        &mut self,
        what: &str,
        scope: &[crate::model::node::Id],
        x: i32,
    ) -> Result<(), String> {
        self.caret(what, scope, IVec3::new(x, 0, 0))?;
        crate::apply_room_insert(
            self.state,
            self.pick,
            |graph, at| graph.plus_empty_slab(crate::layout::Axis::X, at.local.x),
            IVec3::X,
        )
        .then_some(())
        .ok_or_else(|| format!("{what}: no column could be opened"))
    }

    /// A cell at `local`, opened in depth: what stands there and behind it in
    /// the same lane steps back, and the Output with it.
    fn open_cell(
        &mut self,
        what: &str,
        scope: &[crate::model::node::Id],
        local: IVec3,
    ) -> Result<(), String> {
        self.caret(what, scope, local)?;
        crate::apply_room_insert(
            self.state,
            self.pick,
            |graph, at| graph.plus_empty_cell(at.local),
            IVec3::Z,
        )
        .then_some(())
        .ok_or_else(|| format!("{what}: no cell could be opened at {local}"))
    }

    /// Make `local` a cell a node can be built on, opening it in depth where
    /// it is taken — by a node, a Match's arms, or the Output's row.
    fn make_room(
        &mut self,
        what: &str,
        scope: &[crate::model::node::Id],
        local: IVec3,
    ) -> Result<(), String> {
        let graph = self.scope_graph(scope);
        let taken = graph.output_z().is_some_and(|z| local.z >= z)
            || graph.node_at(local).is_some()
            || graph.match_containing(local).is_some();
        if taken {
            self.open_cell(what, scope, local)?;
        }
        Ok(())
    }

    // ── Building ──

    /// Build `kind` on `local` and answer the ids that came into `scope` with
    /// it: one, or for a Match its Pattern as well.
    fn create(
        &mut self,
        what: &str,
        scope: &[crate::model::node::Id],
        local: IVec3,
        kind: crate::AddKind,
    ) -> Result<Vec<crate::model::node::Id>, String> {
        self.caret(what, scope, local)?;
        let before = self.ids_in(scope);
        crate::insert_node_kind(self.state, self.pick, &kind)
            .ok_or_else(|| format!("{what}: nothing may be built at {local}"))?;
        Ok(self.ids_in(scope).difference(&before).cloned().collect())
    }

    /// The one new id that is of the kind asked for.
    fn the_one(
        &self,
        what: &str,
        created: &[crate::model::node::Id],
        is_kind: fn(&crate::model::node::ENode) -> bool,
    ) -> Result<crate::model::node::Id, String> {
        created
            .iter()
            .find(|id| self.node(id).is_ok_and(|node| is_kind(&node)))
            .cloned()
            .ok_or_else(|| format!("{what}: the node built is not the one asked for"))
    }

    fn input(
        &mut self,
        root: &[crate::model::node::Id],
        name: &str,
        r#type: crate::TypeChoice,
    ) -> Result<crate::model::node::Id, String> {
        let created = self.create(name, root, IVec3::ZERO, crate::AddKind::Input)?;
        let id = self.the_one(name, &created, |node| {
            matches!(node, crate::model::node::ENode::Input { .. })
        })?;
        self.name(name, &id, name)?;
        self.ty(name, &id, r#type, None)?;
        Ok(id)
    }

    /// A Tunnel on the entry row, in `column`, declaring `r#type`.
    fn tunnel(
        &mut self,
        branch: &[crate::model::node::Id],
        column: i32,
        r#type: crate::TypeChoice,
    ) -> Result<crate::model::node::Id, String> {
        let what = "tunnel";
        let created = self.create(what, branch, IVec3::new(column, 0, 0), crate::AddKind::Tunnel)?;
        let id = self.the_one(what, &created, |node| {
            matches!(node, crate::model::node::ENode::Tunnel { .. })
        })?;
        self.ty(what, &id, r#type, None)?;
        Ok(id)
    }

    fn constant(
        &mut self,
        scope: &[crate::model::node::Id],
        local: IVec3,
        r#type: crate::TypeChoice,
        literal: &str,
    ) -> Result<crate::model::node::Id, String> {
        let what = format!("constant {literal}");
        self.make_room(&what, scope, local)?;
        let kind = crate::AddKind::Constant(r#type, Some(literal.to_string()));
        let created = self.create(&what, scope, local, kind)?;
        self.the_one(&what, &created, |node| {
            matches!(node, crate::model::node::ENode::Constant { .. })
        })
    }

    fn cast(
        &mut self,
        scope: &[crate::model::node::Id],
        local: IVec3,
        r#type: crate::TypeChoice,
    ) -> Result<crate::model::node::Id, String> {
        let what = "cast";
        self.make_room(what, scope, local)?;
        let created = self.create(what, scope, local, crate::AddKind::TypeCast)?;
        let id = self.the_one(what, &created, |node| {
            matches!(node, crate::model::node::ENode::TypeCast { .. })
        })?;
        self.ty(what, &id, r#type, None)?;
        Ok(id)
    }

    /// A call to the catalogue's function `name`.
    fn call(
        &mut self,
        scope: &[crate::model::node::Id],
        local: IVec3,
        name: &str,
    ) -> Result<crate::model::node::Id, String> {
        let what = format!("call {name}");
        let declaration = self
            .state
            .function_declarations
            .iter()
            .find(|(_, declaration)| declaration.name == name)
            .map(|(id, _)| id.clone())
            .ok_or_else(|| format!("{what}: no such function"))?;
        self.make_room(&what, scope, local)?;
        let created = self.create(&what, scope, local, crate::AddKind::FunctionCall(declaration))?;
        self.the_one(&what, &created, |node| {
            matches!(node, crate::model::node::ENode::FunctionCall { .. })
        })
    }

    /// A Match and its first Pattern, untyped.
    fn match_(
        &mut self,
        scope: &[crate::model::node::Id],
        local: IVec3,
    ) -> Result<(crate::model::node::Id, crate::model::node::Id), String> {
        let what = "match";
        self.make_room(what, scope, local)?;
        let created = self.create(what, scope, local, crate::AddKind::Match)?;
        let id = self.the_one(what, &created, |node| {
            matches!(node, crate::model::node::ENode::Match { .. })
        })?;
        let pattern = self.the_one(what, &created, |node| {
            matches!(node, crate::model::node::ENode::Pattern { .. })
        })?;
        Ok((id, pattern))
    }

    /// A new arm below `pattern`, untyped — built from the Pattern's gap cell,
    /// which is where the editor adds one.
    fn pattern_below(
        &mut self,
        scope: &[crate::model::node::Id],
        pattern: &crate::model::node::Id,
    ) -> Result<crate::model::node::Id, String> {
        let what = "pattern";
        let gap = self
            .scope_graph(scope)
            .layout_nodes
            .get(pattern)
            .map(|layout_node| layout_node.pos)
            .ok_or_else(|| format!("{what}: {pattern} does not stand in this scope"))?;
        let created = self.create(what, scope, gap, crate::AddKind::Pattern)?;
        self.the_one(what, &created, |node| {
            matches!(node, crate::model::node::ENode::Pattern { .. })
        })
    }

    // ── Answering ──

    fn name(&mut self, what: &str, id: &crate::model::node::Id, name: &str) -> Result<(), String> {
        crate::set_input_name(self.state, id, name)
            .then_some(())
            .ok_or_else(|| format!("{what}: the name was not taken"))
    }

    fn ty(
        &mut self,
        what: &str,
        id: &crate::model::node::Id,
        r#type: crate::TypeChoice,
        literal: Option<&str>,
    ) -> Result<(), String> {
        crate::set_node_type(self.state, id, r#type, literal.map(str::to_string))
            .then_some(())
            .ok_or_else(|| format!("{what}: the type was not taken"))
    }

    /// An edge from `producer`'s output to `consumer`'s input `index`.
    fn wire(
        &mut self,
        what: &str,
        producer: &crate::model::node::Id,
        consumer: &crate::model::node::Id,
        index: usize,
    ) -> Result<(), String> {
        let from = self.output_anchor(producer)?;
        let to = self.input_anchor(consumer, index)?;
        crate::connect_anchors(self.state, &from, true, to)
            .then_some(())
            .ok_or_else(|| format!("{what}: the edge was refused"))
    }
}

#[cfg(test)]
mod tests {
    /// Build an example on a fresh graph, the way the Examples list does after
    /// its New.
    fn built(example: &str) -> crate::GraphState {
        let entry = super::CATALOGUE
            .iter()
            .find(|entry| entry.label == example)
            .unwrap();
        let mut state = crate::GraphState::default();
        let mut pick = crate::PickState::default();
        if let Err(step) = (entry.build)(&mut state, &mut pick) {
            panic!("{example} stopped: {step}");
        }
        state
    }

    /// Nodes as the thesis counts them: every node of the language, which
    /// leaves out the Patterns — they are layout, not nodes of the program.
    fn node_count(state: &crate::GraphState) -> usize {
        state
            .root_graph()
            .flattened_graph()
            .nodes
            .values()
            .filter(|node| {
                !matches!(
                    node,
                    crate::model::node::ENode::Pattern { .. } | crate::model::node::ENode::Root {}
                )
            })
            .count()
    }

    fn errors(state: &crate::GraphState) -> Vec<String> {
        crate::lint::check(state.root_graph(), &state.function_declarations)
            .into_iter()
            .filter(|diagnostic| diagnostic.severity == crate::lint::Severity::Error)
            .map(|diagnostic| diagnostic.message)
            .collect()
    }

    /// Run the program to the end on `inputs`, by name, the way `Next` does.
    fn run(state: &crate::GraphState, inputs: &[(&str, crate::eval::EValue)]) -> crate::eval::EValue {
        let graph = state.root_graph().flattened_graph();
        let values: std::collections::HashMap<crate::model::node::Id, crate::eval::EValue> = inputs
            .iter()
            .map(|(name, value)| {
                let id = graph
                    .nodes
                    .iter()
                    .find(|(_, node)| {
                        matches!(node, crate::model::node::ENode::Input { name: n, .. } if n == name)
                    })
                    .map(|(id, _)| id.clone())
                    .unwrap_or_else(|| panic!("no Input named {name}"));
                (id, value.clone())
            })
            .collect();
        let output = graph.nodes.get(&graph.output_node_id).cloned().unwrap();
        let mut current = crate::eval::State::nothing_yet();
        for _ in 0..256 {
            if current.is_evaluated(&graph) {
                break;
            }
            current = current
                .eval_next_step(
                    &graph,
                    &values,
                    (graph.output_node_id.clone(), output.clone()),
                    &state.function_declarations,
                )
                .unwrap_or_else(|errors| panic!("the run failed: {}", errors.join("; ")));
        }
        current
            .node_ids_to_values
            .get(&graph.output_node_id)
            .cloned()
            .expect("the run never reached the Output")
    }

    #[test]
    fn every_example_builds() {
        for entry in super::CATALOGUE {
            built(entry.label);
        }
    }

    #[test]
    fn demo_start_is_the_type_error_of_chapter_5() {
        let state = built("fig:demo-program");
        assert_eq!(node_count(&state), 22);
        assert!(
            !errors(&state).is_empty(),
            "the outer Match is meant not to be exhaustive"
        );
    }

    #[test]
    fn demo_edits_add_what_chapter_5_counts() {
        assert_eq!(node_count(&built("fig:demo-fix-constant")), 24);
        assert_eq!(node_count(&built("fig:demo-fix-edge")), 25);
        assert_eq!(node_count(&built("fig:demo-steps")), 25);
    }

    #[test]
    fn demo_finished_runs_both_ways() {
        let state = built("fig:demo-runs");
        assert_eq!(errors(&state), Vec::<String>::new());
        let premium = |nights: &str| {
            run(
                &state,
                &[
                    ("nights", crate::eval::EValue::String(nights.to_string())),
                    ("isPremium", crate::eval::EValue::Bool(true)),
                    ("guests", crate::eval::EValue::Int(2)),
                ],
            )
        };
        assert!(matches!(premium("3"), crate::eval::EValue::Int(228)));
        assert!(matches!(
            premium("x"),
            crate::eval::EValue::String(text) if text == "not a number"
        ));
    }
}
