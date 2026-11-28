//! What the keys mean, written down once.
//!
//! The editor is modal, but its ambiguity runs deeper than a mode: `Return`
//! opens a column, or commits the highlighted row, or draws an edge, and which
//! of the three it is depends on the cell the caret stands on, on whether
//! anything has been typed yet, and on whether a row of the suggestion list is
//! lit. `Space` is a room-maker, or a character, or a character only inside a
//! string that has not been closed. Nothing on screen used to say which.
//!
//! So the bindings live here as data, with the condition under which each one
//! is alive written beside it, and both the panel on the right and the
//! dispatch itself read this one table. A key with no row here is a key that
//! cannot act: the arm is reachable only through an `Action`, and an `Action`
//! comes only from `resolve`. That is the only arrangement in which the help
//! and the behaviour cannot drift apart — and they had drifted, for as long as
//! the help was a hand-written list behind a button nobody pressed twice.
//!
//! **The order of the rows is semantic.** The three `Space` rows and the two
//! `Return` rows are told apart by guards that used to sit in `match`-arm
//! order inside `handle_editor_keys`, and `match` is first-wins. So this table
//! is first-wins too: `live` lists in source order and `resolve` will ask in
//! source order. Rows that overlap must therefore be written most-specific
//! first, and a row added in the middle changes the meaning of the rows below
//! it.
//!
//! Nothing in `main.rs` had to become `pub` for this. A private item at the
//! crate root is visible in the root *and every descendant of it*, so this
//! module can name `crate::EditorMode`, `crate::EditTarget`, `crate::GraphState`
//! and call `crate::insert_target` as they stand. And because `mod keymap` is
//! itself private, `Context` and `crate::EditorMode` have the same effective
//! visibility, so nothing here leaks a private type out of a public one.

// ── Where the keyboard is standing ──────────────────────────────────────────

/// Everything a `when` predicate is allowed to ask about the world.
///
/// Built once per frame from the same resources the dispatch reads, so that
/// the row the bar shows and the arm the key takes are answers to one question
/// and not two.
///
/// `shift` is deliberately *not* in here. Rows that differ by Shift are rows of
/// their own (`Shift+Return`, `Shift+j k`), the way the old hand-written list
/// already spelled them. Shift in the context would rebuild the bar on every
/// Shift press and make it flicker while the key is held down to move along Y,
/// which is exactly when the hand is least able to afford the distraction.
/// Shift enters as a parameter to `resolve` and nowhere else.
#[derive(Clone, PartialEq, Eq)]
pub struct Context {
    pub mode: crate::EditorMode,
    /// The dialog standing over the editor, if one is.
    ///
    /// A modal is not a place in the graph, and that is why it once stood
    /// outside this table: its keys were matched beside it, and the README
    /// listed them in a table of its own, written by hand — the drift the
    /// table is built against. In here it is one more fact about where the
    /// keyboard stands, and a strong one: every editor row asks for `None`, so
    /// a dialog's rows are the only ones alive while it is open, in the panel
    /// as in the dispatch.
    ///
    /// `ModalKind` rather than the phase itself, for the reason `Where` has no
    /// ids: no predicate wants the values typed so far or which row is lit,
    /// only which dialog this is.
    pub modal: crate::ModalKind,
    /// What kind of place the caret addresses.
    pub here: Where,
    /// `Alt` is down, so the six navigation keys read the wiring rather than
    /// walk the grid.
    pub aiming: bool,
    /// Nothing has been typed into the prompt yet, which is what leaves
    /// `Space` and `Return` free to still mean room.
    pub prompt_empty: bool,
    /// A row of the suggestion list is standing lit, so `Return` has something
    /// to commit.
    pub highlighted: bool,
    /// The prompt's cursor is inside a string that has not been closed.
    pub in_quote: bool,
    /// The pointer is dragging an edge out of an anchor.
    pub drafting: bool,
    /// The graph may only be read: the camera's `Explore` mode has the mouse,
    /// and with it the editing.
    ///
    /// In here rather than tested by the caller, so that the panel and the
    /// dispatch stop offering the same keys at the same moment. A guard that
    /// only refused would leave the list advertising an `i` that does nothing.
    pub read_only: bool,
    /// The last shove was put back for the Z order alone, and the same key
    /// once more forces it (`crate::ArmedShove`).
    pub force_armed: bool,
}

/// `InsertTarget` with the identities taken out.
///
/// No predicate has ever wanted to know *which* anchor or *which* node, only
/// what kind of place this is — and an id in here would drag a clone of the
/// graph's naming into a struct that is rebuilt every frame.
#[derive(Clone, PartialEq, Eq)]
pub enum Where {
    /// A cell that names nothing: the prompt offers node kinds to build.
    Create,
    /// An anchor, where the one thing to do is draw an edge.
    ///
    /// `output` is carried because it decides what `Alt` and `j`/`k` mean
    /// together: an output may feed many consumers and so there is a choice to
    /// make between them, while an input is fed by at most one and there is
    /// not.
    Connect { output: bool },
    /// A cell that stands for a property of the node already there.
    Edit(crate::EditTarget),
}

/// Ask the editor where it is standing.
///
/// `aiming` and `drafting` come from the caller rather than from a resource of
/// their own, because the two systems that own them read them from
/// `ButtonInput` and from `DraftState` respectively, and asking twice is how
/// the two answers start to differ. `modal` likewise: every caller already
/// holds the `EvalState` it is read from, for `mode_now`.
#[allow(clippy::too_many_arguments)]
pub fn context(
    mode: crate::EditorMode,
    modal: crate::ModalKind,
    state: &crate::GraphState,
    pick: &crate::PickState,
    prompt: &crate::InsertPrompt,
    draft: &crate::DraftState,
    aiming: bool,
    read_only: bool,
) -> Context {
    let here = match crate::insert_target(state, pick) {
        crate::InsertTarget::Create => Where::Create,
        crate::InsertTarget::Edit(_, property) => Where::Edit(property),
        // The cheap question `open_caret_draft` already asks, and deliberately
        // not `flattened_graph`, which `handle_edge_hop_keys` builds for its
        // own reach: that walks every scope, and this runs every frame.
        crate::InsertTarget::Connect(anchor) => Where::Connect {
            output: state
                .root_graph()
                .try_layout_anchor(&anchor)
                .is_some_and(|layout_anchor| {
                    matches!(layout_anchor.anchor, crate::model::anchor::EAnchor::Output)
                }),
        },
    };
    Context {
        mode,
        modal,
        here,
        aiming,
        prompt_empty: prompt.text.is_empty(),
        highlighted: prompt.selected.is_some(),
        in_quote: crate::in_open_quote(&prompt.text),
        drafting: draft.pointer_active(),
        read_only,
        force_armed: pick.armed_shove.is_some(),
    }
}

