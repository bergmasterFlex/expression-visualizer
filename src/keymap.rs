//! Key and pointer bindings as data, read by both the help panel and the key dispatch.
//! A key with no row cannot act: an `Action` comes only from `resolve`.
//! The README key table is generated from `BINDINGS`; keep the two in sync.

// ── Where the keyboard is standing ──────────────────────────────────────────

/// What a `when` predicate may ask. Shift is left out so holding it doesn't rebuild the panel.
#[derive(Clone, PartialEq, Eq)]
pub struct Context {
    pub mode: crate::EditorMode,
    /// The open dialog; every editor row requires `None`.
    pub modal: crate::ModalKind,
    /// What kind of place the caret addresses.
    pub here: Where,
    /// `Alt` is held: the navigation keys follow the wiring.
    pub aiming: bool,
    /// Nothing typed yet, so `Space` and `Return` still make room.
    pub prompt_empty: bool,
    /// A suggestion row is highlighted, so `Return` commits it.
    pub highlighted: bool,
    /// The prompt's cursor is inside a string that has not been closed.
    pub in_quote: bool,
    /// The pointer is dragging an edge out of an anchor.
    pub drafting: bool,
    /// The camera's `Explore` mode has the mouse, so editing is off.
    pub read_only: bool,
    /// The last shove was refused for the Z order; the same key again forces it.
    pub force_armed: bool,
}

/// `InsertTarget` without ids: predicates only ask what kind of place it is.
#[derive(Clone, PartialEq, Eq)]
pub enum Where {
    /// A cell that names nothing: the prompt offers node kinds to build.
    Create,
    /// An anchor; `output` decides what `Alt` + `j`/`k` do.
    Connect { output: bool },
    /// A cell that stands for a property of the node already there.
    Edit(crate::EditTarget),
}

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
        // Cheap lookup; this runs every frame, so no `flattened_graph`.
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

/// Binding category; declaration order is the panel's group order.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    Move,
    Wire,
    Build,
    Text,
    Run,
    Dialog,
    Mode,
    Pointer,
}

/// Modifiers that pick between meanings of a key; `Alt` lives in `Context` instead.
#[derive(Clone, Copy)]
pub struct Mods {
    pub shift: bool,
    pub ctrl: bool,
}

/// What a key does; the only way to reach a dispatch arm. Directions come from `caret_delta`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Leave INSERT, drop the text, and undo a half-built node or edge draft.
    LeaveInsert,
    /// Walk the panel's rows, and the caret with them.
    PanelStep,
    EnterInsert,
    DeleteNode,
    /// Step the caret one cell; `caret_delta` says which way.
    CaretStep,
    /// Shove the node the caret stands on, the same six directions.
    ShoveNode,
    /// Follow the wiring; `handle_edge_hop_keys` interprets the direction.
    Hop,
    /// Re-aim the edge being drawn at another anchor.
    AimDraft,
    /// Draw the aimed edge and go back to the anchor it began at.
    CommitDraft,
    PromptWrite,
    PromptBackspace,
    PromptDelete,
    PromptLeft,
    PromptRight,
    PromptHome,
    PromptEnd,
    /// Walk the suggestion list by one row (`1` down, `-1` up).
    PromptStep(isize),
    /// Open a cell behind the caret, `+Z`.
    OpenCell,
    /// Open a column, `+X`.
    OpenColumn,
    /// Open a row, `+Y` — or an arm, inside a Match.
    OpenRow,
    /// Build whatever the lit row of the suggestion list names.
    CommitRow,
    /// Begin a run at step 0 (via the values modal if there are Inputs) and enter EVALUATE.
    EnterEvaluate,
    /// Run to the end, beginning a run first if none is going.
    RunToEnd,
    /// One step on. `▶` while running.
    StepNext,
    /// One step back. `◀`.
    StepBack,
    /// Back to step 0, keeping the run.
    StepToStart,
    /// End the run and go back to NORMAL. `■`.
    LeaveEvaluate,
    /// Walk the values modal's fields; `Shift` reverses.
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

pub struct Binding {
    pub keys: &'static str,
    pub says: &'static str,
    pub group: Group,
    pub when: fn(&Context) -> bool,
    /// The action the struck key resolves to on this row; `None` for readout-only rows.
    pub acts: fn(&bevy::input::keyboard::Key, Mods) -> Option<Action>,
    /// A held key auto-repeats. Rows that make room, delete, or commit must
    /// fire once per press; typing must not.
    pub once: bool,
}

// ── Predicates ──

/// No dialog is open. Every editor predicate builds on this, except `orbiting`.
fn editor(c: &Context) -> bool {
    c.modal == crate::ModalKind::None
}

/// NORMAL or EVALUATE: the caret walks the graph rather than writing into it.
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

/// NORMAL or EVALUATE, with the keyboard on the grid.
fn looking(c: &Context) -> bool {
    walks(c) && !c.aiming
}

/// NORMAL and not read-only: the graph may be changed.
fn editing(c: &Context) -> bool {
    normal(c) && !c.read_only
}

/// A shove was just refused for the Z order, and pressing it again forces it.
fn force_armed(c: &Context) -> bool {
    editing(c) && c.force_armed
}

/// EVALUATE, with the keyboard on the grid.
fn evaluating(c: &Context) -> bool {
    editor(c) && c.mode == crate::EditorMode::Evaluate && !c.aiming
}

