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

/// One row of the Examples list: one program, and every figure that shows it.
///
/// Many figures share a program — Chapter 3 to 5 take the finished demo
/// program eight times — so the list is one row per program, not per figure,
/// and the figures follow its name.
pub(crate) struct Example {
    /// What the program is, as the list shows it.
    pub(crate) name: &'static str,
    /// The figures that need this program, in the order of the thesis.
    pub(crate) figures: &'static [Figure],
    /// Builds the program onto a graph that has just been started over, the
    /// same fresh graph a New leaves behind, by walking the caret the way a
    /// user would. `Err` names the step the editor refused.
    pub(crate) build: fn(&mut crate::GraphState, &mut crate::PickState) -> Result<(), String>,
}

/// A figure of the thesis that shows an example.
pub(crate) struct Figure {
    /// The figure's LaTeX label, e.g. `fig:eval-before`. The stable key: a
    /// figure keeps its label when the chapters around it change, and its
    /// number does not. Where one figure shows two programs, both carry it.
    /// Only the tests look a figure up by it so far; the list shows numbers.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) label: &'static str,
    /// The figure's number as it was when the entry was written, with the
    /// panel's letter where only that panel shows this program. Shown, never
    /// relied on — it drifts whenever a figure is added before this one.
    pub(crate) number: &'static str,
}

impl Example {
    /// The figure numbers, as the list prints them after the name.
    pub(crate) fn figure_numbers(&self) -> String {
        self.figures
            .iter()
            .map(|figure| figure.number)
            .collect::<Vec<_>>()
            .join(", ")
    }
}

const fn fig(label: &'static str, number: &'static str) -> Figure {
    Figure { label, number }
}

