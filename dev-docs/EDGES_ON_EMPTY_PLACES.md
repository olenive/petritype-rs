# Input edges that accept an empty place

The Cyberpunk2020-Simulation game's proposal of 2026-10-14, revised after
the owner's review, and built the same day in both runtimes and the viewer:
`DrainEdge` and `SurveyEdge`, `drain` and `survey` on the wire. DESIGN §4.4
("Edges on empty places"), §6.1 and §19.3.14 describe the Rust side,
PROTOCOL.md §5.1 and §5.2 the wire, and petritype-bevy's DESIGN §3.10 the
viewer. The code: `EdgeKind::requires_presence` in `petritype/src/edge.rs`,
`petritype/tests/slice22.rs`, and the `shop` and `traffic_light` examples.
This file keeps the reasons, the requirements by id, and what each track
settled.

**The example split, 2026-10-16.** The owner split the example of §2 in
two. The shop keeps only the survey: `Price Order` reads the promotions and
leaves them running, and `Day End`, `Expired` and `Close Day` are gone. The
drain has an example of its own, a traffic light whose `Go` takes every car
waiting while the light is green (`petritype/examples/traffic_light.rs`,
the conformance net `traffic-light`, the transcript
`08_traffic_light.json`). The same day the light became one place, `Light`,
holding the colour, with two transitions: `Go`, guarded on green and
someone waiting, drains the cars and reads the light, and `Change`,
unguarded, cycles it.

## 1. The idea

Every input edge before these held its transition back until its place had
a token. That is right for a token the transition works *on*, and wrong for
a place it only needs to *look at* when something is there: every
promotion running, every subscriber to notify, everyone on overwatch, where
none is a good answer. The workaround was an "empty twin", a second
transition without that edge, guarded on the place being empty: *k*
optional places read by one transition need 2^k twins, which is where the
game's fight refactor stopped. The other workaround, one token holding the
collection as a list, is right while the collection is an aggregate, and a
reader with an aggregate keeps it. It stops being right when the members
must be tokens of their own: a keyed edge selects them, they move to other
places, a viewer shows them one by one. That case is what these edges are
for.

`DrainEdge` consumes every token in its place, zero or more, and
`SurveyEdge` clones them all and consumes nothing; neither holds its
transition back. In Petri-net terms the first is a *reset arc*, a standard
extension that leaves the enabling rule alone, and the second a pure data
dependency with no effect on enabling.

## 2. The example: a shop

As proposed, and left as it was written before the split. Places hold
strings: `Orders`, `Promotions` (usually none), `Day End` (a marker when
the shop closes), and the outputs `Priced`, `Discounts Applied` and
`Expired`. `Price Order` takes an order and surveys the
promotions, returning the order for `Priced` and one `"{promotion} on
{order}"` per promotion for `Discounts Applied`; the promotions stay where
they are. `Close Day` takes the marker and drains the promotions, returning
one `"{promotion} expired"` each. A shop with no promotion running still
sells things, and `Price Order` waits for an order however many promotions
run. The game's overwatch has the same shape: `Price Order` is `Fire`,
`Close Day` is `Lapse Watch`, `Promotions` is `On Overwatch`; the example
is a shop rather than overwatch so that it reads without wargame
vocabulary.

## 4. Requirements

- **R1. Two edge kinds.** `DrainEdge<T>` consumes and `SurveyEdge<T>` clones
  every token, oldest first, zero or more, each as a `Vec<T>`.
  `EdgeKind::{Drain, Survey}`: the drain consumes, neither is keyed or
  mutates. A survey is refused at build on a `place_no_clone` place and
  from a nested place, as a snapshot is. Built. The refusal is
  `SnapshotOfNoClonePlace` rather than a sibling, since its message is true
  of a survey, which snapshots every token, and a sibling would be a second
  name for one rule; a nested place is a no-clone place, so the same check
  refuses a survey of one.
- **R2. They never hold a transition back.** `EdgeKind::requires_presence()`
  is false for them, and the fireability scan skips the presence check for
  such an edge; a guard can still hold the transition back. Built. Since
  0.3.0 the read-all edge is a third such kind.
- **R3. The source rule treats them as reads.** A drain may consume
  nothing, so it does not satisfy `assert_no_source_transitions`: a
  transition whose only place-backed input is a drain is a source and fires
  for ever on an empty place. Built, for the source rule and the acyclicity
  walk alike: both count only the edges that always take a token, as the
  Python track does by hand (R8). That keeps the termination proof sound:
  every transition still has an edge that always takes a token, fed only
  from upstream of it in the walked graph, so it fires no more often than
  that place is fed, however many tokens a drain carries round. A loop
  closed only by a drain is therefore not reported as a cycle.
- **R4. Firing.** A drain launches as a take-all does, `Fired.consumed`
  lists its tokens (maybe none), and a restore puts them back at the front,
  oldest first, with their ids. A survey moves nothing, and a firing whose
  only reads are snapshots or surveys stays detachable. Built.
