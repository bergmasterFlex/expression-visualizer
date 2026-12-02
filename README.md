# SemGrid

A 3D editor for expression graphs: nodes are placed on a grid whose axes carry meaning —
evaluation order, conjunction, disjunction — and edges show the types travelling along them.
Built with **Rust** and **Bevy**, compiled to **native** or **WebAssembly** with **WebGPU**.

This is the prototype of **SemGrid**, the language and notation described in the bachelor thesis
*SemGrid: Interactive Expressions on Semantic Axes in a 3D Grid, with Caret-Based Editing*
(Johannes Kepler University Linz). The thesis specifies the design; this repository implements
it, and this README carries the reference material the thesis points at rather than printing:
the key and mouse assignment, the catalogue of predefined functions, and the casting rules.

A running instance is at <https://thesis.berghuber.co.at>.

## Features

- an expression is a **directed acyclic graph**, so a computed result can feed several consumers
  without being duplicated
- **three semantic axes**: evaluation order, conjunction, disjunction. A node sits at a higher
  depth than every node whose result it consumes
- **a discrete grid of cells.** Every position is an integer address, which is what makes a caret
  possible at all
- **types drawn as bands** on anchors and edges: one cell per case of a sum type, a line for a
  single value, a solid band for a base type
- **a caret with three modes**, NORMAL, INSERT and EVALUATE, and editing that behaves as it does
  in a text document
- **demand-driven, stepwise evaluation**: a node runs only when a downstream node asks for its
  result, and a run can be stepped forwards and backwards
- native and browser builds from one code base

## Keybindings and Mouse

Generated from `BINDINGS` in [`src/keymap.rs`](src/keymap.rs), which is the source of truth — if
this table and the code disagree, the code is right. The editor has three modes, **NORMAL**,
**INSERT** and **EVALUATE**; `i` enters INSERT, `e` enters EVALUATE, and `Escape` leaves either.
EVALUATE is NORMAL without the edits: the caret walks the graph as it does in NORMAL, and `Ctrl`,
which shoves a node there, moves the run along instead.

### Moving the caret

| Keys | When | What it does |
|---|---|---|
| `h` `l` `←` `→` | NORMAL, EVALUATE | step along the evaluation order |
| `j` `k` `↑` `↓` | NORMAL, EVALUATE | step to the next column |
| `Shift`+`j`/`k` `↑` `↓` | NORMAL, EVALUATE | step to the next row |
| `Ctrl`+`hjkl` `←→↑↓` | NORMAL, on a node | shove the node the caret is on |
| `Ctrl`+the same again | NORMAL, a shove just refused | force the shove — its consumers go back with it |
| `Tab`, `Shift`+`Tab` | NORMAL, INSERT | walk the panel's rows, caret too |

### Following edges

Holding `Alt` lights the strand the next hop would take, so the jump is visible before it happens.

| Keys | When | What it does |
|---|---|---|
| `Alt` | NORMAL, EVALUATE | light the strand the next hop takes |
| `Alt`+`h`/`l` `←` `→` | on an anchor | hop across an edge, or through a node |
| `Alt`+`Shift`+`j`/`k` `↑` `↓` | on an output anchor | choose which of its edges to take |
| `Alt`+`j`/`k` `↑` `↓` | on an input anchor | step between this call's inputs |
| `Alt`+`hjkl` `←→↑↓` | not on an anchor | reach the nearest anchor that way |

### Building and editing

| Keys | When | What it does |
|---|---|---|
| `i` | NORMAL, on a cell | build, wire or edit what is here |
| `Delete` | NORMAL, on a node | take this node out, its edges too |
| *type* | INSERT, on an empty cell | name what to build here |
| *type* | INSERT, on a value cell | write this cell's value |
| `Space` | INSERT | open a cell behind the caret |
| `Return` | INSERT | open a column (conjunction axis) |
| `Shift`+`Return` | INSERT | open a row (disjunction axis) |
| `Return` | INSERT, a completion highlighted | build the highlighted row |