// ── The table ───────────────────────────────────────────────────────────────

/// Which kind of thing a binding does, and with it the order the bar groups
/// them in. Groups are drawn in declaration order and separated by a rule, so
/// this enum is also the layout.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    Move,
    Wire,
    Build,
    Text,
    /// Moving a run along. After the editing groups and before `Mode`, so
    /// that in EVALUATE the steps stand between the movement keys above them
    /// and the `Escape` that ends the run below them.
    Run,
    /// Answering a modal. Never beside another group — a dialog's rows are the
    /// only ones alive while it stands — so its place in the order only says
    /// where the README lists it.
    Dialog,
    Mode,
    Pointer,
}

/// The modifiers no `KeyboardInput` message carries, so they come from
/// `ButtonInput` and travel beside the key.
///
/// `Alt` is absent: it does not pick between meanings of a key the way these
/// two do, it hands the whole keyboard to another system, and that is a fact
/// about the `Context` rather than about the keystroke.
#[derive(Clone, Copy)]
pub struct Mods {
    pub shift: bool,
    pub ctrl: bool,
}

/// What a key does, named once so that the arm which does it cannot be reached
/// by a key the table does not list.
///
/// Deliberately coarse: `CaretStep` does not say which way and `AimDraft` does
/// not say at what. Which way is `caret_delta`'s answer and has been since
/// before this table existed — it is shared by every system that moves
/// anything, which is the same single-source property this enum is for, reached
/// by a shorter road. An `Action` per direction would be that answer written
/// twice.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Leave INSERT, drop what was typed, and unmake whatever INSERT had open
    /// — a half-built node, or an edge being drawn by either hand.
    LeaveInsert,
    /// Walk the panel's rows, and the caret with them.
    PanelStep,
    EnterInsert,
    DeleteNode,
    /// Step the caret one cell; `caret_delta` says which way.
    CaretStep,
    /// Shove the node the caret stands on, the same six directions.
    ShoveNode,
    /// Read the wiring rather than walk the grid. What the hop *does* with the
    /// direction is `handle_edge_hop_keys`', and stays there: it is decided
    /// from the anchor, its rows and what admits them, which is graph
    /// reasoning and not a key's meaning.
    Hop,
    /// Re-aim the edge being drawn at another anchor.
    AimDraft,
    /// Draw the aimed edge and go back to the anchor it began at.
    CommitDraft,
    /// Put the struck character into the prompt.
    PromptWrite,
    PromptBackspace,
    PromptDelete,
    PromptLeft,
    PromptRight,
    PromptHome,
    PromptEnd,
    /// Walk the suggestion list by one row, down for `1` and up for `-1`.
    /// `isize` because that is what `step_selection` steps by.
    PromptStep(isize),
    /// Open a cell behind the caret, `+Z`.
    OpenCell,
    /// Open a column, `+X`.
    OpenColumn,
    /// Open a row, `+Y` — or an arm, inside a Match.
    OpenRow,
    /// Build whatever the lit row of the suggestion list names.
    CommitRow,
    /// Begin a run on step 0 — by way of the values modal, where there are
    /// Inputs to answer for — and enter EVALUATE with it. `▶` on an idle graph.
    EnterEvaluate,
    /// Reach the end of the run, beginning one first if none is going. `▶▌`,
    /// which means the same thing on both sides of the mode switch, and so
    /// does this: `Shift+e` from NORMAL and `Ctrl+Shift+l` inside EVALUATE
    /// resolve to it alike.
    RunToEnd,
    /// One step on. `▶` while running.
    StepNext,
    /// One step back. `◀`.
    StepBack,
    /// Back to step 0, the run kept: what `Ctrl+Shift+l` is to `Ctrl+l`, this
    /// is to `Ctrl+h`. No button has it.
    StepToStart,
    /// End the run and go back to NORMAL. `■`.
    LeaveEvaluate,
    /// Walk the values modal's fields; `Shift` says which way, as it does for
    /// `PanelStep`.
    FieldStep,
    /// Answer the values modal with what is typed. Its `Evaluate` button.
    SubmitValues,
    /// Close the dialog and change nothing: `Cancel`, or the error's `OK`.
    CloseModal,
    /// Throw the graph away and start over. The New question's `Discard`.
    DiscardGraph,
    /// Light the next row of the Examples list, down for `1` and up for `-1`.
    ExampleStep(isize),
    /// Load the example whose row is lit — what clicking that row does.
    LoadExample,
}

/// One key, what it does, and where it is alive.
///
/// A binding whose condition cannot be written down is a binding nobody can
/// find, so `when` is not optional and there is no row that is always shown
/// "for reference".
pub struct Binding {
    /// What is struck, spelled the way a keyboard spells it.
    pub keys: &'static str,
    /// One line, saying what the key *does* — not what it is.
    ///
    /// `&'static str` and not a format string, which rules out naming the
    /// property an `Edit` row acts on ("the input's name", "the cast"). That
    /// is deliberate: `place` names it in the heading, two words to the left,
    /// and a second place to say it is a second place to keep it true.
    pub says: &'static str,
    pub group: Group,
    pub when: fn(&Context) -> bool,
    /// Which action the struck key resolves to on this row, if it is one of
    /// the keys this row is about.
    ///
    /// A function rather than a plain `Action`, so that one row may stand for
    /// several keys that do different things — `Home` and `End` are one line
    /// to read and two things to do. The rows that act on no key at all answer
    /// `None` always: the pointer's, and the held `Alt` that only announces
    /// the layer the keys below it belong to.
    pub acts: fn(&bevy::input::keyboard::Key, Mods) -> Option<Action>,
    /// A held key auto-repeats. Rows that make room, delete, or commit must
    /// fire once per press; typing must not.
    pub once: bool,
}