/// `Alt` held in NORMAL or EVALUATE: the caret reads the wiring.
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

/// INSERT wherever the prompt takes text: everywhere but an anchor.
fn insert_text(c: &Context) -> bool {
    insert(c) && !on_anchor(c)
}

/// The room-makers: only on a create prompt, and only while nothing is typed.
fn making_room(c: &Context) -> bool {
    insert_build(c) && c.prompt_empty
}

/// `Return`'s room-maker condition: additionally, no row may be highlighted.
fn opening_slab(c: &Context) -> bool {
    making_room(c) && !c.highlighted
}

fn committable(c: &Context) -> bool {
    insert_text(c) && c.highlighted
}

fn quoting(c: &Context) -> bool {
    insert_text(c) && !c.prompt_empty && c.in_quote
}

/// NORMAL or INSERT; EVALUATE hides the editor panel.
fn paneled(c: &Context) -> bool {
    editor(c) && c.mode != crate::EditorMode::Evaluate
}

/// The pointer's own rows, wherever a drag is not already under way.
fn pointing(c: &Context) -> bool {
    editor(c) && !c.drafting
}

/// The pointer, where it may also change something.
fn pointing_editing(c: &Context) -> bool {
    pointing(c) && !c.read_only
}

/// The pointer, where it may draw an edge (not in EVALUATE).
fn pointing_wiring(c: &Context) -> bool {
    pointing_editing(c) && c.mode != crate::EditorMode::Evaluate
}

/// `Ctrl` lends the mouse to the camera even under a dialog, so this skips `editor`.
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

/// The New question; also in `Explore`, since replacing the graph is not an edit.
fn asking_new(c: &Context) -> bool {
    c.modal == crate::ModalKind::ConfirmNew
}

/// The Examples list; also in `Explore`, like `asking_new`.
fn in_examples(c: &Context) -> bool {
    c.modal == crate::ModalKind::Examples
}

/// Any dialog at all, for the pointer's one row there.
fn in_dialog(c: &Context) -> bool {
    !editor(c)
}

// ── Key matchers: each returns its own row's action, `None` for any other key ──

/// The vim letter a key stands for, with the arrows folded onto it.
fn nav(key: &bevy::input::keyboard::Key) -> Option<char> {
    crate::nav_letter(key)
}

fn character(key: &bevy::input::keyboard::Key) -> Option<&str> {
    match key {
        // A dead key can yield several chars; control characters are not text.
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

/// Readout rows that resolve no key.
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

/// Any direction; `handle_edge_hop_keys` decides what each means under `Alt`.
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

/// Lowercase `e` only, and not under `Ctrl`.
fn act_enter_evaluate(key: &bevy::input::keyboard::Key, m: Mods) -> Option<Action> {
    (!m.ctrl && character(key) == Some("e")).then_some(Action::EnterEvaluate)
}

/// `Shift+e` (matched as uppercase `E`, so Caps Lock counts too).
fn act_full_evaluate(key: &bevy::input::keyboard::Key, m: Mods) -> Option<Action> {
    (!m.ctrl && character(key) == Some("E")).then_some(Action::RunToEnd)
}

/// `Ctrl+h`/`Ctrl+l` and their arrows: one step back or forward in the run.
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

/// `j`/`k` and their arrows walk the list; not under `Ctrl`.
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

/// All bindings. First match wins, so row order is load-bearing: overlapping rows go most-specific first.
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
    // Readout only: whether the shove forces is decided in `handle_arrow_keys`.
    Binding {
        keys: "Ctrl+same again",
        says: "force the shove \u{2014} its consumers go back with it",
        group: Group::Move,
        when: force_armed,
        acts: act_none,
        once: true,
    },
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
        // Not `once`: a repeat resolves in INSERT and types the letter.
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
    // Room-makers before the commit row; `Return` also requires no highlight, `Space` does not.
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
    // Above the plain space: a quote is the narrower case.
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
    // `normal`, not `editing`: a run doesn't change the graph, so read-only may start one.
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
    // `Ctrl` is free in EVALUATE (no shove), so it steps the run in time.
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
    // Not `once`: holding the key scrubs through the run.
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
    // A pointer edge draft exists in NORMAL too, so Escape must be able to drop it.
    Binding {
        keys: "Escape",
        says: "let the edge go",
        group: Group::Mode,
        when: dragging,
        acts: act_leave,
        once: false,
    },
    // ── The dialogs ──
    // Alive only while their dialog is open, so no row above can take their keys.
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
        when: asking_new,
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
    // Not `once`: a held `j` runs down the list.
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
        when: in_examples,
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
    // Not under read-only, where the wheel is the camera's zoom.
    Binding {
        keys: "Wheel",
        says: "step the pick deeper behind",
        group: Group::Pointer,
        when: pointing_editing,
        acts: act_none,
        once: false,
    },
    // Bound mode needs Ctrl to lend the mouse to the camera; Explore does not.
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
    // One row for clicks in every dialog, so the pointer column is never empty there.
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

/// The bindings alive in `context`, in table order.
pub fn live(context: &Context) -> impl Iterator<Item = &'static Binding> + '_ {
    BINDINGS
        .iter()
        .filter(move |binding| (binding.when)(context))
}

/// The action the struck key resolves to here, and its row; first match wins.
/// Keyboard capture and key repeat (`Binding::once`) are left to the caller.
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

/// Heading qualifier for the current place; never repeats the mode, blank when the mode says it all.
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