`Space`, `Return`, `Delete` and `Backspace` are deliberately the four keys that edit a text
document. The one addition the third dimension costs is the modifier on `Return`, because a row can
be pushed two ways.

### Drawing an edge

| Keys | When | What it does |
|---|---|---|
| `hjkl` `←→↑↓` | INSERT, on an anchor | aim the edge at another anchor |
| `Shift`+`j`/`k` `↑` `↓` | INSERT, on an anchor | aim it up and down |
| `Return` | INSERT, on an anchor | draw the edge, and go back to it |
| `Escape` | INSERT, on an anchor | let the edge go, and leave INSERT |

### Typing text

| Keys | When | What it does |
|---|---|---|
| `↑` `↓` | while typing | walk the suggestion list |
| `←` `→` `Home` `End` | while typing | move the text cursor |
| `Backspace` | while typing | rub out behind the cursor |
| `Delete` | while typing | rub out ahead of it |
| `Space` | inside a string literal | a space, inside the string it is in |
| `Space` | on a value cell | a space — there is no room to make |
| `Escape` | while typing | leave INSERT, drop what was typed |

### Mouse

The mouse is a shortcut to a position, never a mechanism of its own — everything above is reachable
from the keyboard.

The camera has two modes, switched in the **Camera** menu: **bound mode** (the default) follows the
caret, and **explore mode** hands the mouse to the camera and leaves the graph read-only — the caret
can still walk and a run can still be started, but nothing can be built, wired or shoved.

| Input | When | What it does |
|---|---|---|
| Click | pointing at the scene | put the caret there |
| Drag from an anchor | bound mode, not in EVALUATE | draw an edge to the nearest |
| Release | while dragging an edge | draw it where it points |
| Right click | while dragging an edge | cancel the edge being drawn |
| `Escape` | while dragging an edge | let the edge go |
| Wheel | bound mode | step the pick deeper behind |
| Drag | explore mode | orbit — right pans, wheel zooms |
| `Ctrl`+drag | bound mode, dialogs too | orbit — right pans, wheel zooms |
| Click | in a dialog | press the button, field or row |

### Evaluation

A run is the mode EVALUATE. Each key does what the on-screen control beside it does: `e` is
**▶** on an idle graph, `Shift`+`e` and `Ctrl`+`Shift`+`l` are **▶▌**, `Ctrl`+`l` and `Ctrl`+`h`
are **▶** and **◀** while running, and `Escape` is **■**. A graph with errors does not start; the
problem list unfolds, and blinks when the start was asked for from the keyboard.

| Keys | When | What it does |
|---|---|---|
| `e` | NORMAL | evaluate, one step at a time |
| `Shift`+`e` | NORMAL | evaluate, all the way to the end |
| `Ctrl`+`Shift`+`l` `→` | EVALUATE | run to the end |
| `Ctrl`+`Shift`+`h` `←` | EVALUATE | back to step 0 |
| `Ctrl`+`l` `→` | EVALUATE | take the next step |
| `Ctrl`+`h` `←` | EVALUATE | take the last step back |
| `Escape` | EVALUATE | end the run, back to NORMAL |

### Dialogs

A program with Inputs asks for their values before it runs, and a run that cannot go on says why in
a dialog of its own. **New** and **Examples** ask before they replace the graph. While a dialog is
open its keys are the only ones alive, and the panel on the right lists them like any other.

| Keys | When | What it does |
|---|---|---|
| `Tab`, `Shift`+`Tab` | values dialog | go to the next field, or the one before |
| `Return` | values dialog | evaluate with these values |
| `Escape` | values dialog | cancel the run |
| `Return`, `Escape` | error dialog | close it |
| `Return` | New dialog | discard the graph and start over |
| `Escape` | New dialog | keep the graph |
| `j` `k` `↑` `↓` | Examples list | light the next example, or the one before |
| `Return` | Examples list | load it, in place of the graph |
| `Escape` | Examples list | close the list, keep the graph |