/// Every example: the small programs of Chapter 3 in the order of their first
/// figure, then the four states of the demo program in the order of its edits.
///
/// Numbers as of the `.tex` sources on 2026-11-17. Chapter 3 and 4 take the
/// finished demo program as well: 3.21 asks for the hotel bill of Chapter 5
/// with its nested Match by name, and a program built for those figures alone
/// would be one built for the demonstration rather than for the program.
pub(crate) const CATALOGUE: &[Example] = &[
    Example {
        name: "a / b, along the three axes",
        figures: &[fig("fig:notation-frame", "3.5")],
        build: division,
    },
    Example {
        name: "The five standalone node kinds",
        figures: &[fig("fig:notation-nodekinds", "3.11")],
        build: standalone_kinds,
    },
    Example {
        name: "A Match with its branches",
        figures: &[
            fig("fig:notation-nodekinds-match", "3.12"),
            fig("fig:walk-branch", "3.14"),
        ],
        build: match_kinds,
    },
    Example {
        name: "An exhaustive match",
        figures: &[fig("fig:notation-typefan", "3.15a")],
        build: typefan_exhaustive,
    },
    Example {
        name: "A match that is not exhaustive",
        figures: &[fig("fig:notation-typefan", "3.15b")],
        build: typefan_not_exhaustive,
    },
    Example {
        name: "Branch results into a sum type",
        figures: &[fig("fig:notation-normalisation", "3.16")],
        build: normalisation,
    },
    Example {
        name: "The hotel bill, no Match",
        figures: &[
            fig("fig:eval-before", "3.22"),
            fig("fig:example-eval-steps", "3.23"),
        ],
        build: hotel_bill,
    },
    Example {
        name: "A Match run on \"1\" and \"3\"",
        figures: &[fig("fig:example-eval-match", "3.24")],
        build: eval_match,
    },
    Example {
        name: "Demo: start, the type error",
        figures: &[
            fig("fig:demo-program", "5.1"),
            fig("fig:demo-clipping", "5.3"),
            fig("fig:demo-walk", "5.4"),
            fig("fig:demo-fix-pattern", "5.5a"),
        ],
        build: demo_start,
    },
    Example {
        name: "Demo: after the None pattern",
        figures: &[fig("fig:demo-fix-constant", "5.6a")],
        build: demo_after_pattern,
    },
    Example {
        name: "Demo: after the Constant",
        figures: &[fig("fig:demo-fix-edge", "5.7a")],
        build: demo_after_constant,
    },
    Example {
        name: "Demo: finished",
        figures: &[
            fig("fig:caret-modes", "3.17"),
            fig("fig:projection-default", "3.18"),
            fig("fig:camera-query", "3.19"),
            fig("fig:crossing-depth-cue", "3.20"),
            fig("fig:contextual-clipping", "3.21"),
            fig("fig:implementation-depthcue", "4.4"),
            fig("fig:demo-steps", "5.8"),
            fig("fig:demo-runs", "5.9"),
        ],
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

/// How far behind its own cell a Constant's output anchor stands: the value,
/// then the anchor (`layout::node_shape`).
const CONSTANT_REACH: i32 = 1;

/// What the three edits of Chapter 5 need to find again in H0.
struct DemoStart {
    /// The outer Match's one Pattern, `Integer`. The `None` arm goes below it.
    outer_integer_arm: crate::model::node::Id,
}

/// H0. Columns of the root scope: the three Inputs on the entry row; the cast
/// and the outer Match behind `nights`.
///
/// Columns of the outer `Integer` branch: `b1`, four empty ones, `guests`
/// (`t2`), one empty, `isPremium` (`t1`) — each Tunnel in the column of the
/// Input it reads. The nested Match stands behind `t1` in the eighth with
/// `nights * rate` behind it one column to the left, and the `+` right behind
/// that. The tax
/// `nights * guests * 3` runs down the first two columns and ends right in
/// front of the `+`, the 3 in the second column just before `* 3`. Each inner
/// branch holds only its rate, so the nested Match answers `70 | 50`.
///
/// The empty columns, on the entry row and in the branch, are there to keep
/// the nodes from overlapping on screen.
fn build_demo_start(s: &mut Session) -> Result<DemoStart, String> {
    let root: Vec<crate::model::node::Id> = vec![];

    // The entry row. Opening a column at x = 0 moves every Input standing
    // there one to the right, so they are built last to first and each lands
    // at x = 0 in front of the ones before it.
    //
    // `guests` stands left of `isPremium`, in the order their Tunnels take in
    // the branch (`t2` before `t1`), so the two edges into it do not cross.
    // `nights` at x = 0, `guests` at 5, `isPremium` at 7.
    let n2 = s.input(&root, "isPremium", crate::TypeChoice::Bool)?;
    for column in ["empty column", "column for guests"] {
        s.open_column(column, &root, 0)?;
    }
    let n3 = s.input(&root, "guests", crate::TypeChoice::Int)?;
    for column in [
        "first empty column",
        "second empty column",
        "third empty column",
        "fourth empty column",
        "column for nights",
    ] {
        s.open_column(column, &root, 0)?;
    }
    let n1 = s.input(&root, "nights", crate::TypeChoice::String)?;

    let at = s.behind("n4", &root, &[&n1])?;
    let n4 = s.cast(&root, at, crate::TypeChoice::Int)?;
    s.wire("nights -> cast", &n1, &n4, 0)?;

    let at = s.behind("n5", &root, &[&n4])?;
    let (n5, p_integer) = s.match_(&root, at)?;
    s.ty(
        "n5 pattern Integer",
        &p_integer,
        crate::TypeChoice::Int,
        None,
    )?;
    s.wire("cast -> outer match", &n4, &n5, 0)?;
    let s0 = s.output_of("root output", &root)?;
    s.wire("outer match -> output", &n5, &s0, 0)?;

    // ── The outer `Integer` branch ──
    let outer = vec![p_integer.clone()];
    let b1 = s.branch_input("b1", &outer)?;
    // Each Tunnel in the column of the Input it reads, so its edge comes in
    // straight: `t2` at x = 5 under `guests`, `t1` at 7 under `isPremium`.
    for column in [
        "gap 1 before t2",
        "gap 2 before t2",
        "gap 3 before t2",
        "gap 4 before t2",
        "t2",
        "gap before t1",
        "t1",
    ] {
        s.open_column(&format!("column for {column}"), &outer, 0)?;
    }
    let t2 = s.tunnel(&outer, 5, crate::TypeChoice::Int)?;
    s.wire("guests -> t2", &n3, &t2, 0)?;
    let t1 = s.tunnel(&outer, 7, crate::TypeChoice::Bool)?;
    s.wire("isPremium -> t1", &n2, &t1, 0)?;

    // ── The nested Match on isPremium ──
    let at = s.behind("n6", &outer, &[&t1])?;
    let (n6, p_true) = s.match_(&outer, at)?;
    s.ty(
        "n6 pattern true",
        &p_true,
        crate::TypeChoice::Bool,
        Some("true"),
    )?;
    s.wire("t1 -> n6", &t1, &n6, 0)?;
    let p_false = s.pattern_below(&outer, &p_true)?;
    s.ty(
        "n6 pattern false",
        &p_false,
        crate::TypeChoice::Bool,
        Some("false"),
    )?;
    for (arm, rate) in [(&p_true, "70"), (&p_false, "50")] {
        build_rate_branch(s, &outer, arm, rate)?;
    }
    // `b1` stands left of `n6`, so `nights` takes the first input. One column
    // left of `n6`, so the rate arrives straight down at the second input.
    let at = s.behind("f1", &outer, &[&n6, &b1])?;
    let f1 = s.call(&outer, IVec3::new(at.x - 1, 0, at.z), "*")?;
    s.wire("b1 -> f1", &b1, &f1, 0)?;
    s.wire("n6 -> f1", &n6, &f1, 1)?;

    // ── The tax, laid back to front from the `+` ──
    //
    // The `+` comes right behind `nights * rate`; `* 3` right in front of the
    // `+`, the 3 right in front of the second input of `* 3`, and `f3` as far
    // back as it goes, its output beside the 3. Each place follows from the
    // one behind it and the depth of what stands there (`layout::node_shape`):
    // a call reaches its body and then its output, a Constant its output one
    // cell behind its value.
    //
    // The `+` goes deeper still if the nested Match is too shallow to leave
    // `f3` behind `b1` and `t2`, where it has to stand for its edges to run
    // forward.
    let call_reach = crate::layout::name_body_cells("*") + 1;
    let tax_chain = 2 * call_reach + 4;
    let earliest_f3 = s.behind("f3", &outer, &[&b1, &t2])?.z;
    let z5 = s
        .behind("f5", &outer, &[&f1])?
        .z
        .max(earliest_f3 + tax_chain);
    let z4 = z5 - 1 - call_reach;
    let zc = z4 - 1 - CONSTANT_REACH;
    let z3 = zc - 1 - call_reach;

    let f3 = s.call(&outer, IVec3::new(0, 0, z3), "*")?;
    s.wire("b1 -> f3", &b1, &f3, 0)?;
    s.wire("t2 -> f3", &t2, &f3, 1)?;
    let c3 = s.constant(&outer, IVec3::new(1, 0, zc), crate::TypeChoice::Int, "3")?;
    let f4 = s.call(&outer, IVec3::new(0, 0, z4), "*")?;
    s.wire("f3 -> f4", &f3, &f4, 0)?;
    s.wire("c3 -> f4", &c3, &f4, 1)?;

    let f5 = s.call(&outer, IVec3::new(0, 0, z5), "+")?;
    // The tax first: `f4` stands left of `f1`, so the two edges do not cross.
    s.wire("f4 -> f5", &f4, &f5, 0)?;
    s.wire("f1 -> f5", &f1, &f5, 1)?;
    let s3 = s.output_of("s3", &outer)?;
    s.wire("f5 -> s3", &f5, &s3, 0)?;

    // The root Output two cells further back, so the last edge into it is
    // long enough to read.
    s.push_output_back(&root, 2)?;

    Ok(DemoStart {
        outer_integer_arm: p_integer,
    })
}

/// One arm of the nested Match: the rate, and nothing else — directly behind
/// the BranchInput. The BranchInput
/// (`b2`, `b3`) reads nothing — the half of the mandatory-BranchInput rule the
/// notes want shown.
fn build_rate_branch(
    s: &mut Session,
    outer: &[crate::model::node::Id],
    arm: &crate::model::node::Id,
    rate: &str,
) -> Result<(), String> {
    let branch: Vec<crate::model::node::Id> = outer.iter().cloned().chain([arm.clone()]).collect();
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
/// At z = 2 in the branch, one empty cell between it and the BranchInput.
fn edit_constant(
    s: &mut Session,
    p_none: &crate::model::node::Id,
) -> Result<crate::model::node::Id, String> {
    let branch = vec![p_none.clone()];
    s.constant(
        &branch,
        IVec3::new(0, 0, 2),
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

// ── The small programs of Chapter 3 ─────────────────────────
//
// Each after the comment head of its figure's `.tex`, which names the program
// and why that one.

/// A, 3.5: `a / b`, two Integers divided. 3.2.1 reads all three axes off it:
/// the division stands behind both operands in Z, the operands differ in X,
/// and the two cases of `Integer | None` lie at different Y.
fn division(state: &mut crate::GraphState, pick: &mut crate::PickState) -> Result<(), String> {
    let mut s = Session { state, pick };
    let root: Vec<crate::model::node::Id> = vec![];
    // Built last to first, as on the demo's entry row: `a` ends up at x = 0
    // and `b` at x = 2, one empty column between the two Inputs.
    let b = s.input(&root, "b", crate::TypeChoice::Int)?;
    s.open_column("column between a and b", &root, 0)?;
    s.open_column("column for a", &root, 0)?;
    let a = s.input(&root, "a", crate::TypeChoice::Int)?;
    let at = s.behind("/", &root, &[&a, &b])?;
    let quotient = s.call(&root, at, "/")?;
    s.wire("a -> /", &a, &quotient, 0)?;
    s.wire("b -> /", &b, &quotient, 1)?;
    let output = s.output_of("output", &root)?;
    s.wire("/ -> output", &quotient, &output, 0)
}

/// B, 3.11: the five kinds that stand on their own, and deliberately the same
/// five instances as `fig:example-nodekinds`: `Constant 50`, `Input (0)
/// nights : String`, the Output, `charAt`, and `nights` cast to `Integer`.
///
/// Only the cast is wired — its panel is the one in which a band changes its
/// type. The Output and `charAt` stay open, so their anchors show what they
/// prescribe and nothing else.
///
/// Each kind is cropped on its own, so they stand two empty columns apart
/// and no node reaches into another's panel: the Constant at x = 0, `charAt`
/// at x = 3 and 4, `nights` and its cast at x = 9.
fn standalone_kinds(
    state: &mut crate::GraphState,
    pick: &mut crate::PickState,
) -> Result<(), String> {
    let mut s = Session { state, pick };
    let root: Vec<crate::model::node::Id> = vec![];
    let nights = s.input(&root, "nights", crate::TypeChoice::String)?;
    for column in 0..9 {
        s.open_column(&format!("column {column} in front of nights"), &root, 0)?;
    }
    s.constant(&root, IVec3::new(0, 0, 1), crate::TypeChoice::Int, "50")?;
    s.call(&root, IVec3::new(3, 0, 1), "charAt")?;
    let at = s.behind("cast", &root, &[&nights])?;
    let cast = s.cast(&root, at, crate::TypeChoice::Int)?;
    s.wire("nights -> cast", &nights, &cast, 0)
}

/// C, 3.12 and 3.14: the running example at the rung where the terminal
/// delivers text, the same instance as `fig:example-nodekinds-match`. `nights`
/// is cast and matched; the `Integer` branch multiplies it by `guests`, which
/// comes in through a Tunnel, and the `None` branch answers with the message —
/// not with `0`, which would be a valid bill over nothing.
fn match_kinds(state: &mut crate::GraphState, pick: &mut crate::PickState) -> Result<(), String> {
    let mut s = Session { state, pick };
    let root: Vec<crate::model::node::Id> = vec![];
    // `nights` at x = 0, `guests` at x = 3: two empty columns between them.
    let guests = s.input(&root, "guests", crate::TypeChoice::Int)?;
    for column in [
        "first column between",
        "second column between",
        "column for nights",
    ] {
        s.open_column(column, &root, 0)?;
    }
    let nights = s.input(&root, "nights", crate::TypeChoice::String)?;

    let at = s.behind("cast", &root, &[&nights])?;
    let cast = s.cast(&root, at, crate::TypeChoice::Int)?;
    s.wire("nights -> cast", &nights, &cast, 0)?;
    let at = s.behind("match", &root, &[&cast])?;
    let (select, p_integer) = s.match_(&root, at)?;
    s.ty("pattern Integer", &p_integer, crate::TypeChoice::Int, None)?;
    s.wire("cast -> match", &cast, &select, 0)?;
    let output = s.output_of("output", &root)?;
    s.wire("match -> output", &select, &output, 0)?;

    // `guests` comes in through a Tunnel one column right of the BranchInput,
    // which is pinned at the branch's origin, so the product takes the
    // BranchInput first and the two edges into it run side by side.
    let integer = vec![p_integer.clone()];
    let number = s.branch_input("Integer branch input", &integer)?;
    s.open_column("column for the guests tunnel", &integer, 0)?;
    let guests_in = s.tunnel(&integer, 1, crate::TypeChoice::Int)?;
    s.wire("guests -> tunnel", &guests, &guests_in, 0)?;
    let at = s.behind("*", &integer, &[&number, &guests_in])?;
    let product = s.call(&integer, at, "*")?;
    s.wire("branch input -> *", &number, &product, 0)?;
    s.wire("tunnel -> *", &guests_in, &product, 1)?;
    let integer_output = s.output_of("Integer branch output", &integer)?;
    s.wire("* -> Integer branch output", &product, &integer_output, 0)?;

    let p_none = s.pattern_below(&root, &p_integer)?;
    s.ty("pattern None", &p_none, crate::TypeChoice::None, None)?;
    // One empty row above the `None` arm, so its volume stands clear of the
    // `Integer` branch and the Tunnel on that branch's wall does not cover it.
    s.open_arm_row("row above the None arm", &root, &p_none)?;
    // The message at z = 2, as in the demo: one empty cell between it and the
    // BranchInput, so its label does not lie on the BranchInput's.
    let none = vec![p_none];
    let message = s.constant(
        &none,
        IVec3::new(0, 0, 2),
        crate::TypeChoice::String,
        "not a number",
    )?;
    let none_output = s.output_of("None branch output", &none)?;
    s.wire("message -> None branch output", &message, &none_output, 0)?;
    s.push_output_back(&root, 2)
}

/// F, 3.22 and 3.23: the simplest hotel bill, which 3.3.3 steps for four
/// nights and two guests to 224 — `nights * 50` is 200, `guests * nights` 8,
/// times 3 is 24, and the sum 224. No Match: the bill before any case
/// distinction.
///
/// Columns: `guests` at x = 0, `nights` at 2, `nights * 50` at 4 and 5 with
/// the 50 at 5; 1 and 3 stay empty so the nodes keep apart. Every edge runs
/// in its own lane, none crosses another:
/// - `guests * nights` stands behind both Inputs and takes them in the order
///   they stand;
/// - the 3 stands directly in front of the second input of `* 3`, which is
///   two cells deeper than it would stand on its own to make room for it;
/// - `nights * 50` takes `nights` from two columns over and the 50 straight
///   down.
fn hotel_bill(state: &mut crate::GraphState, pick: &mut crate::PickState) -> Result<(), String> {
    let mut s = Session { state, pick };
    let root: Vec<crate::model::node::Id> = vec![];
    // Last to first, every one built at x = 0 and pushed right by the
    // columns opened after it: the 50, three columns (two for `nights * 50`
    // to stand clear of `nights`, one for `nights`), `nights`, two columns
    // (one empty, one for `guests`), `guests`.
    let fifty = s.constant(&root, IVec3::new(0, 0, 1), crate::TypeChoice::Int, "50")?;
    for column in [
        "column for nights * 50",
        "empty column",
        "column for nights",
    ] {
        s.open_column(column, &root, 0)?;
    }
    let nights = s.input(&root, "nights", crate::TypeChoice::Int)?;
    for column in ["empty column", "column for guests"] {
        s.open_column(column, &root, 0)?;
    }
    let guests = s.input(&root, "guests", crate::TypeChoice::Int)?;

    let at = s.behind("guests * nights", &root, &[&guests, &nights])?;
    let per_guest = s.call(&root, at, "*")?;
    s.wire("guests -> guests * nights", &guests, &per_guest, 0)?;
    s.wire("nights -> guests * nights", &nights, &per_guest, 1)?;
    // Where `* 3` would stand behind the product, the 3 goes instead, in the
    // product's second column; `* 3` two cells further back.
    let next = s.behind("3", &root, &[&per_guest])?;
    let three = s.constant(
        &root,
        IVec3::new(next.x + 1, 0, next.z),
        crate::TypeChoice::Int,
        "3",
    )?;
    let tax = s.call(&root, IVec3::new(next.x, 0, next.z + 2), "*")?;
    s.wire("guests * nights -> * 3", &per_guest, &tax, 0)?;
    s.wire("3 -> * 3", &three, &tax, 1)?;

    // Behind `nights` and the 50, its second input in the 50's column.
    let behind_both = s.behind("nights * 50", &root, &[&nights, &fifty])?;
    let rate = s.call(&root, IVec3::new(4, 0, behind_both.z), "*")?;
    s.wire("nights -> nights * 50", &nights, &rate, 0)?;
    s.wire("50 -> nights * 50", &fifty, &rate, 1)?;

    // The tax stands left of the rate, so it takes the first summand.
    let at = s.behind("+", &root, &[&tax, &rate])?;
    let total = s.call(&root, at, "+")?;
    s.wire("tax -> +", &tax, &total, 0)?;
    s.wire("rate -> +", &rate, &total, 1)?;
    let output = s.output_of("output", &root)?;
    s.wire("+ -> output", &total, &output, 0)
}

/// The front half G and E share: a nameless text Input, cast to `Integer`,
/// matched, the Match wired to the program's Output. Answers the Match and its
/// first, still untyped Pattern.
fn cast_and_match(
    s: &mut Session,
) -> Result<(crate::model::node::Id, crate::model::node::Id), String> {
    let root: Vec<crate::model::node::Id> = vec![];
    let text = s.nameless_input(&root, crate::TypeChoice::String)?;
    let at = s.behind("cast", &root, &[&text])?;
    let cast = s.cast(&root, at, crate::TypeChoice::Int)?;
    s.wire("input -> cast", &text, &cast, 0)?;
    let at = s.behind("match", &root, &[&cast])?;
    let (select, first) = s.match_(&root, at)?;
    s.wire("cast -> match", &cast, &select, 0)?;
    let output = s.output_of("output", &root)?;
    s.wire("match -> output", &select, &output, 0)?;
    Ok((select, first))
}

/// G, 3.24, read off `eval-match-1.png` and `eval-match-integer.png`: arms
/// `1`, `Integer`, `None`. The `1` arm answers 70 and the `None` arm the
/// message `"not a number"` — not `0`, which would look like a value of zero —
/// each from a Constant, and their BranchInputs read nothing; the `Integer` arm
/// hands its BranchInput straight to its Output. The two runs, `"1"` and
/// `"3"`, show that the first arm that takes the value wins.
///
/// Not the program of the TikZ drawing this figure replaced, which had the
/// hotel bill in the `Integer` arm; the capture, the figure's head and 3.3.3
/// agree on this one.
fn eval_match(state: &mut crate::GraphState, pick: &mut crate::PickState) -> Result<(), String> {
    let mut s = Session { state, pick };
    let root: Vec<crate::model::node::Id> = vec![];
    let (_, first) = cast_and_match(&mut s)?;
    let arms = s.arms(
        &root,
        &first,
        &[
            (crate::TypeChoice::Int, Some("1")),
            (crate::TypeChoice::Int, None),
            (crate::TypeChoice::None, None),
        ],
    )?;
    s.answer_with("arm 1", &arms[0], "70")?;
    s.pass_through("arm Integer", &arms[1])?;
    // The message at z = 2, as in C and the demo.
    let none = vec![arms[2].clone()];
    let message = s.constant(
        &none,
        IVec3::new(0, 0, 2),
        crate::TypeChoice::String,
        "not a number",
    )?;
    let none_output = s.output_of("arm None", &none)?;
    s.wire("arm None", &message, &none_output, 0)?;
    s.push_output_back(&root, 2)
}

/// E, 3.16: three arms whose Outputs produce `3`, `Integer` and `None`, and
/// two cells leave the Match — the `3` is absorbed by its base type.
///
/// The capture shows only the far end; what the Match reads and what stands
/// in the arms is not in the frame. This is the smallest program that ends
/// that way, built like G: every arm hands its BranchInput, which carries its
/// arm's declared type, straight to its Output.
fn normalisation(state: &mut crate::GraphState, pick: &mut crate::PickState) -> Result<(), String> {
    let mut s = Session { state, pick };
    let root: Vec<crate::model::node::Id> = vec![];
    let (_, first) = cast_and_match(&mut s)?;
    let arms = s.arms(
        &root,
        &first,
        &[
            (crate::TypeChoice::Int, Some("3")),
            (crate::TypeChoice::Int, None),
            (crate::TypeChoice::None, None),
        ],
    )?;
    for arm in &arms {
        s.pass_through("arm", arm)?;
    }
    Ok(())
}

/// D1/D2, 3.15: a Match on `String | Integer | Char | Bool | None`, with arms
/// `s, 3, i, c, true, false, n` (a, exhaustive) or the same without `i` and
/// `true` (b, not exhaustive).
///
/// The five-case edge cannot come from an Input, which declares one type, nor
/// from a function, none of which answers more than two cases. It is the
/// output of a first Match whose arms each declare one of the five and hand
/// their BranchInput on — decided 2026-11-25 over a first Match whose arms all
/// could run, because the figure is about the second Match only. Its arms
/// other than `String` can never be taken; nothing reports that.
fn typefan(
    state: &mut crate::GraphState,
    pick: &mut crate::PickState,
    fan: &[(crate::TypeChoice, Option<&str>)],
) -> Result<(), String> {
    let mut s = Session { state, pick };
    let root: Vec<crate::model::node::Id> = vec![];
    let text = s.nameless_input(&root, crate::TypeChoice::String)?;

    let at = s.behind("first match", &root, &[&text])?;
    let (spread, first) = s.match_(&root, at)?;
    s.wire("input -> first match", &text, &spread, 0)?;
    let arms = s.arms(
        &root,
        &first,
        &[
            (crate::TypeChoice::String, None),
            (crate::TypeChoice::Int, None),
            (crate::TypeChoice::Char, None),
            (crate::TypeChoice::Bool, None),
            (crate::TypeChoice::None, None),
        ],
    )?;
    for arm in &arms {
        s.pass_through("first match arm", arm)?;
    }

    let at = s.behind("second match", &root, &[&spread])?;
    let (fan_match, first) = s.match_(&root, at)?;
    s.wire("first match -> second match", &spread, &fan_match, 0)?;
    let output = s.output_of("output", &root)?;
    s.wire("second match -> output", &fan_match, &output, 0)?;
    let arms = s.arms(&root, &first, fan)?;
    for arm in &arms {
        s.pass_through("second match arm", arm)?;
    }
    Ok(())
}

/// D1, 3.15 (a).
fn typefan_exhaustive(
    state: &mut crate::GraphState,
    pick: &mut crate::PickState,
) -> Result<(), String> {
    typefan(
        state,
        pick,
        &[
            (crate::TypeChoice::String, None),
            (crate::TypeChoice::Int, Some("3")),
            (crate::TypeChoice::Int, None),
            (crate::TypeChoice::Char, None),
            (crate::TypeChoice::Bool, Some("true")),
            (crate::TypeChoice::Bool, Some("false")),
            (crate::TypeChoice::None, None),
        ],
    )
}

/// D2, 3.15 (b): D1 without `i` and `true`, so `Integer` but 3 and `true`
/// find no arm.
fn typefan_not_exhaustive(
    state: &mut crate::GraphState,
    pick: &mut crate::PickState,
) -> Result<(), String> {
    typefan(
        state,
        pick,
        &[
            (crate::TypeChoice::String, None),
            (crate::TypeChoice::Int, Some("3")),
            (crate::TypeChoice::Char, None),
            (crate::TypeChoice::Bool, Some("false")),
            (crate::TypeChoice::None, None),
        ],
    )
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
        self.scope_graph(scope)
            .graph
            .nodes
            .keys()
            .cloned()
            .collect()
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

    /// The scope's Output `cells` further back: a depth insert on its own
    /// cell takes it along, one cell each.
    fn push_output_back(
        &mut self,
        scope: &[crate::model::node::Id],
        cells: usize,
    ) -> Result<(), String> {
        let what = "output pushed back";
        let output = self.output_of(what, scope)?;
        for step in 1..=cells {
            let cell = self
                .scope_graph(scope)
                .layout_nodes
                .get(&output)
                .map(|node| node.pos)
                .ok_or_else(|| format!("{what}: the Output has no cell"))?;
            self.open_cell(&format!("{what}, step {step}"), scope, cell)?;
        }
        Ok(())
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

    /// An Input left without a name, drawn as its index, as the captures of
    /// G and E have it.
    fn nameless_input(
        &mut self,
        root: &[crate::model::node::Id],
        r#type: crate::TypeChoice,
    ) -> Result<crate::model::node::Id, String> {
        let what = "nameless input";
        let created = self.create(what, root, IVec3::ZERO, crate::AddKind::Input)?;
        let id = self.the_one(what, &created, |node| {
            matches!(node, crate::model::node::ENode::Input { .. })
        })?;
        self.ty(what, &id, r#type, None)?;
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
        let created = self.create(
            what,
            branch,
            IVec3::new(column, 0, 0),
            crate::AddKind::Tunnel,
        )?;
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
        let created = self.create(
            &what,
            scope,
            local,
            crate::AddKind::FunctionCall(declaration),
        )?;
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

    /// One empty row above `pattern`'s arm, inside its Match: that arm and
    /// every arm below it step down, and the Match's footprint grows to keep
    /// the row. INSERT mode's `Shift+Return` on the Pattern.
    fn open_arm_row(
        &mut self,
        what: &str,
        scope: &[crate::model::node::Id],
        pattern: &crate::model::node::Id,
    ) -> Result<(), String> {
        let at = self
            .scope_graph(scope)
            .layout_nodes
            .get(pattern)
            .map(|layout_node| layout_node.pos)
            .ok_or_else(|| format!("{what}: {pattern} does not stand in this scope"))?;
        self.caret(what, scope, at)?;
        crate::apply_room_insert(
            self.state,
            self.pick,
            |graph, at| {
                let match_id = graph.match_containing(at.local)?;
                graph.plus_arm_row(&match_id, at.local.y)
            },
            IVec3::Y,
        )
        .then_some(())
        .ok_or_else(|| format!("{what}: no row could be opened"))
    }

    /// A Match's arms, top to bottom: `first` is typed as the first of them,
    /// and each further arm is added below the one before once that one has
    /// its type — the order a user types them in. Answers the Patterns in the
    /// same order.
    fn arms(
        &mut self,
        scope: &[crate::model::node::Id],
        first: &crate::model::node::Id,
        arms: &[(crate::TypeChoice, Option<&str>)],
    ) -> Result<Vec<crate::model::node::Id>, String> {
        let mut patterns: Vec<crate::model::node::Id> = Vec::new();
        let mut current = first.clone();
        for (index, (r#type, literal)) in arms.iter().enumerate() {
            let what = format!("arm {index}");
            self.ty(&what, &current, *r#type, *literal)?;
            patterns.push(current.clone());
            if index + 1 < arms.len() {
                current = self.pattern_below(scope, &current)?;
            }
        }
        Ok(patterns)
    }

    // The two arm bodies below take the arm of a Match that stands in the
    // program's own scope, which is where every example that uses them has it.

    /// The arm hands its BranchInput straight to its Output: it answers with
    /// the value it was given, of its declared type.
    fn pass_through(&mut self, what: &str, arm: &crate::model::node::Id) -> Result<(), String> {
        let branch = vec![arm.clone()];
        let given = self.branch_input(what, &branch)?;
        let output = self.output_of(what, &branch)?;
        self.wire(what, &given, &output, 0)
    }

    /// The arm answers with the Integer `literal`, from a Constant directly
    /// behind its BranchInput, which reads nothing.
    fn answer_with(
        &mut self,
        what: &str,
        arm: &crate::model::node::Id,
        literal: &str,
    ) -> Result<(), String> {
        let branch = vec![arm.clone()];
        let answer = self.constant(
            &branch,
            IVec3::new(0, 0, 1),
            crate::TypeChoice::Int,
            literal,
        )?;
        let output = self.output_of(what, &branch)?;
        self.wire(what, &answer, &output, 0)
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
    /// its New. By figure label; where a figure has two programs, the first.
    fn built(label: &str) -> crate::GraphState {
        built_where(|figure| figure.label == label)
    }

    /// By the number shown, for the panels of a figure that share its label.
    fn built_number(number: &str) -> crate::GraphState {
        built_where(|figure| figure.number == number)
    }

    fn built_where(matches: impl Fn(&super::Figure) -> bool) -> crate::GraphState {
        let entry = super::CATALOGUE
            .iter()
            .find(|entry| entry.figures.iter().any(&matches))
            .unwrap();
        built_entry(entry)
    }

    fn built_entry(entry: &super::Example) -> crate::GraphState {
        let mut state = crate::GraphState::default();
        let mut pick = crate::PickState::default();
        if let Err(step) = (entry.build)(&mut state, &mut pick) {
            panic!("{} stopped: {step}", entry.name);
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
    fn run(
        state: &crate::GraphState,
        inputs: &[(&str, crate::eval::EValue)],
    ) -> crate::eval::EValue {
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
            built_entry(entry);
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

    #[test]
    fn division_runs_and_fails_on_zero() {
        let state = built("fig:notation-frame");
        assert_eq!(errors(&state), Vec::<String>::new());
        let divide = |b: i32| {
            run(
                &state,
                &[
                    ("a", crate::eval::EValue::Int(7)),
                    ("b", crate::eval::EValue::Int(b)),
                ],
            )
        };
        assert!(matches!(divide(2), crate::eval::EValue::Int(3)));
        assert!(matches!(divide(0), crate::eval::EValue::None));
    }

    #[test]
    fn match_kinds_runs_both_ways() {
        let state = built("fig:notation-nodekinds-match");
        assert_eq!(errors(&state), Vec::<String>::new());
        let bill = |nights: &str| {
            run(
                &state,
                &[
                    ("nights", crate::eval::EValue::String(nights.to_string())),
                    ("guests", crate::eval::EValue::Int(2)),
                ],
            )
        };
        assert!(matches!(bill("3"), crate::eval::EValue::Int(6)));
        assert!(matches!(
            bill("x"),
            crate::eval::EValue::String(text) if text == "not a number"
        ));
    }

    /// The nameless Input of G and E, by index rather than by name.
    fn run_text(state: &crate::GraphState, text: &str) -> crate::eval::EValue {
        let graph = state.root_graph().flattened_graph();
        let input = graph
            .nodes
            .iter()
            .find(|(_, node)| matches!(node, crate::model::node::ENode::Input { .. }))
            .map(|(id, _)| id.clone())
            .expect("no Input");
        let values = std::collections::HashMap::from([(
            input,
            crate::eval::EValue::String(text.to_string()),
        )]);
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

    /// 3.24's two runs, and the third arm besides.
    #[test]
    fn eval_match_takes_the_first_arm_that_fits() {
        let state = built("fig:example-eval-match");
        assert_eq!(errors(&state), Vec::<String>::new());
        assert!(matches!(
            run_text(&state, "1"),
            crate::eval::EValue::Int(70)
        ));
        assert!(matches!(run_text(&state, "3"), crate::eval::EValue::Int(3)));
        assert!(matches!(
            run_text(&state, "x"),
            crate::eval::EValue::String(text) if text == "not a number"
        ));
    }

    #[test]
    fn normalisation_runs() {
        let state = built("fig:notation-normalisation");
        assert_eq!(errors(&state), Vec::<String>::new());
        assert!(matches!(run_text(&state, "3"), crate::eval::EValue::Int(3)));
        assert!(matches!(run_text(&state, "5"), crate::eval::EValue::Int(5)));
        assert!(matches!(run_text(&state, "x"), crate::eval::EValue::None));
    }

    /// The point of 3.15: (a) covers its input, (b) does not.
    #[test]
    fn typefan_is_exhaustive_only_in_a() {
        assert_eq!(errors(&built_number("3.15a")), Vec::<String>::new());
        assert!(
            !errors(&built_number("3.15b")).is_empty(),
            "3.15b is meant not to be exhaustive"
        );
    }

    /// 3.3.3's run: four nights, two guests, 224.
    #[test]
    fn hotel_bill_is_224() {
        let state = built("fig:eval-before");
        assert_eq!(errors(&state), Vec::<String>::new());
        let total = run(
            &state,
            &[
                ("nights", crate::eval::EValue::Int(4)),
                ("guests", crate::eval::EValue::Int(2)),
            ],
        );
        assert!(matches!(total, crate::eval::EValue::Int(224)));
    }

    /// A new arm leaves the caret on the type it matches, with INSERT owed
    /// that answer — also below an arm taller than one row, where the settle
    /// puts the new arm further down than it was built. The demo's outer
    /// `Integer` arm holds a nested Match of two arms, which is edit 1's case.
    #[test]
    fn caret_follows_a_new_arm_below_a_tall_branch() {
        let mut state = crate::GraphState::default();
        let mut pick = crate::PickState::default();
        let mut s = super::Session {
            state: &mut state,
            pick: &mut pick,
        };
        let start = super::build_demo_start(&mut s).unwrap();
        let root: Vec<crate::model::node::Id> = vec![];
        let above = start.outer_integer_arm;
        let gap = s.scope_graph(&root).layout_nodes.get(&above).unwrap().pos;
        s.caret("caret on the Integer arm", &root, gap).unwrap();
        let outcome = crate::insert_node_kind(s.state, s.pick, &crate::AddKind::Pattern);
        let Some(crate::Inserted::Pending(edit)) = outcome else {
            panic!("the new arm is meant to be owed its type");
        };
        let new_arm = crate::arm_after(s.scope_graph(&root), &above).unwrap();
        assert_eq!(edit.node, new_arm);
        let cell = crate::cell_of_node(s.state, &new_arm).unwrap();
        assert!(
            cell.y > gap.y + 1,
            "the Integer arm is meant to be taller than one row"
        );
        assert_eq!(
            s.pick.selected_pos,
            cell + bevy::math::IVec3::Z * crate::layout::PATTERN_TYPE_LOCAL_Z
        );
    }
}