// The predicates, named rather than written as closures at each row. A table
// of thirty closures is a table nobody proof-reads.

/// No dialog stands over the editor, so the keys are the editor's.
///
/// Every editor predicate below is built on one that asks this — `walks`,
/// `normal`, `evaluating`, `insert`, `paneled`, and the pointer's three roots,
/// with `orbiting` the one exception and saying why — so that while a modal is
/// open its rows are the only keys alive. That is
/// what lets the dialog rows reuse `Return`, `Escape`, `Tab` and `j k` without
/// a word about the order they stand in.
fn editor(c: &Context) -> bool {
    c.modal == crate::ModalKind::None
}

/// One of the two modes in which the caret walks the graph rather than writes
/// into it: NORMAL, and EVALUATE, which is NORMAL with the edits taken away
/// and a run put in their place.
fn walks(c: &Context) -> bool {
    editor(c)
        && matches!(
            c.mode,
            crate::EditorMode::Normal | crate::EditorMode::Evaluate
        )
}

fn normal(c: &Context) -> bool {
    editor(c) && c.mode == crate::EditorMode::Normal && !c.aiming
}

/// NORMAL or EVALUATE, with the keyboard on the grid rather than the wiring.
///
/// What the movement rows ask, so that a run can be looked at from wherever
/// the caret is taken: the values stand on the nodes, and the keys that reach
/// a node are the same keys whether the graph is being built or run.
fn looking(c: &Context) -> bool {
    walks(c) && !c.aiming
}

/// NORMAL, and the graph is there to be changed.
///
/// The split is between walking and writing: `looking` keeps the four
/// movement keys and `Tab`, which read the graph and move the caret; this
/// carries the three that alter it — `i`, `Delete`, and the shove, which is a
/// move of a node and not of the caret. EVALUATE has none of them, which is
/// what frees `Ctrl` for the steps.
fn editing(c: &Context) -> bool {
    normal(c) && !c.read_only
}

/// A shove was just refused for the Z order, and pressing it again forces it.
fn force_armed(c: &Context) -> bool {
    editing(c) && c.force_armed
}

/// EVALUATE, with the keyboard on the grid.
///
/// Not under `Alt`, for the reason every NORMAL row steps aside for it: the
/// held key hands the six directions to the wiring, and the panel shows that
/// layer alone. `Ctrl+Alt+h` hops, the way `Alt+h` does.
fn evaluating(c: &Context) -> bool {
    editor(c) && c.mode == crate::EditorMode::Evaluate && !c.aiming
}

/// `Alt` is down and the caret is reading the wiring — in either of the modes
/// that walk, since following an edge changes nothing.
fn walking(c: &Context) -> bool {
    walks(c) && c.aiming
}

fn on_anchor(c: &Context) -> bool {
    matches!(c.here, Where::Connect { .. })
}

fn walking_input(c: &Context) -> bool {
    walking(c) && matches!(c.here, Where::Connect { output: false })
}

fn walking_output(c: &Context) -> bool {
    walking(c) && matches!(c.here, Where::Connect { output: true })
}

fn walking_anchor(c: &Context) -> bool {
    walking(c) && on_anchor(c)
}

fn walking_open(c: &Context) -> bool {
    walking(c) && !on_anchor(c)
}

/// INSERT, which the read-only mode cannot be in — the switch to it leaves
/// INSERT on the way. The condition is here anyway: one line covers every
/// INSERT row at once, and a mode that cannot be entered is cheaper to state
/// than to rely on.
fn insert(c: &Context) -> bool {
    editor(c) && c.mode == crate::EditorMode::Insert && !c.read_only
}

/// INSERT on an anchor: the prompt offers nothing and the keys aim an edge.
fn insert_wire(c: &Context) -> bool {
    insert(c) && on_anchor(c)
}

/// INSERT where something can be built: an empty cell, or a hole in a node.
fn insert_build(c: &Context) -> bool {
    insert(c) && matches!(c.here, Where::Create)
}

/// INSERT on a cell that stands for a property already there.
fn insert_edit(c: &Context) -> bool {
    insert(c) && matches!(c.here, Where::Edit(_))
}

/// INSERT wherever the prompt is taking text — which is everywhere but an
/// anchor.
fn insert_text(c: &Context) -> bool {
    insert(c) && !on_anchor(c)
}

/// The room-makers: only on a create prompt, and only while nothing is typed.
fn making_room(c: &Context) -> bool {
    insert_build(c) && c.prompt_empty
}

/// `Return`'s half of the room-makers, which asks one thing more than
/// `Space`'s: that no row stand lit. A highlight — typed to or walked to —
/// takes `Return` for the commit, and that is what a highlight means. `Space`
/// has no such rival and so carries no such condition.
fn opening_slab(c: &Context) -> bool {
    making_room(c) && !c.highlighted
}

fn committable(c: &Context) -> bool {
    insert_text(c) && c.highlighted
}

fn quoting(c: &Context) -> bool {
    insert_text(c) && !c.prompt_empty && c.in_quote
}

/// Wherever the editor panel stands: NORMAL and INSERT, not EVALUATE. A run
/// hides the panel (`sync_editor_panel`), and `Tab` walking rows nobody can
/// see would move the caret by a rule nobody can see either.
fn paneled(c: &Context) -> bool {
    editor(c) && c.mode != crate::EditorMode::Evaluate
}