- **R5. Info and topology** carry the two kinds, with no filter. Built.
- **R6. Wire.** `edges[].kind` gains `drain` and `survey`; an older reader
  draws an unknown kind as a plain edge. Built. Both tracks ran (D2), so the
  Python track wrote PROTOCOL.md §5.1, and amended §5.2 (`fireable` asks
  every input place to be non-empty "but one read through a `drain` or
  `survey` edge") and §11 (the `shop` conformance net). The transcript
  `07_empty_place_edges.json` replays in both runtimes.
- **R7. Viewer.** The mirror maps the two strings; the colour follows
  `consumes()` and the dashes `is_keyed()`, so a survey draws as a
  non-consuming edge and a drain as a consuming one; an edge that accepts an
  empty place has a hollow arrowhead (D5); the inspector prints `Drain` or
  `Survey`. Built in petritype-bevy (As built (Bevy)). `petritype-dot` draws
  the same mark, `arrowhead=empty` with `*`.
- **R8. Python parity** (D2). `DrainEdge` subclasses
  `ArgumentEdgeToTransition`, as `TakeWhereEdge` does, with its argument
  annotated `list[T]` and checked at build, since a plain `T` has nothing
  sensible to receive from an empty place; `SurveyEdge` subclasses
  `SnapshotEdge` and differs from it only in not requiring presence. The
  presence check skips both, and the source and cycle analyses leave the
  drain out by hand. Built (As built (Python)).
- **R9. Non-goals**: keyed zero-or-more variants (D4), a mutating
  zero-or-more edge (D3), a cap on how many tokens an edge takes, and a body
  returning a token to the front of a place (D6). Held.

## 7. Decisions

- **D1 Names**, taken 2026-10-14: `DrainEdge` and `SurveyEdge`. "Drain" is
  the `Vec::drain` idiom: it empties the place and yields zero or more.
  "Survey" looks over whatever is there, possibly nothing. Rejected:
  `TakeAnyEdge` and `SnapshotAnyEdge`, since in Rust `any` means at least
  one, and `TakeAll` beside `TakeAny` reads as all beside one, which is
  `TakeWhere`'s job; `TakeAllOrNoneEdge` and `SnapshotAllOrNoneEdge`,
  unambiguous but long; a modifier on the existing kinds
  (`TakeAllEdge(p).or_empty()`), which keeps the enum smaller but hides the
  difference from `match` arms and from the wire.
- **D2 Python parity** in the same round, as two independent tracks with
  the wire strings as the one shared contract. Taken.
- **D3 A mutating zero-or-more edge** (borrow every token in place, ids
  kept): no. The game rates it high, but a whole-queue borrow is a larger
  change, and `requires_presence` leaves room for it. Not built.
- **D4 Keyed zero-or-more variants** (`DrainWhereEdge`, `SurveyWhereEdge`):
  no; they would reuse R2's predicate. Not built.
- **D5 The viewer's mark** for an edge that accepts an empty place: a hollow
  arrowhead, cheap enough, with the inspector's text as the fallback. Taken.
- **D6 Returning a token to the front of a place** from a body (the game's
  re-entrant plan steps take every step token and put them back in order to
  get this): a separate feature if wanted, recorded so that it is not lost.

## As built (Rust)

Slice 22, 2026-10-14: R1 to R6, with the choices noted under each
requirement. The details the document left open were settled with the
Python track through the shared contract: every place of the shop is a
serializable `String`, so that the wire carries every place's tokens
(since 2026-11-28 `inject` reaches only its ports, `Orders` and
`Promotions`), and `Price Order` returns positionally, the order into slot
0 and the discounts into slot 1, so that the wire lists both.

## As built (Python)

Built 2026-10-14 on petritype's branch `empty-place-edges`. `DrainEdge`
subclasses `ArgumentEdgeToTransition` and `SurveyEdge` subclasses
`SnapshotEdge`, as R8 asks. What differs:

- R1: Python has no `place_no_clone`, so no no-clone error. A survey of a
  nested place is allowed, as a snapshot is, because a deep copy of a net
  mints a new net.
- R1 and R8: `SurveyEdge` also needs a `list[T]` argument, checked at build
  like the drain's, since R8's "already yields every token" holds in Python
  only for a list-annotated argument, and R1 gives the survey `Vec<T>`. For
  both kinds this check replaces the general argument type check, so a
  place of lists drains into `list[list[T]]`.
- R2 is `ExecutableGraphCheck.requires_presence(edge)`. R3: both static
  checks leave drains out by hand; the source rule's message reads "no
  ArgumentEdgeToTransition input other than a DrainEdge".
- R4: Python has no "detachable" to keep. R5: it has no `TransitionInfo`;
  the runner's topology is the info. R6: PROTOCOL.md was edited directly,
  with §5.2's `fireable` amended since it would otherwise be false. R7: the
  Graphviz renderer gives both kinds a hollow arrowhead. R8: `@petri_net`
  declares no edges, so the decorator needed nothing.
- The shared transcript adds a `get_token` of each output token after the
  final `get_state`, because labels are masked and only those reads pin the
  expected values.

## As built (Bevy)

Viewer slice 11, 2026-10-14 (petritype-bevy DESIGN §3.10): R7 as written,
plus one rule R7 did not name. Under a projection the mirror's doubt rule
counts a drain as taking any number of tokens, as a take-all, since a
firing through a drain may have taken hidden tokens that its `consumed`
leaves out. D5's head is the open head's two strokes closed by a third,
chosen by `!kind.requires_presence()` apart from the dashes, and left empty
rather than filled with a backdrop colour: Bevy's gizmos fill nothing, so an
empty head shows whatever the edge is drawn on, in either theme, and cannot
pick the wrong backdrop.
