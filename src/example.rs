//! The programs of the thesis figures, built in code and offered by the
//! Examples button.
//!
//! Not persistence: nothing here is read from anywhere or written anywhere. It
//! is a catalogue of examples, so that the screenshots of a figure can be taken
//! again without building its program again by hand (todo §20, §23).
//!
//! **Every example is built through the edit operations** — the `plus_*`
//! family and a `resettle` after each — and never by writing positions. The
//! layout of an example has to be the one the editor itself arrives at, or a
//! screenshot of it would show a picture no user of the prototype ever gets.

/// One row of the Examples list.
///
/// The thesis is searched by figure, not by program, so there is one entry per
/// figure, and figures that share a program share its `build`.
#[expect(
    dead_code,
    reason = "the catalogue is still empty; the first entry fulfils this and has to remove it (todo §23)"
)]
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
    /// same fresh graph a New leaves behind.
    pub(crate) build: fn(&mut crate::GraphState),
}

/// Every example, in the order of the thesis.
pub(crate) const CATALOGUE: &[Example] = &[];