/// The pointer's own rows, wherever a drag is not already under way.
///
/// It used to ask for NORMAL as well, and that was never true of the editor —
/// clicking, dragging an anchor and orbiting all work in INSERT. It was true
/// of the bar this list used to live in, where a mouse row took the place of a
/// key row. The panel has a column of its own for them, so the condition can
/// go back to being about the pointer.
fn pointing(c: &Context) -> bool {
    editor(c) && !c.drafting
}

/// The pointer, where it may also change something.
fn pointing_editing(c: &Context) -> bool {
    pointing(c) && !c.read_only
}

/// The pointer, where it may draw an edge: not in EVALUATE, which takes the
/// edits away from the mouse as it does from the keyboard. The wheel and the
/// `Ctrl`-orbit stay, because neither changes the graph — they only look.
fn pointing_wiring(c: &Context) -> bool {
    pointing_editing(c) && c.mode != crate::EditorMode::Evaluate
}

/// `Ctrl` lends the mouse to the camera — and that holds under a dialog too:
/// `camera::orbit_input` does not step aside for one, so this row is the one
/// pointer row in the editor's half that does not ask `editor`. A row that went
/// away while the gesture kept working would be the panel saying less than the
/// truth.
fn orbiting(c: &Context) -> bool {
    !c.drafting && !c.read_only
}

/// The camera has the mouse outright, so the gestures need no modifier.
fn steering(c: &Context) -> bool {
    editor(c) && c.read_only
}

fn dragging(c: &Context) -> bool {
    editor(c) && c.drafting
}

/// The values modal, on the way into a run.
fn in_values(c: &Context) -> bool {
    c.modal == crate::ModalKind::InputPrompt
}

/// The error modal, on the way out of one.
fn in_error(c: &Context) -> bool {
    c.modal == crate::ModalKind::Error
}

/// The New question, either answer.
fn asking_new(c: &Context) -> bool {
    c.modal == crate::ModalKind::ConfirmNew
}

/// The New question, where its yes may be given. The switch to `Explore`
/// closes the dialog, so a read-only context here is one that cannot happen —
/// but `handle_confirm_new_button` refuses it anyway, and the row that would
/// do the same must not stand there promising otherwise.
fn discarding(c: &Context) -> bool {
    asking_new(c) && !c.read_only
}

/// The Examples list.
fn in_examples(c: &Context) -> bool {
    c.modal == crate::ModalKind::Examples
}

/// The Examples list, where a row may be loaded — under the refusal
/// `discarding` states, for the same reason: loading discards.
fn loading(c: &Context) -> bool {
    in_examples(c) && !c.read_only
}

/// Any dialog at all, for the pointer's one row there.
fn in_dialog(c: &Context) -> bool {
    !editor(c)
}

// The key matchers. Each says which action *its own row's* keys resolve to,
// and `None` for everything else — including for a key another row claims.

/// The vim letter a key stands for, or the arrow that folds onto the same one.
/// `main.rs` owns it because the caret and the draft have always shared it;
/// this asks the same question rather than a second one.
fn nav(key: &bevy::input::keyboard::Key) -> Option<char> {
    crate::nav_letter(key)
}

fn character(key: &bevy::input::keyboard::Key) -> Option<&str> {
    match key {
        // A single press can carry more than one character when a dead key
        // resolves; a control character is not something to write down.
        bevy::input::keyboard::Key::Character(s)
            if !s.is_empty() && !s.chars().any(|c| c.is_control()) =>
        {
            Some(s.as_str())
        }
        _ => None,
    }
}

fn is(key: &bevy::input::keyboard::Key, want: &bevy::input::keyboard::Key) -> bool {
    key == want
}

/// Rows that are a readout and not a binding: the pointer's, and the held
/// `Alt`, which only announces the layer the six keys under it belong to.
fn act_none(_: &bevy::input::keyboard::Key, _: Mods) -> Option<Action> {
    None
}

fn act_caret_depth(key: &bevy::input::keyboard::Key, m: Mods) -> Option<Action> {
    (!m.ctrl && matches!(nav(key), Some('h' | 'l'))).then_some(Action::CaretStep)
}

fn act_caret_column(key: &bevy::input::keyboard::Key, m: Mods) -> Option<Action> {
    (!m.ctrl && !m.shift && matches!(nav(key), Some('j' | 'k'))).then_some(Action::CaretStep)
}

fn act_caret_row(key: &bevy::input::keyboard::Key, m: Mods) -> Option<Action> {
    (!m.ctrl && m.shift && matches!(nav(key), Some('j' | 'k'))).then_some(Action::CaretStep)
}

fn act_shove(key: &bevy::input::keyboard::Key, m: Mods) -> Option<Action> {
    (m.ctrl && nav(key).is_some()).then_some(Action::ShoveNode)
}

fn act_panel_step(key: &bevy::input::keyboard::Key, _: Mods) -> Option<Action> {
    is(key, &bevy::input::keyboard::Key::Tab).then_some(Action::PanelStep)
}

/// Every direction, on every one of the four `Alt` rows.
///
/// Wider than the row it sits on reads, on purpose: which of `h`, `l`, `j`,
/// `k` means what under `Alt` is settled a hundred lines into
/// `handle_edge_hop_keys`, from the anchor and its rows. This gate says only
/// that the keyboard is the wiring's right now — narrowing it here would be
/// this table quietly deciding something it cannot see.
fn act_hop(key: &bevy::input::keyboard::Key, _: Mods) -> Option<Action> {
    nav(key).map(|_| Action::Hop)
}

fn act_aim(key: &bevy::input::keyboard::Key, _: Mods) -> Option<Action> {
    nav(key).map(|_| Action::AimDraft)
}

fn act_commit_draft(key: &bevy::input::keyboard::Key, _: Mods) -> Option<Action> {
    is(key, &bevy::input::keyboard::Key::Enter).then_some(Action::CommitDraft)
}

fn act_enter_insert(key: &bevy::input::keyboard::Key, _: Mods) -> Option<Action> {
    (character(key) == Some("i")).then_some(Action::EnterInsert)
}

fn act_delete_node(key: &bevy::input::keyboard::Key, _: Mods) -> Option<Action> {
    is(key, &bevy::input::keyboard::Key::Delete).then_some(Action::DeleteNode)
}