## Defined Functions

The function set is **closed**: a program calls one of the functions below and cannot define its
own. Every signature is fixed, and a call takes the parameter types of the function it names.

`T` and `U` are metavariables *of this catalogue*, not types of the language: they mark a parameter
on which the function prescribes no type, exactly as the node kinds `TypeCast`, `Match` and `Output`
prescribe none on their input. The language has no type variables and no top type.

### Arithmetic

| Signature | Notes |
|---|---|
| `+(Integer, Integer) -> Integer` | |
| `-(Integer, Integer) -> Integer` | |
| `*(Integer, Integer) -> Integer` | |
| `/(Integer, Integer) -> Integer \| None` | `none` on division by zero |
| `mod(Integer, Integer) -> Integer \| None` | `none` on division by zero |
| `neg(Integer) -> Integer` | negation |

There are no floating-point numbers. Division yields a whole number, truncated towards zero, and
`mod` takes the sign of its first operand, so `-7 / 2` is `-3` and `-7 mod 2` is `-1`. Negation has
a name of its own rather than a unary `-`, because overloading sits badly with a language that has
no abstraction mechanisms.

### Comparison

| Signature | Notes |
|---|---|
| `=(T, U) -> Bool` | `T` and `U` are **independent** — see below |
| `!=(T, U) -> Bool` | |
| `<(Integer, Integer) -> Bool` | |
| `>(Integer, Integer) -> Bool` | |
| `<=(Integer, Integer) -> Bool` | |
| `>=(Integer, Integer) -> Bool` | |

**Why `=(T, U)` and not `=(T, T)`.** The two parameters are unconstrained independently, so
`3 = "3"` is legal and answers `false`. Requiring the same type on both sides would make that
comparison a *type error*, and it would mean a function constrains its parameters **against each
other** rather than each to a type named in this catalogue — a third source of constraints that
nothing else in the language needs. A checker that resolves the result of comparing disjoint types
to `false` statically is therefore not reporting an error; the language knows exactly two type
errors, and this is neither.

### Logic

| Signature | Notes |
|---|---|
| `&&(Bool, Bool) -> Bool` | **does not short-circuit** |
| `\|\|(Bool, Bool) -> Bool` | **does not short-circuit** |
| `!(Bool) -> Bool` | |

A call asks for *every* argument, so `&&` and `\|\|` evaluate both sides. Purity and guaranteed
termination make that indistinguishable from short-circuiting *in the result*; the two differ only
in **which nodes run**, and stepping a run displays exactly that.

### Strings

| Signature | Notes |
|---|---|
| `len(String) -> Integer` | |
| `charAt(String, Integer) -> Char \| None` | `none` on index out of range |
| `concat(Char\|String, Char\|String) -> String` | |
| `substr(String, Integer, Integer) -> String \| None` | start and length; `none` on index out of range |

`charAt` is the reason `String` is **not** a product type: its length is not part of the type, so
the projection can fail. A product type's projections cannot.

### Math

| Signature | Notes |
|---|---|
| `min(Integer, Integer) -> Integer` | |
| `max(Integer, Integer) -> Integer` | |
| `abs(Integer) -> Integer` | |

### Notes on this catalogue

- **`!=` is derivable** from `=` and `!` and is offered anyway, for readability.
- **Integers are 32-bit and wrap** on overflow in the prototype; the language leaves the
  representable range to the implementation.

## Type Casting

Casts are always **explicit** — no value changes its type on its own. Every rule is either **total**
for its source type or **partial**; a partial cast yields `none` for every value of the source type
the rule does not cover, so its result type is the target type joined with `None` into a sum type.

