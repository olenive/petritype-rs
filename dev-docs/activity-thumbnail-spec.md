# The activity thumbnail: the reasons

Agreed on 2026-10-19 and built in two crates of this workspace,
`petritype-layout` (the viewer's layout moved out) and `petritype-activity`,
and in the viewer. Neither touches the core crate or the wire. What the
model, the grid, the thumbnail, the record and the event log are is in
`petritype-activity`'s module documentation, which defines the words
(cell, level, pulse, ember, hit, glow, flow, record, bin). This file keeps
the decisions with their reasons, and what was deferred.

## The activity model

- **Two levels per node**, a fast pulse and a slow ember. The ember lets a
  routine net that fires every few minutes still show a trace, and a dark
  region read as dark rather than empty.
- **The glow is Peak or Sum**, both wanted because they say different
  things. Peak, the larger of the two levels, keeps every pulse's shape
  against the ember, and no node is brighter than one hit. Sum makes a node
  that is both recently and persistently active read brighter, at the cost
  of pulses blurring together on a busy node.
- **A transition in flight holds its pulse at 1**, so a stuck transition
  reads as steady full brightness, which looks different from one firing
  fast. A landing gives a second hit of half the jump so that the end of a
  long firing reads too.
- **The ember counts events and the pulse counts tokens**, after a quarter
  per token saturated the ember on a busy run.
- **A token replaced in place** hits its place and leaves the flow alone,
  since nothing entered or left. **A launch and its landing are one
  exchange for the flow**, counted at the landing, so a place whose token
  is out while its firing runs reads neutral rather than draining.
- **Events of a net inside are ignored at the outer level.** An inner net
  shown in a pane has a thumbnail of its own, fed by its own events.
- **The base glow from the token count follows a curve that is a
  setting.** Halving, the default, gives one token half brightness, the owner's
  intuition for an occupied place, though a queue of five and one of fifty
  look alike; the log curve keeps growth visible to a cap, for watching a
  backlog build.
- **A level decays against one of two clocks, chosen per layer.** On wall
  time a net that stops goes dark, which is how a stall shows. On the
  firings clock a node that fired three firings ago looks the same however
  long those took, so a replay looks the same at any speed, a slow net and
  a fast one compare, and a frame of a record means the same whatever the
  bin width, which a classifier wants.
- **The firings clock carries a staleness dim** toward a floor, since a
  stalled net would otherwise keep its glow for ever; the floor keeps its
  pattern there to see. A firing restores it; a token added from outside
  does not.
- **The settings are plain data**, so that a file, the command line, the
  settings window and the tests set the same values.

## The layout and the grid

- **The layout depends on the core alone**, with its own `Point` and
  `Bounds`. Depending on glam directly was rejected: a glam version other
  than Bevy's gives two incompatible vector types. The orphan rule rules out
  `From` impls in the viewer, so it converts through a trait of its own.
- **Cells come from the layout's ranks and orders, never its coordinates**,
  in the layout's direction, so the thumbnail keeps the big view's
  orientation; a short rank is centred, as the drawing centres it.
- **The grid is always of the whole net**: a view's filter narrows the
  drawing and not the thumbnail, which is the overview.
- **A cell's colour is a pure function** of its node's kind, glow, flow and
  failure and of the theme's colours, so at glow 0 the thumbnail shows the
  net's shape and serves as its icon. In flow mode a place's hue runs from
  blue through neutral to orange, which colour-blind readers can tell
  apart, and transitions keep green, outside that range.

## The record

- **Counts, not levels**, because counts merge exactly and levels do not,
  and the decay can then be tuned again after the fact. A bin holds the
  model's account of what it applied, so the rules are written once, in
  the model.
- A bin keeps the range of positions in the net's event log it was built
  from, the link from any cell at any moment to the firings behind it.
- **The order inside a bin is lost by design**: a replayed level at a bin
  boundary is within one bin's decay of the live one on the wall clock, and
  under the firings clock equal to it when a bin holds at most one firing.
  **The event log** keeps that order, replayed one entry per fixed dwell,
  so an observer reads the order in which things happened rather than how
  long they took. It keeps an entry of its own, since the core's events are
  emitted and never read back.
- What to keep fine and what to coarsen is the recording host's policy, not
  the crate's. A hundred-node net with every cell touched in every 100 ms
  bin is about two gigabytes a day, so 100 ms is a watched session's
  resolution and a day-long record wants a second or ten.
- Files are JSON, and the tensor of time by rows by columns by eight
  channels is written as `.npy` with no dependency, so that Python loads it
  with no code of ours. No classifier is built; this is the shape one would
  train on. Compression and a binary form can come when a size calls for
  them.

## In the viewer

- The panel sits at the canvas's bottom-right corner; a click on a cell
  pans the camera to its node, the bridge from the overview back to the
  drawing. The cell size is the largest whole number of pixels that fits
  the grid in the panel.
- **Pulse and decay in the main drawing**, under Activate. The step modes
  keep their highlight until the token animation ends, because that is what
  a person stepping a net is watching. The drawing decays to the theme's
  idle grey, so that a transition flashes green and fades to idle rather
  than reading as enabled.
- The viewer records by default, a ring of the last ten minutes at a bin
  every 100 ms per net shown. A new bin width or length starts the ring
  afresh, so a record is always uniform.

## Deferred

A net too large for the panel, for which the thumbnail would become a
scrolling minimap with the panel a window onto the grid; a baseline with a
deviation mode; classifiers; a bar of many nets' thumbnails. The thumbnail
was written so that a web page could draw it from the same record, through
wasm, an SVG the server emits, or a short reimplementation of the model and
the grid.