fn act_type(key: &bevy::input::keyboard::Key, _: Mods) -> Option<Action> {
    character(key).map(|_| Action::PromptWrite)
}

/// The space bar where it is a character and not a room-maker.
fn act_space_writes(key: &bevy::input::keyboard::Key, _: Mods) -> Option<Action> {
    is(key, &bevy::input::keyboard::Key::Space).then_some(Action::PromptWrite)
}

fn act_open_cell(key: &bevy::input::keyboard::Key, _: Mods) -> Option<Action> {
    is(key, &bevy::input::keyboard::Key::Space).then_some(Action::OpenCell)
}

fn act_open_column(key: &bevy::input::keyboard::Key, m: Mods) -> Option<Action> {
    (!m.shift && is(key, &bevy::input::keyboard::Key::Enter)).then_some(Action::OpenColumn)
}

fn act_open_row(key: &bevy::input::keyboard::Key, m: Mods) -> Option<Action> {
    (m.shift && is(key, &bevy::input::keyboard::Key::Enter)).then_some(Action::OpenRow)
}

fn act_commit_row(key: &bevy::input::keyboard::Key, _: Mods) -> Option<Action> {
    is(key, &bevy::input::keyboard::Key::Enter).then_some(Action::CommitRow)
}

fn act_walk_list(key: &bevy::input::keyboard::Key, _: Mods) -> Option<Action> {
    match key {
        bevy::input::keyboard::Key::ArrowDown => Some(Action::PromptStep(1)),
        bevy::input::keyboard::Key::ArrowUp => Some(Action::PromptStep(-1)),
        _ => None,
    }
}

/// One line to read, four things to do — which is what `acts` being a function
/// is for.
fn act_cursor(key: &bevy::input::keyboard::Key, _: Mods) -> Option<Action> {
    match key {
        bevy::input::keyboard::Key::ArrowLeft => Some(Action::PromptLeft),
        bevy::input::keyboard::Key::ArrowRight => Some(Action::PromptRight),
        bevy::input::keyboard::Key::Home => Some(Action::PromptHome),
        bevy::input::keyboard::Key::End => Some(Action::PromptEnd),
        _ => None,
    }
}

fn act_backspace(key: &bevy::input::keyboard::Key, _: Mods) -> Option<Action> {
    is(key, &bevy::input::keyboard::Key::Backspace).then_some(Action::PromptBackspace)
}

fn act_forward_delete(key: &bevy::input::keyboard::Key, _: Mods) -> Option<Action> {
    is(key, &bevy::input::keyboard::Key::Delete).then_some(Action::PromptDelete)
}

fn act_leave(key: &bevy::input::keyboard::Key, _: Mods) -> Option<Action> {
    is(key, &bevy::input::keyboard::Key::Escape).then_some(Action::LeaveInsert)
}

/// `e`, and only the lowercase one: `Shift` is the next row's. Not under
/// `Ctrl` either, so that a `Ctrl+e` the browser or the desktop wants for
/// itself does not start a run on the way past.
fn act_enter_evaluate(key: &bevy::input::keyboard::Key, m: Mods) -> Option<Action> {
    (!m.ctrl && character(key) == Some("e")).then_some(Action::EnterEvaluate)
}

/// `Shift+e`. Shift reports the uppercase letter, so that is what is asked
/// for — and a Caps Lock `E` is therefore this row too, which is the same
/// letter struck the same way.
fn act_full_evaluate(key: &bevy::input::keyboard::Key, m: Mods) -> Option<Action> {
    (!m.ctrl && character(key) == Some("E")).then_some(Action::RunToEnd)
}

/// `Ctrl+h` and `Ctrl+l`, and the arrows that fold onto them: along the
/// evaluation order, which is the axis `h` and `l` already walk in space.
fn act_step(key: &bevy::input::keyboard::Key, m: Mods) -> Option<Action> {
    if !m.ctrl || m.shift {
        return None;
    }
    match nav(key) {
        Some('l') => Some(Action::StepNext),
        Some('h') => Some(Action::StepBack),
        _ => None,
    }
}

/// `Ctrl+Shift+h` and `Ctrl+Shift+l`: all the way, either way.
fn act_step_far(key: &bevy::input::keyboard::Key, m: Mods) -> Option<Action> {
    if !m.ctrl || !m.shift {
        return None;
    }
    match nav(key) {
        Some('l') => Some(Action::RunToEnd),
        Some('h') => Some(Action::StepToStart),
        _ => None,
    }
}

fn act_leave_evaluate(key: &bevy::input::keyboard::Key, _: Mods) -> Option<Action> {
    is(key, &bevy::input::keyboard::Key::Escape).then_some(Action::LeaveEvaluate)
}

fn act_field_step(key: &bevy::input::keyboard::Key, _: Mods) -> Option<Action> {
    is(key, &bevy::input::keyboard::Key::Tab).then_some(Action::FieldStep)
}

fn act_submit_values(key: &bevy::input::keyboard::Key, _: Mods) -> Option<Action> {
    is(key, &bevy::input::keyboard::Key::Enter).then_some(Action::SubmitValues)
}

fn act_close(key: &bevy::input::keyboard::Key, _: Mods) -> Option<Action> {
    is(key, &bevy::input::keyboard::Key::Escape).then_some(Action::CloseModal)
}

/// The error modal has one button and so one answer, and both keys give it.
fn act_close_either(key: &bevy::input::keyboard::Key, _: Mods) -> Option<Action> {
    matches!(
        key,
        bevy::input::keyboard::Key::Enter | bevy::input::keyboard::Key::Escape
    )
    .then_some(Action::CloseModal)
}

fn act_discard(key: &bevy::input::keyboard::Key, _: Mods) -> Option<Action> {
    is(key, &bevy::input::keyboard::Key::Enter).then_some(Action::DiscardGraph)
}