This section is the **value level**: which value maps to which. The *type* level — how a cast
distributes over a sum type, and how it resolves on a literal type — is specified in the thesis.

### Overview

The same matrix the thesis carries, repeated here because it is the quickest way in.

| from ↓ &nbsp;&nbsp; to → | `Bool` | `Integer` | `Char` | `String` | `None` |
|---|---|---|---|---|---|
| **`Bool`** | *identity* | total | total | total | not offered |
| **`Integer`** | partial | *identity* | partial | total | not offered |
| **`Char`** | partial | partial | *identity* | total | not offered |
| **`String`** | partial | partial | partial | *identity* | not offered |
| **`None`** | `none` | `none` | `none` | `none` | *identity* |

*Identity* means no cast is needed. **Nothing casts to `None`**: a value that exists cannot be turned
into the absence of one. The other direction is total and unconditional — see *from `None`* below.

### To `Bool`

Total from `Bool`. **Partial** from `Integer`, `Char` and `String`: every value not listed yields
`none`.

| from | to | note |
|---|---|---|
| `0` | `false` | |
| `1` | `true` | |
| `'0'` | `false` | |
| `'1'` | `true` | |
| `"0"` | `false` | |
| `"1"` | `true` | |
| `"false"` | `false` | case insensitive |
| `"true"` | `true` | case insensitive |

### To `Integer`

**Total** from `Bool`. **Partial** from `Char` and `String`.

| from | to | note |
|---|---|---|
| `true` | `1` | total from `Bool` |
| `false` | `0` | total from `Bool` |
| `'0'` … `'9'` | `0` … `9` | digits only — partial from `Char` |
| `"0"` | `0` | |
| `"-0"` | `0` | |
| `"+0"` | `0` | |
| `"+5"` | `5` | |
| `"-5"` | `-5` | |
| `"100000"` | `100000` | |
| `"-100000"` | `-100000` | |
| `"100.000"` | `none` | no thousands delimiter |
| `"100,000"` | `none` | no thousands delimiter |
| `"01"` | `none` | no leading zeros |
| `"999999999999999999999"` | `none` | outside the representable range |

Every other well-formed integer string within the representable range maps the same way; everything
else yields `none`, which is what makes the rule partial. Accepted is **decimal only**, with no
leading or trailing whitespace, no leading zeros and no exponent notation such as `10e2`. The
representable range is left to the implementation; the prototype's is that of a 32-bit signed
integer.

### To `Char`

**Total** from `Bool`. **Partial** from `Integer` and `String`.

| from | to | note |
|---|---|---|
| `true` | `'1'` | |
| `false` | `'0'` | |
| `0` … `9` | `'0'` … `'9'` | digits only — partial from `Integer` |
| `"x"` | `'x'` | every string of length 1 — partial from `String` |

### To `String`

**Total** from `Bool`, `Integer` and `Char`: every value of those types has exactly one canonical
textual form.

### From `None`

| from | to | note |
|---|---|---|
| `none` | `none` | for every target type |

The sad path passes through without exception. `None` carries no reason of its own, so a cast cannot
turn a failure into an ordinary-looking value — which is the point: making the sad path explicit
means it stays visible until a `Match` handles it.

## Build & Run

### Browser (WebAssembly + WebGPU)

```sh
trunk serve --release
```

Then open <http://localhost:8080>. For a production build:

```sh
trunk build --release
```

Output is in `dist/`. The compressed download is about nine megabytes.

### Native desktop

```sh
cargo run --release
```

### Versions

| | |
|---|---|
| Rust | stable, target `wasm32-unknown-unknown` (see `rust-toolchain.toml`) |
| Bevy | 0.18, feature `webgpu` |
| wasm-bindgen | 0.2 |
| Edition | 2021 |

WebGPU is required for the browser target, because the notation draws nested translucent walls that
intersect one another and therefore cannot be composited by sorting. Bevy's order-independent
transparency needs it.

## License

MIT
