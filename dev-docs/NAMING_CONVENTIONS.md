# Naming conventions

The words the two libraries share. Each rename and its reason is in
`API_MODEL.md`, "Names"; the exact identifiers are in the code.

## Principles

1. **The Petri net literature's term where one exists**, and never a term
   in a sense the literature does not give it. Where none exists, plain
   words.
2. **One name for one thing in both libraries.** A name differs only where
   a language forces it: Rust has no type named bare `Arc`, and a Rust
   body takes its inputs by position, so each Rust arc declares its name.
3. **A name comes from the concept**, not from a library underneath.
   Python's `...Node` and `...Graph`, which came from its graph library,
   went in stage 2.
4. **No aliases.** An old name is gone when its new one lands.

## Vocabulary

| Concept | Word | Notes |
|---|---|---|
| The whole thing | net | `Net` in both |
| A typed container of tokens | place | `Place` in Python, `PlaceRef<T>` in Rust; a bag, kept in arrival order only to choose the same way each time |
| A place that stands for one net | subnet place, its subnet | `SubnetPlace` in Python |
| A place of a net that the net around it may use | port | In, out, or both from stage 6 |
| An executable node | transition | `Transition` in Python |
| A connection | arc | Never "edge", which is a graph's word |
| An arc that takes a number of tokens | arc | `TakeArc` in Rust; the number is the arc weight |
| An arc that takes all | reset arc | With a least, it holds its transition back |
| An arc that reads a number, leaving them | read arc | Held, shared, until the firing lands |
| An arc that reads all | survey arc | Needs no token present |
| An arc that enables only while few enough tokens are present | inhibitor arc | Hands the body nothing |
| Which tokens an arc accepts | filter | A function; the standard ones take their arguments as data |
| A condition across a transition's inputs | guard | Handed its transition's inputs and the net's parameters |
| A named value worked out from a token | key | A string, a whole number, true or false, or a number with a fraction |
| The tokens chosen for one firing | binding | The literature's sense, and the only one |
| A struct's fields tied to arcs (Rust) | wiring | `#[wiring(..)]` |
| One execution of a transition | firing | Launched, in flight, landed or failed |
| Can fire now | enabled | Firable, for a timed transition whose delay has passed |
| The manual switch | switched on, switched off | The event is `switched` |
| Handing a taken token to an output as it is | pass on | The token keeps its id |
| A net written only at its ports, or anywhere | encapsulated, exposed | |
| A copy of a net | duplicate | |
| What a token looks like | fill | "Colour" only for a drawing's colours |
| A function that builds a net, by name | template; a net built from one is a net instance | |
| A net carried by a token, and the net holding that token | inner net, outer net | |
| The ports a body may write in a net it took | reach | |
| A set of places and transitions that only drawings read | group | Drawn open or closed |
| A widget a net declares, and running it | control, press | |
| How a conflict is settled | selector, tie-break | |
| Nothing enabled and nothing in flight, at every depth | quiescent | |

Still in today's words, to change in the stage named: `step` and the
counts (3), the stepping rules, `path` and `nested` (6), the operations'
names (8).

Kept on purpose, since each is another sense of the word: "edge" for a
graph that is not a net (Python's graph of types and functions), in
another library's names (`add_edges_from`, DOT's `edge`, SVG's
`crispEdges`) and for the edge of a box; open and closed for a group
drawn so, a connection, a file and an example's doors; the toggle widget
(`Control::toggle`); the output distribution function and Rust's
`Distribution`; colour for a drawing (DOT's `color`, `Rgb`, an example's
own `Colour`); and plan for a layout's plan (`BoxPlan`), an import's or a
load's, and in ordinary English.

## Naming arcs

An arc's name is the designer's to choose. What is enforced is small: a
name is not empty, no two arcs of one transition in one direction share
one, and in Python an input's name is the body's argument. Beyond that,
guidelines:

- An input says what the token is to the body: `order`, `courier`.
- An output says what the body returns there. It may be the thing
  (`invoice`), where it goes when the body chooses between places for the
  same kind of thing (`depot`, `central`), or what is done to the token
  (`deliver`, `condense`).
- A name that only repeats its place's adds nothing; prefer one that
  says more where there is one.

## Rust-specific conventions

- Getters are bare nouns (`count`), setters `set_` (`set_switched_on`);
  `switch_on` and `switch_off` are sugar over the setter.
- Variants carry no `Error` suffix (`FiringFailed`, `TooManyFirings`);
  top-level error enums do (`BuildError`, `NetError`, `CommandError`).
- Ids: `PlaceId`, `TransitionId`, `TokenId`. Typed handle: `PlaceRef<T>`.
- A runtime error about an existing place or transition carries its id
  and a `name: String`: the name for the message, the id for a program to
  match on. Not-found errors carry the id only, `BuildError` names only,
  events ids only.
- Events are past tense: `Launched`, `Landed`, `Failed`, `Added`,
  `Removed`, `Switched`.
- One constructor per type (`new()` plus chainable methods), and one
  spelling for each thing. Sugar, if ever wanted, is a macro, not a
  second constructor.