/// `j` and `k`, and the arrows that fold onto them, down and up the list the
/// way they step a column down and up the grid. Not under `Ctrl`, which means
/// a shove everywhere else and has nothing to shove here.
fn act_example_step(key: &bevy::input::keyboard::Key, m: Mods) -> Option<Action> {
    if m.ctrl {
        return None;
    }
    match nav(key) {
        Some('j') => Some(Action::ExampleStep(1)),
        Some('k') => Some(Action::ExampleStep(-1)),
        _ => None,
    }
}

fn act_load_example(key: &bevy::input::keyboard::Key, _: Mods) -> Option<Action> {
    is(key, &bevy::input::keyboard::Key::Enter).then_some(Action::LoadExample)
}

/// Everything the keyboard and the pointer mean, in the order the question is
/// asked. See the module doc: the order is load-bearing.
pub static BINDINGS: &[Binding] = &[
    // ── Walking the grid ──
    Binding {
        keys: "h l  \u{2190}\u{2192}",
        says: "step along the evaluation",
        group: Group::Move,
        when: looking,
        acts: act_caret_depth,
        once: true,
    },
    Binding {
        keys: "j k  \u{2191}\u{2193}",
        says: "step to the next column",
        group: Group::Move,
        when: looking,
        acts: act_caret_column,
        once: true,
    },
    Binding {
        keys: "Shift+jk \u{2191}\u{2193}",
        says: "step to the next row",
        group: Group::Move,
        when: looking,
        acts: act_caret_row,
        once: true,
    },
    Binding {
        keys: "Ctrl+hjkl \u{2190}\u{2192}\u{2191}\u{2193}",
        says: "shove the node the caret is on",
        group: Group::Move,
        when: editing,
        acts: act_shove,
        once: true,
    },
    // A readout and not a binding of its own: the key is the shove's, and
    // whether it forces is `handle_arrow_keys`' to tell from the armed shove.
    // What this row is for is that the refusal is not silent — the shove that
    // did nothing is the one this line appears after.
    Binding {
        keys: "Ctrl+same again",
        says: "force the shove \u{2014} its consumers go back with it",
        group: Group::Move,
        when: force_armed,
        acts: act_none,
        once: true,
    },
    // The two refusals no press gets past are not here: the table lists keys,
    // and there is no key to list for them. They are said as notices above the
    // run panel instead (`crate::Notices`).
    Binding {
        keys: "Tab, Shift+Tab",
        says: "walk the panel's rows, caret too",
        group: Group::Move,
        when: paneled,
        acts: act_panel_step,
        once: true,
    },
    // ── Walking the wiring ──
    Binding {
        keys: "Alt",
        says: "light the strand the next hop takes",
        group: Group::Wire,
        when: looking,
        acts: act_none,
        once: false,
    },
    Binding {
        keys: "Alt+h l \u{2190}\u{2192}",
        says: "hop across an edge, or through a node",
        group: Group::Wire,
        when: walking_anchor,
        acts: act_hop,
        once: true,
    },
    Binding {
        keys: "Alt+Shift+jk \u{2191}\u{2193}",
        says: "choose which of its edges to take",
        group: Group::Wire,
        when: walking_output,
        acts: act_hop,
        once: true,
    },
    Binding {
        keys: "Alt+j k \u{2191}\u{2193}",
        says: "step between this call's inputs",
        group: Group::Wire,
        when: walking_input,
        acts: act_hop,
        once: true,
    },
    Binding {
        keys: "Alt+hjkl \u{2190}\u{2192}\u{2191}\u{2193}",
        says: "reach the nearest anchor that way",
        group: Group::Wire,
        when: walking_open,
        acts: act_hop,
        once: true,
    },
    // ── Aiming an edge ──
    Binding {
        keys: "hjkl \u{2190}\u{2192}\u{2191}\u{2193}",
        says: "aim the edge at another anchor",
        group: Group::Wire,
        when: insert_wire,
        acts: act_aim,
        once: true,
    },
    Binding {
        keys: "Shift+jk \u{2191}\u{2193}",
        says: "aim it up and down",
        group: Group::Wire,
        when: insert_wire,
        acts: act_aim,
        once: true,
    },
    Binding {
        keys: "Return",
        says: "draw the edge, and go back to it",
        group: Group::Wire,
        when: insert_wire,
        acts: act_commit_draft,
        once: true,
    },
    // ── Building ──
    Binding {
        keys: "i",
        says: "build, wire or edit what is here",
        group: Group::Mode,
        when: editing,
        // Not `once`: the arm flips the mode and falls through to the rest of
        // the batch, so a repeat resolves against an INSERT context and lands
        // in the prompt as the letter it is.
        acts: act_enter_insert,
        once: false,
    },
    Binding {
        keys: "Delete",
        says: "take this node out, its edges too",
        group: Group::Build,
        when: editing,
        acts: act_delete_node,
        once: true,
    },
    Binding {
        keys: "type",
        says: "name what to build here",
        group: Group::Build,
        when: insert_build,
        acts: act_type,
        once: false,
    },
    Binding {
        keys: "type",
        says: "write this cell's value",
        group: Group::Build,
        when: insert_edit,
        acts: act_type,
        once: false,
    },
    // The room-makers stand above the commit row on purpose: while nothing is
    // typed there is nothing to commit, and `Return` is the editor's newline.
    //
    // `Space` and `Return` do not carry the same condition, and that asymmetry
    // is the old code's, kept exactly: the space bar asks only for an empty
    // create prompt, while `Return` also asks that no row stand lit — a
    // highlight takes `Return` for the commit below, and takes nothing from
    // `Space`.
    Binding {
        keys: "Space",
        says: "open a cell behind the caret",
        group: Group::Build,
        when: making_room,
        acts: act_open_cell,
        once: true,
    },
    Binding {
        keys: "Return",
        says: "open a column (X)",
        group: Group::Build,
        when: opening_slab,
        acts: act_open_column,
        once: true,
    },
    Binding {
        keys: "Shift+Return",
        says: "open a row (Y)",
        group: Group::Build,
        when: opening_slab,
        acts: act_open_row,
        once: true,
    },
    Binding {
        keys: "Return",
        says: "build the highlighted row",
        group: Group::Build,
        when: committable,
        acts: act_commit_row,
        once: true,
    },
    // ── The prompt ──
    Binding {
        keys: "\u{2191}\u{2193}",
        says: "walk the suggestion list",
        group: Group::Text,
        when: insert_text,
        acts: act_walk_list,
        once: false,
    },
    // Above the plain space, because a quote is the narrower case. The two
    // cannot both be live anyway — this needs a non-empty text and the
    // room-maker an empty one — but the order says which would win if a third
    // ever sat between them.
    Binding {
        keys: "Space",
        says: "a space, inside the string it is in",
        group: Group::Text,
        when: quoting,
        acts: act_space_writes,
        once: false,
    },
    Binding {
        keys: "Space",
        says: "a space \u{2014} there is no room to make",
        group: Group::Text,
        when: insert_edit,
        acts: act_space_writes,
        once: false,
    },
    Binding {
        keys: "\u{2190}\u{2192} Home End",
        says: "move the text cursor",
        group: Group::Text,
        when: insert_text,
        acts: act_cursor,
        once: false,
    },
    Binding {
        keys: "Backspace",
        says: "rub out behind the cursor",
        group: Group::Text,
        when: insert_text,
        acts: act_backspace,
        once: false,
    },
    Binding {
        keys: "Delete",
        says: "rub out ahead of it",
        group: Group::Text,
        when: insert_text,
        acts: act_forward_delete,
        once: false,
    },
    // ── Evaluating ──
    //
    // `e` and `i` are the two ways out of NORMAL, and both are `Group::Mode`.
    // Unlike `i`, these are `once`: the arm does not fall through into a
    // context where a repeat would mean something else, it opens the values
    // modal or begins the run, and a second run begun by a held key would be
    // the first one thrown away.
    //
    // `normal` and not `editing`: a run reads the graph and does not change
    // it, so the read-only camera may start one as well.
    Binding {
        keys: "e",
        says: "evaluate, one step at a time",
        group: Group::Mode,
        when: normal,
        acts: act_enter_evaluate,
        once: true,
    },
    Binding {
        keys: "Shift+e",
        says: "evaluate, all the way to the end",
        group: Group::Mode,
        when: normal,
        acts: act_full_evaluate,
        once: true,
    },
    // `Ctrl` is the shove's in NORMAL and is free here, because EVALUATE has
    // no shove. So the same key that moves a node in space moves the run in
    // time, and the plain `h l` above keep walking the caret.
    //
    // The far rows above the near ones, most-specific first, though the
    // matchers would tell them apart by `Shift` in either order.
    Binding {
        keys: "Ctrl+Shift+l \u{2192}",
        says: "run to the end",
        group: Group::Run,
        when: evaluating,
        acts: act_step_far,
        once: true,
    },
    Binding {
        keys: "Ctrl+Shift+h \u{2190}",
        says: "back to step 0",
        group: Group::Run,
        when: evaluating,
        acts: act_step_far,
        once: true,
    },
    // Not `once`: holding the key scrubs through the run, the way holding `l`
    // walks the caret.
    Binding {
        keys: "Ctrl+l \u{2192}",
        says: "take the next step",
        group: Group::Run,
        when: evaluating,
        acts: act_step,
        once: false,
    },
    Binding {
        keys: "Ctrl+h \u{2190}",
        says: "take the last step back",
        group: Group::Run,
        when: evaluating,
        acts: act_step,
        once: false,
    },
    // ── Leaving ──
    Binding {
        keys: "Escape",
        says: "end the run, back to NORMAL",
        group: Group::Mode,
        when: evaluating,
        acts: act_leave_evaluate,
        once: true,
    },
    Binding {
        keys: "Escape",
        says: "let the edge go, and leave INSERT",
        group: Group::Mode,
        when: insert_wire,
        acts: act_leave,
        once: false,
    },
    Binding {
        keys: "Escape",
        says: "leave INSERT, drop what was typed",
        group: Group::Mode,
        when: insert_text,
        acts: act_leave,
        once: false,
    },
    // NORMAL's one Escape, and the reason it is a row rather than an oversight:
    // `leave_insert_mode` unmakes the *pointer's* draft too, and a pointer
    // draft is drawn in NORMAL. Without this the mouse would have only the
    // right button to take it back, and the doc on that function promises
    // Escape may overrule a held one.
    Binding {
        keys: "Escape",
        says: "let the edge go",
        group: Group::Mode,
        when: dragging,
        acts: act_leave,
        once: false,
    },
    // ── The dialogs ──
    //
    // `handle_modal_keys`' rows, and alive only while their dialog stands —
    // every row above asks `editor`, so none of them is. Which is what makes
    // the order here free: no row above can take a key from one below.
    //
    // Every one but the list's step is `once`. A held `Return` that answered
    // the values modal would answer the error modal behind it as well, and a
    // held `Return` on New would discard the graph and then open nothing — the
    // repeat would be a second answer to a question asked once.
    Binding {
        keys: "Tab, Shift+Tab",
        says: "go to the next field, or the one before",
        group: Group::Dialog,
        when: in_values,
        acts: act_field_step,
        once: true,
    },
    Binding {
        keys: "Return",
        says: "evaluate with these values",
        group: Group::Dialog,
        when: in_values,
        acts: act_submit_values,
        once: true,
    },
    Binding {
        keys: "Escape",
        says: "cancel the run",
        group: Group::Dialog,
        when: in_values,
        acts: act_close,
        once: true,
    },
    Binding {
        keys: "Return, Escape",
        says: "close it",
        group: Group::Dialog,
        when: in_error,
        acts: act_close_either,
        once: true,
    },
    Binding {
        keys: "Return",
        says: "discard the graph and start over",
        group: Group::Dialog,
        when: discarding,
        acts: act_discard,
        once: true,
    },
    Binding {
        keys: "Escape",
        says: "keep the graph",
        group: Group::Dialog,
        when: asking_new,
        acts: act_close,
        once: true,
    },
    // Not `once`: a held `j` runs down the list, the way a held `↓` runs down
    // the suggestion list.
    Binding {
        keys: "j k  \u{2191}\u{2193}",
        says: "light the next example, or the one before",
        group: Group::Dialog,
        when: in_examples,
        acts: act_example_step,
        once: false,
    },
    Binding {
        keys: "Return",
        says: "load it, in place of the graph",
        group: Group::Dialog,
        when: loading,
        acts: act_load_example,
        once: true,
    },
    Binding {
        keys: "Escape",
        says: "close the list, keep the graph",
        group: Group::Dialog,
        when: in_examples,
        acts: act_close,
        once: true,
    },
    // ── The pointer ──
    //
    // In the same table as everything else, and with conditions of its own, so
    // that retiring the Controls modal cost none of what it used to say. What
    // it did lose is the listing of all five at once — which is the point: a
    // drag that is under way has two answers, and the others are noise while
    // it is.
    Binding {
        keys: "Release",
        says: "draw it where it points",
        group: Group::Pointer,
        when: dragging,
        acts: act_none,
        once: false,
    },
    Binding {
        keys: "Right click",
        says: "cancel the edge being drawn",
        group: Group::Pointer,
        when: dragging,
        acts: act_none,
        once: false,
    },
    Binding {
        keys: "Click",
        says: "put the caret there",
        group: Group::Pointer,
        when: pointing,
        acts: act_none,
        once: false,
    },
    Binding {
        keys: "Drag anchor",
        says: "draw an edge to the nearest",
        group: Group::Pointer,
        when: pointing_wiring,
        acts: act_none,
        once: false,
    },
    // Its own row again. It shared one with the click while the bar had no
    // line to spare, and stepping the pick through what stands behind the
    // cursor is not something a reader guesses from a row about clicking.
    //
    // Gone under read-only, where the wheel is the camera's zoom outright —
    // the row beside it says so, and two rows claiming one wheel would be the
    // drift this table exists to stop.
    Binding {
        keys: "Wheel",
        says: "step the pick deeper behind",
        group: Group::Pointer,
        when: pointing_editing,
        acts: act_none,
        once: false,
    },
    // Two rows for one gesture, because the gesture itself differs: in Edit
    // every mouse button is spoken for and Ctrl is what lends one to the
    // camera, while in Explore the camera has them outright.
    Binding {
        keys: "Drag",
        says: "orbit \u{2014} right pans, wheel zooms",
        group: Group::Pointer,
        when: steering,
        acts: act_none,
        once: false,
    },
    Binding {
        keys: "Ctrl+drag",
        says: "orbit \u{2014} right pans, wheel zooms",
        group: Group::Pointer,
        when: orbiting,
        acts: act_none,
        once: false,
    },
    // The pointer's half of every dialog, and one row for all four: each is a
    // set of buttons, a field or a list of rows, and a click on any of them
    // does what it says on it. Without it the column would stand empty under
    // a dialog, which reads as "the mouse does nothing here".
    Binding {
        keys: "Click",
        says: "press the button, field or row",
        group: Group::Pointer,
        when: in_dialog,
        acts: act_none,
        once: false,
    },
];

