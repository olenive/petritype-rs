# Spec: the activity thumbnail, and pulse-and-decay in the viewer

Written 2026-10-18, agreed 2026-10-19, and built from 2026-10-19 on: two
crates in this workspace, `petritype-layout` (the viewer's
layout moved out) and `petritype-activity`, and rounds in petritype-bevy.
The core crate is untouched, and nothing touched the Python runtime or the
wire. The model, the grid, the thumbnail, the record and the event log are
in `petritype-activity`, whose module doc defines the words (cell, level,
pulse, ember, hit, glow, flow, record, bin); the panel, the settings window,
the history and the drawing are petritype-bevy's, in its DESIGN. This file
keeps the decisions with their reasons, and what was deferred.

## 2. The activity model

- **Two levels per node**, a fast pulse and a slow ember. The ember lets a
  routine net that fires every few minutes still show a trace, and a dark
  region read as dark rather than empty.
- **The glow is Peak or Sum, by a toggle** (*Glow adds up*; decided
  2026-10-18), both wanted because they say different things. Peak, the
  larger of the two levels, keeps every pulse's shape against the ember,
  and no node is brighter than one hit. Sum makes a node that is both
  recently and persistently active read brighter, at the cost of pulses
  blurring together on a busy node.
- **A transition in flight holds its pulse at 1**, so a stuck transition
  reads as steady full brightness, which looks different from one firing
  fast. A distribute gives a second hit of half the jump (2026-10-19) so
  that the end of a long body reads too; with the pulse held, it shows in
  the ember and as the start of the pulse's decay, which still reads.
- **The ember counts events and the pulse counts tokens** (2026-10-20),
  after a quarter per token saturated the ember on a busy run.
- **A token changed in place** by a mutate edge or a replace hits its place
  and leaves the flow alone, since nothing entered or left (2026-10-19);
  without this a firing whose only input is a mutate edge never lights its
  place.
- **A launch and its distribute are one exchange for the flow**, counted at
  the distribute (2026-10-20), so a place whose token is out while a body
  runs reads neutral rather than draining.
- **Nested events are ignored at the outer level.** An inner net shown in a
  pane has a thumbnail of its own, fed by its own events, the rule the
  in-flight notification follows.
- **The base glow from the token count follows a curve that is a setting**
  (2026-10-19). Halving, the default: one token gives half brightness, two
  three quarters, Oleg's intuition for an occupied place, though a queue of
  five and one of fifty look alike. Log to a cap: one token is dim and
  growth stays visible to the cap, the curve for watching a backlog build.
- **A level decays against one of two clocks, chosen per layer.** On wall
  time a net that stops goes dark, which is how a stall shows. On the
  firings clock a node that fired three firings ago looks the same however
  long those took, so a replay looks the same at any speed, a slow net and
  a fast one compare, and a frame of a record means the same whatever the
  bin width, which a classifier wants. The first pairing worth trying is the
  pulse on wall time and the ember on firings; the defaults start with both
  on wall time.
