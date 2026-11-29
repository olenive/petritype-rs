# Spec: net-declared controls and token styles

Drafted for review on 2026-10-16 and built the same day: the protocol and
Python on petritype's branch `net-controls`, the Rust core, runner and
traffic light on petritype-rs's, and the legend and place tint in
petritype-bevy (its DESIGN §3.11, slice 14). The code carries the API and
the behaviour: `petritype/src/control.rs` and `style.rs`, the runner's
`press`, PROTOCOL.md §5.1 and §6.6, and Python's `ControlSpec` and
`PlaceStyle` in `petritype/runtime.py`. This file keeps the principle, the
decisions with their reasons, what was built differently, and what is not
built.

## 0. The principle

A net declares, as data, the buttons it wants and how its tokens look. A
viewer renders that data with widgets it already has and never names a net.
A press sends one request, `press`, and the runtime that owns the net runs
it with code written beside the net. So bespoke code lives with the net, in
the net's language, and the libraries (protocol, both runners, the viewer)
gain one vocabulary and no net-specific code.

Decided in discussion: controls run by the runtime, each with a declared
kind and node; a value typed in the viewer travels with the press; a
foldable legend inside the net view holds the controls, and the bar keeps
its usual buttons; mirrored buttons at the nodes they act on come later;
token style is a hook whose output is data on the wire, colour first, glyph
and image later; a place may be tinted by its token's colour by a rule the
viewer evaluates; in Rust the style comes from a trait on the token type,
opted in where the place is declared.

## Decisions and their reasons

- **A viewer never executes a control.** A control's `action` (`fire`,
  `enable`, `inject`) is for the viewer's lighting rule alone: a `fire` row
  is lit while its node is fireable, an `enable` toggle shows its node's
  switch, every other row is lit.
- **Controls belong to the outer net** in this round: `press` takes no
  `path`.
- **A shared transcript carries `color`** only where both runtimes give the
  token the same colour, which the conformance nets ensure by giving hex
  values, never names.
- **The place tint is a viewer rule.** The net says only `{fill: "token"}`;
  the viewer fills the place with the colour of its one token, a firing's
  highlight winning while it lasts, from the marking it already has, so
  nothing travels when the marking changes.
- **In Rust a style is a function stored per place**, the pattern of a
  place's keys, and `NetBuilder::styled` is the one line that opts a typed
  place in to its token type's `TokenStyle`, since places have no trait
  bound and Rust has no specialization to give one a default.
- **The Rust `Net` carries its controls** (`Net::controls`, `Net::press`),
  where Python keeps its control map off the net: the `Net` is the object
  both the runner's factory and the viewer's `NetRes` hand over, so it is
  the carrier, and no side table is needed in both. The core stores and runs
  controls and interprets neither kind nor action. A handler changes the net
  through its public API, so every effect is an ordinary event.
- **The traffic light's colours**: in Python a `Colour(str)` whose `color`
  gives the lamp's hex, so that the JSON form stays `"red"`; in Rust an enum
  `Colour` serialising as the lowercase string and implementing
  `TokenStyle`. Its controls are `car`, a text box that injects a car
  (named `Car N` when left empty, counted from the cars in `Waiting` and
  `Passed`, so that both runtimes agree with no state), and `change`, which
  fires `Change`. They settled the earlier question of an arrival timer: the
  controls are the input.
- **The legend is the single source**; mirrors will be shortcuts to its
  rows. It sits at the canvas's top left under the bar (agreed 2026-10-16),
  yielding to the filter bar, and `L` folds it. An answer of `nothing` or an
  error goes to a timed note on the status line with the control's label,
  the first general status note from a request.

## Built differently

- Rust's `Control::inject` gives its `make` the press's value and the net,
  where the spec gave it the value alone, so that the car's name counts the
  cars in the net; Python's takes `make(value)` or `make(value, graph)`.
- Since 0.4.0 a `Control`'s fields are private, and `Control::slider`,
  `select`, `with_kind` and `with_initial` check what they are given,
  returning `Result<Control, ControlError>`.
- The transcript `08_traffic_light.json` gained six press exchanges, where
  the spec named three.

## Not built

- **Mirrors** (the slice after the legend): a control whose node is a place
  or transition gets a badge at that node, folded by default, in the manner
  of the nested-net badge, and a click unfolds the node's rows beside it,
  positioned from the node's world position each frame, which needs the
  inverse of `viewport_to_world_2d`. petritype-bevy's README lists it under
  "Not here yet".
- **Round two of token style**: `glyph?`, one grapheme the viewer draws on a
  token, and `image?`, a name into an asset table `topology.assets?`, both
  reserved in PROTOCOL.md. Whether `produced` carries them as a sixth
  element or in an object form is decided when they are built.
- **A control with several values**, such as a parcel's weight and
  destination: a `form` kind whose value is an object, a row with several
  widgets.
- Outside these repositories, as separate work: petritype-server has a
  `press` route; petrivelte's legend and the game's own controls were not
  checked here.

## Open points for Oleg, as of 2026-10-16

Settled as built: the legend's place and key; the Rust `Net` carrying
`Control` and `Style`; the Python `Colour(str)`, with a one-field `Lamp`
model as the fallback it did not need. Open: whether one value per control
is enough until the `form` kind, and how `produced` carries `glyph` and
`image`.