// ── Reading the table ───────────────────────────────────────────────────────

/// The bindings alive where the keyboard is standing, in the order the
/// question is asked.
pub fn live(context: &Context) -> impl Iterator<Item = &'static Binding> + '_ {
    BINDINGS
        .iter()
        .filter(move |binding| (binding.when)(context))
}

/// What the struck key does here, and the row that says so.
///
/// The one road from a keystroke to an arm. A key that hits no row cannot act:
/// the arm is reachable only through an `Action`, and an `Action` comes only
/// from here. That is the whole of what this module is for — the bar and the
/// dispatch are not two readings of the bindings that might drift, they are
/// one reading used twice.
///
/// Source order, and first-wins, exactly as the `match` it replaced was. See
/// the module doc.
///
/// The caller still owns two things this cannot know: whether the keyboard is
/// its to read at all (`keyboard_captured`), and whether the message is a
/// repeat — `Binding::once` says whether that matters, but only the message
/// says whether it happened.
pub fn resolve(
    context: &Context,
    key: &bevy::input::keyboard::Key,
    mods: Mods,
) -> Option<(Action, &'static Binding)> {
    BINDINGS
        .iter()
        .filter(|binding| (binding.when)(context))
        .find_map(|binding| (binding.acts)(key, mods).map(|action| (action, binding)))
}