- **The firings clock carries a staleness dim**, since a stalled net would
  otherwise keep its glow for ever: the whole thumbnail fades on a
  wall-time half-life toward a floor, so that a stalled net reads as stalled
  with its pattern still there to see (the floor was added 2026-10-19 after
  a dim to zero left the thumbnail empty after a few minutes' stall). A
  firing, launch, distribution or failure restores it; a token added from
  outside does not.
- **The settings are plain data**, `ActivitySettings`, so that a file, the
  command line, the settings window and the tests set the same values. The
  starting values were starting points, to be found by looking.

## 3. The layout crate, `petritype-layout`, and the grid

- The layout moved out of the viewer, depending on the core alone, with its
  own `Point` and `Bounds` in place of Bevy's `Vec2` and `Rect`. Depending on
  glam directly was rejected: a glam version other than Bevy's gives two
  incompatible vector types. The orphan rule rules out `From` impls in the
  viewer, so it converts through a public extension trait, `ToBevy`.
- Cells come from the layout's ranks and orders, never its coordinates, in
  the layout's direction, so the thumbnail keeps the big view's
  orientation. A short rank is centred in whole cells, as the drawing
  centres it (2026-10-20, after a look at the edge-aligned version).
- **The grid is always of the whole net** (decided 2026-10-19). A view's
  filter narrows the drawing and not the thumbnail, which is the overview,
  so the thumbnail keeps a whole-net layout of its own.
- Deferred: a net too large for the panel. If one appears, the thumbnail
  becomes a scrolling minimap, as in a strategy game, with the panel showing
  a window onto the grid.

## 4. Drawing

- A cell's colour is a pure function of its node's kind, glow, flow and
  failure and of the theme's dim and bright colour per kind. At glow 0 a
  cell is its kind's dim colour, so the thumbnail with no activity still
  shows the net's shape and serves as its icon.
- In flow mode a place's hue runs from blue through neutral to orange,
  which colour-blind readers can tell apart, and transitions keep green,
  outside that range.
- The panel sits at the canvas's bottom-right corner (decided 2026-10-18).
  A click on a cell pans the camera to its node, the bridge from the
  overview back to the drawing. A headless layout test keeps the panel off
  the bar and the legend, the lesson of the clipped speed panel.
- The cell size is the largest whole number of pixels from 1 to 16 that
  fits the grid in a box of 160 by 100 (2026-10-20), after four pixels a
  cell made a seven-node net a sliver; since 2026-10-23 one size fits every
  picture's grid in the panel's row.
- **Pulse-and-decay in the main drawing**, under Activate. The step modes
  keep their highlight until the token animation ends, because that is
  what a person stepping a net is watching. The drawing decays in a palette
  of its own whose dim transition colour is the theme's idle grey, so that a
  transition flashes green and fades to idle rather than reading as
  fireable (2026-10-20); the thumbnail keeps the dim green, since its resting
  cells have to tell a place from a transition. A setting turns the decay in
  the drawing off, for comparing the two while tuning.

## 5. The record

- **Counts, not levels**, because counts merge exactly and levels do not,
  and the decay can then be re-tuned after the fact. A bin holds the model's
  account of what it applied, a `Delta` (decided 2026-10-20, replacing six
  counts per cell first written here), so that the rules are written once,
  in the model.
- A bin keeps the range of positions in the net's event log it was built
  from, the link from any cell at any moment to the firings behind it.
- The order inside a bin is lost by design: a replayed level at a bin
  boundary is within one bin's decay of the live one on the wall clock, and
  under the firings clock equal to it, at any bin width, when a bin holds
  at most one firing and each place one event after it.
- What to keep fine and what to coarsen is the recording host's policy, not
  the crate's.
- The viewer records by default (decided 2026-10-18), in a ring of the last
  ten minutes at a bin every 100 ms per net shown, settable or off. A new
  bin width or length starts the ring afresh, so a record is always uniform.
  Budget: a hundred-node net with every cell touched in every 100 ms bin is
  about two gigabytes a day, so 100 ms is a watched session's resolution and
  a day-long record wants a second or ten.
- Files are JSON. Compression and a binary form can come when a size calls
  for them.
- The tensor (time by rows by columns by eight channels) is written as
  `.npy` with no dependency, so that Python loads it with no code of ours.
  No classifier is built; this is the shape one would train on.
- **The event log** (decided 2026-10-20) keeps the order a record bins away:
  each entry the model took, replayed one per fixed dwell, so that an
  observer reads the order in which things happened rather than how long
  they took. The crate keeps an `Entry` of its own, since the core's `Event`
  is emitted and never read back.

## 6. Crates

`petritype-layout` depends on the core alone and `petritype-activity` on
both, with `serde` behind a feature; the core knows nothing of viewers.
Both were in the first release, 0.1.0, and share the workspace's version.
petrivelte was not in this round. The spec was written so that a web page
could later draw the same thumbnail from the same record, through wasm, an
SVG the server emits, or a short reimplementation of §2 and §3.

## 8. Order of work

1. The layout move: `petritype-layout`, and petritype-bevy switching to it.
   Built 2026-10-19.
2. `petritype-activity`: the model with both clocks, the settings, the grid,
   the thumbnail and its SVG. Built 2026-10-19.
3. The viewer: one `Activity` per net shown fed from both sources, the
   decay in the drawing under Activate, the thumbnail panel, the settings
   window. Built 2026-10-19, tuned 2026-10-20.
4. The record: recorder, replay, coarsening, files, tensor, and a player in
   the viewer. Built 2026-10-20, with the event log beside it.
5. Deferred, by Oleg's decision: a baseline with a deviation mode;
   classifiers; the Epimemer feed and a bar of many nets; whether Epimemer's
   nets move to Rust.

## 9. Open points

None. Every point was decided by 2026-10-19, as recorded above.
