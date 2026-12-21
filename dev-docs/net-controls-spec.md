# Controls a net declares, and token styles: the reasons

Agreed on 2026-10-16 and built in both libraries, the wire and the viewer.
The rules are in `rules/from-outside.md` 7 and `PROTOCOL.md` §6.6; this
file keeps the principle, the decisions with their reasons, and what is
still open.

## The principle

A net declares, as data, the buttons it wants and how its tokens look. A
viewer renders that data with widgets it already has and never names a
net. A press sends one request, `press`, and the runtime that owns the net
asks code written beside the net for one command. So bespoke code lives
with the net, in the net's language, and the protocol, both runners and
the viewer gain one vocabulary and no net-specific code.

## Decisions and their reasons

- **A viewer never executes a control.** A control's `action` (`fire`,
  `switch`, `launch`, `cancel`, `inject`) serves the viewer's lighting rule
  alone: a `fire` row is lit while its node is enabled, a `switch` toggle
  shows its node's switch, a `launch` row is lit while its node has a firing
  reserved and is switched on, a `cancel` row while its node has a firing
  reserved, every other row always.
- **A control's function reads the net and gives one command or none**
  (2026-12-13, both libraries, the same nine commands): the net applies it
  whole or refuses it whole, by the refusal's own code, so a press never
  leaves half its writes behind and is refused as the same write from the
  program is. The built-in controls are functions giving their command.
- **Controls belong to the outer net**: `press` takes no path.
- **Token style is a hook whose output is data on the wire**, the fill
  first. A shared transcript carries a fill only where both runtimes give
  the token the same colour, which the conformance nets ensure by giving hex
  values, never names.
- **The place tint is a viewer rule.** The net says only
  `{fill: "token"}`; the viewer fills the place with the colour of its one
  token from the marking it already has, so nothing travels when the
  marking changes.
- **In Rust a style is a function stored per place**, as a place's keys
  are, and `NetBuilder::styled` opts a typed place in to its token type's
  `TokenStyle`, since places have no trait bound and Rust has no
  specialisation to give one a default.
- **The Rust `Net` carries its controls** (`Net::controls`, `Net::press`):
  the `Net` is what both the runner's factory and the viewer hand over, so
  no side table is needed in either.
- **Rust's `Control::inject` gives its `make` the press's value and the
  net**, so that a car's name can count the cars in the net with no state
  of its own.
- **The legend is the single source** of a net's controls in the viewer;
  mirrors will be shortcuts to its rows.

## Still open

- **Mirrors**: a control whose node is a place or a transition gets a badge
  at that node, folded by default, and a click unfolds the node's rows
  beside it. The viewer lists it as not built.
- **Round two of token style**: `glyph?`, one grapheme the viewer draws on a
  token, and `image?`, a name into an asset table `topology.assets?`, both
  reserved in `PROTOCOL.md`. How `produced` carries them is decided when
  they are built.
- **A control with several values**, such as a parcel's weight and
  destination: a `form` kind whose value is an object, a row with several
  widgets. Whether one value per control will do until then is open.