/// What to call this place, given that the mode is already named beside it.
///
/// Only the qualifier, never the mode itself: the pill to the left of this
/// says NORMAL, INSERT or EVALUATE, and a heading that said it a second time
/// would be the editor talking over itself. Blank where the mode alone is the
/// whole answer.
///
/// A dialog comes first, and outranks the caret: while one stands, none of
/// the rows under the heading are about the place the caret is on.
pub fn place(context: &Context) -> &'static str {
    match context.modal {
        crate::ModalKind::None => {}
        crate::ModalKind::InputPrompt => return "give the inputs values",
        crate::ModalKind::Error => return "read what went wrong",
        crate::ModalKind::ConfirmNew => return "start over?",
        crate::ModalKind::Examples => return "choose an example",
    }
    match (context.mode, context.aiming, &context.here) {
        (crate::EditorMode::Normal | crate::EditorMode::Evaluate, true, _) => "walking the wiring",
        (crate::EditorMode::Normal | crate::EditorMode::Evaluate, false, _) => "",
        (crate::EditorMode::Insert, _, Where::Create) => "build",
        (crate::EditorMode::Insert, _, Where::Connect { .. }) => "wire",
        (crate::EditorMode::Insert, _, Where::Edit(property)) => match property {
            crate::EditTarget::InputName => "name the input",
            crate::EditTarget::InputType => "declare the type",
            crate::EditTarget::ConstantValue => "spell the value",
            crate::EditTarget::CastType => "choose what to cast to",
            crate::EditTarget::PatternType => "choose what the arm matches",
            crate::EditTarget::TunnelType => "choose what the tunnel lets through",
        },
    }
}
