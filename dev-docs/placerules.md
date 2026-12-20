# The rules of a place's limits

Stage 4 of `API_BUILD_PLAN.md`: a place's capacity and minimum, room
reserved at launch, and how many tokens an output arc may carry. The
model is in `API_MODEL.md`, "Places". This file collects the rules in the
fewest words that settle every question the stage has. Each part is
marked: **model** (decided with the model, 2026-12-01), **decided**
(Oleg, on a question put to him), **accepted** (a proposal he took), or
**proposed** (not yet his, built on unless building shows trouble).

## The steps

1. **What an output arc declares** (rules 3 and 6): built in both
   libraries, 2026-12-12; the viewer compiles against it.
2. **Place limits** (rules 1, 2, 4, 7 and rule 5's callers): capacity and
   minimum, room reserved at launch, "all", the refusals. Built in both
   libraries, 2026-12-12; the viewer compiles against it.
3. **Carried nets** (rule 5's reach, and rule 6's token moved into a
   port): built in both libraries, 2026-12-12; the viewer compiles
   against it.
4. **The wire**: what steps 1 to 3 built, told in the topology, the
   state, the notifications and two error codes; `depot` and `trays` gain
   limits. Built in both libraries, 2026-12-12. The net `kiln`
   (recording 28) shows the limit mechanics those two cannot.
5. **The viewer**: limits and outlines in a place, what an output arc
   declares, why a transition is held back.
6. **Examples and documents.** The shared examples that are not recorded
   declare the same in both libraries (match-up's "a token or nothing",
   the execution modes' passing on, the order of web-scrape's outputs).

## The rules

1. **A place may declare a capacity and a minimum.**
   - Model: the capacity is the most tokens the place may hold; a
     transition may not withdraw below the minimum.
   - Decided (Oleg, 2026-12-12): a token leaves a place only if at
     least the minimum remain, whoever takes it. A place may start below
     its minimum: it then only fills, and once it has reached the
     minimum it never drops below it. The minimum is a limit on
     withdrawing, not a promise of what the place holds.
   - Accepted (my recommendations, which Oleg took the same day): a
     caller's removal is bound as a transition's take is; a token out
     with a firing does not count as remaining, so a transition that
     takes a token and passes it back waits like any other; a load
     restores what was saved, below the minimum or not.
   - Decided (Oleg, 2026-12-12): "all" on an arc takes every token
     that may leave and that its firing has room for. So it takes all
     above the place's minimum, and no more than the output arcs that
     take their number from it have room for: a take-all that feeds a
     place with a capacity fills it and does not jam as its input
     grows. Room limits it only through such an arc, so a take-all whose
     output is one token still empties its place.
   - Proposed for that arc: a firing that took fewer than there were
     says so and names the place that limited it; it takes the oldest
     and the newest stay, as an arc with a count does; the minimum
     counts every token in the
     place, whatever the arc's filter accepts; with no declared least it
     never holds its transition back and may hand over an empty list,
     and a declared least counts only tokens that may leave; a caller's
     clear or replace is still refused whole; reading all is unchanged.
     On a place with a minimum above 0 it is not called a reset arc,
     which in the literature empties its place. The place is drawn
     "keeps 2", which reads rightly beside an arc marked "all".
   - Proposed: both are whole numbers fixed in the definition, never a
     net parameter (as decided for quantitative places); the minimum is 0
     and there is no capacity unless declared; the minimum is no more
     than the capacity; the initial marking is within the capacity; both
     are drawn on the place.

2. **What a place holds is counted over every outcome of the firings in
   flight.**
   - Model: the tokens present, those out with a firing, which keep
     their room until it lands or fails, and those coming, for which a
     firing in flight has reserved room. A firing that takes from a place
     and may produce into it holds the larger of the two there, not the
     sum. So a failed firing's tokens always fit back, and a place may
     refuse a token while it looks empty ("0 of 2 here, 2 out").
   - Proposed: a firing reserved counts as a firing launched does, from
     the moment it is chosen. A token that is read stays present and
     counts once. A port is one place, counted once for both nets.
   - Proposed (Oleg's suggestion, 2026-12-12): what is held is drawn in
     the place as faint outlines, one kind for a token out with a firing
     and one for room reserved for a token coming, each tied to its
     firing, so a drawing shows why a transition is held back; a count
     in words where there are too many to draw. The wire tells the room
     reserved in each place, by firing.

3. **An output arc says how many tokens one firing produces along it.**
   - Decided (Oleg, 2026-12-12): it takes `count`, an exact number, the
     literature's weight, as an input arc does, and 1 where it declares
     nothing. Where the transition function decides the number the arc
     declares a range instead. Either is drawn where it is not the default,
     so a plain arc always carries one token, and a transition that answers
     along one of two arcs shows `0..1` on each. A launch reserves the count
     or the range's most. This replaces the model's "a most, not a weight".
   - Model: a range with no most may not point at a place with a
     capacity, refused when the net is built.
   - Proposed: a range is written `at_least` and `at_most`, the most a
     number or `"any"` (our word, not the literature's); a firing that
     produces a number its arc does not allow fails, kind `result`, its
     tokens put back; a transition function's type that does not fit the arc
     is refused when the net is built, where the type tells.
   - Decided (Oleg, 2026-12-12): an output arc may take its number
     from a named input arc in place of stating one, as its exact count
     or as its most. The room is reserved at launch from what was taken,
     so such an arc may point at a place with a capacity. The surveys
     found every list output in the nets to be of this kind, and none
     with a fixed count above 1.
   - Proposed: an arc that passes on carries all its input arc took
     unless it declares a range; only an arc that takes can be named,
     since reading is not limited by room.

4. **A transition is enabled only if its firing fits.**
   - Model: each output place with a capacity has room for the arc's
     most, counted as rule 2 counts; the room is reserved at launch and
     held until the firing lands or fails, the unused part given back at
     landing. Landing never waits, no firing is reversed, and no place
     goes over its capacity.
   - Proposed: and each place it takes from stays at or above its
     minimum. A transition held back by a limit is not enabled, and is
     told why, naming the place, wherever a transition's standing is
     told: a refusal, the state, the viewer. The enabling degree counts
     room as it counts tokens.

5. **Nothing from outside a firing breaks a limit.**
   - Model: a caller's inject into a full place is refused.
   - Proposed: so is every other write from outside a firing that would
     take a place over its capacity or under its minimum: a put, the
     commands that put several tokens or replace a place's, a load, a
     removal. Refused whole, nothing changed, with a refusal of its own
     (`place_full`, `below_minimum`). A transition function's write into a
     net its token carries is checked as it is made, counting its earlier
     writes, and a refused one fails its firing as the function's failure.
     The check is exact: the function's writes land together with its
     firing, and nothing else changes a net while a firing holds it.
   - Accepted (Oleg leans to it, 2026-12-12; built on, and brought back
     if building shows trouble): an input arc that reaches a port with a
     capacity declares the most its transition function writes there, in the
     output arc's words. Only a token whose net has that room is taken; the
     room is reserved at launch and the unused part given back at landing. A
     transition function that writes more, or writes into a port with a
     capacity that its arc declares no most for, fails its firing. A net
     arrives in a token, so the net around it does not know its ports when
     it is built. Proposed: the most is for each net taken, since each has
     its own port.
   - Decided (Oleg, 2026-12-12): every place a transition function changes
     in a carried net is named in the arc's reach (`reaches`, `reaching`),
     whether the net is exposed or encapsulated, a removal as a write. Until
     now only a port of an encapsulated net had to be named, and a
     transition function wrote any place of an exposed net with nothing
     declared. An encapsulated net is still reached only at its ports.
     Reading stays free.
   - Decided (Oleg, 2026-12-12): a net arriving in a place, the initial
     marking included, is refused when an arc there reaches one of its
     ports with a capacity and declares no most; the refusal names the
     arc. So the fault shows when the first net of that kind arrives,
     at build if it is in the initial marking, and never as late as a
     rare firing's write. Always at build needs the place to say which
     templates its nets are built from: decided in principle the same
     day, for stage 7 (`API_BUILD_PLAN.md`).

6. **A token is passed on only along an output arc that declares it.**
   - Decided (Oleg, 2026-12-12): the arc names the input arc whose
     tokens it passes on. Every token along it is one that input arc
     took, and a token is passed on along no other arc; a firing that
     does otherwise fails. It is drawn and told on the wire, so a token
     that keeps its identity and a new one are told apart in the
     drawing as they are in the code.
   - Proposed: the transition function still says which tokens it passes on
     where it chooses among several. A token moved into a carried net's port
     goes along no output arc, so the reach declares it in the same words.
     Output arcs of one transition may share a place where each carries
     something else (decided 2026-12-18, `rules/arcs.md` 21).

7. **A net without limits pays nothing.** Proposed: the engine looks at
   the output side of a transition only for places that declare a
   capacity, and at the minimum only for places that declare one; a net
   that declares neither does no more work than today.

## Not taken

From the model: a failed firing that keeps its tokens until a caller
retries, puts back or discards.

## Questions to settle

Put to Oleg one at a time; each answer is written into its rule.

Questions 1 and 2, on an output arc's count, are settled in rule 3,
question 3, on passing on, in rule 6, and question 4, on the minimum, in
rule 1. Question 5, on an output arc that follows an input arc, is
settled in rule 3, and question 6, on a transition function's write into an
exposed carried net, in rule 5. None is open.

## Settled while building

Step 1, by the assistant, reported to Oleg:

- The words: `count`, `at_least`, `at_most` (a number, any, or as many
  as an input arc took) and `passes_on` in Python; the same as methods
  in Rust, `passing_on` beside `reaching`.
- A transition that answers along one of several arcs declares 0 to 1 on
  each, a placement function too. "Exactly one in all" is not said,
  and step 2 will reserve room on every such arc.
- Where the transition function's type tells, a mismatch with the arc is
  refused when the net is built; otherwise the firing fails as it lands.
- A passed-on arc's number can follow only the arc it passes on.
- Rust's `carry_on` makes a new token that takes the old one's nets, so
  it has a type of its own and goes along an arc that does not pass on.
- A token passed on into another net through a port takes an id of that
  net, as before, and its arc still declares passing on.
- Python: a transition function that returns `None` gives no arc a token; a
  count above 1 at a list-typed place is refused, since a list is one token
  there.
- Drawn at the arc's place end: `3`, `0..1`, `1..any`, `as many as X`,
  `passes on X`; nothing for the default.

Step 2, Rust, by the assistant:

- Declared on the builder, `capacity(place, n)` and `minimum(place, n)`,
  as a port's and a place's other options are; a limit on a port from the
  net around is a `PortOption`. The API calls the capacity in threads
  `threads` (`Net::threads`, `Launch::threads`), and the room left under
  auto-concurrency has no public name, so neither meets a place's; the
  wire's `capacity` is still the threads'.
- `coming` is the room a firing holds beyond its own tokens out of the
  place, so `held` is `present + out + coming`; `room_reserved` is the same
  number by place, and lists only places where it is more than 0.
- A transition function's earlier writes count as they land, together: a put
  after a removal may fill the room it freed, and a removal after a put
  keeps the minimum. The landing checks again only where a write went to a
  place with a limit.
- An arc of every token held by a limit waits while one of the tokens it
  would take is busy, not one it leaves.
- `NotEnabledReason` names the place, so it is no longer `Copy`.
- Refused at build, as both libraries agreed: an output arc's exact count
  or most, a number, above its place's capacity (`InvalidOutputCount`),
  and a take arc's count above its place's capacity less its minimum
  (`InvalidCount`, whose `why` is now a `String`), since no firing could
  ever enable the transition. A most that follows an input arc is not
  checked.

Step 3, Rust, by the assistant:

- `Reach` is one type for declaring and reading: public `place`, `count`
  (`None` for a name alone) and `passes_on`. `petritype-dot` writes
  `reaches Orders In, Bays passes on bus 0..1`, the number left out where
  it is the default.
- A transition function's change at a place its arc does not name, in an
  exposed net, is the existing `EncapsulatedRefusal::Undeclared`, its
  message no longer calling the place a port.
- A put beyond the most is refused as made, as the transition function's
  failure (`BeyondReach`); fewer than the least and the passing-on checks
  are made as the firing lands, kind `result` (`ReachRefused`, an
  `OutputFault`).
- The room lives on the firing's hold, so it lapses with the firing; the
  carried net's `holding` counts it as coming. A place of a carried net is
  named in `room_reserved` and `left_behind` by `path` (the token's place,
  its id, the net's name in it) and its own id there, as Python names it.
- A most that follows an arc of every token needs, before the token is
  taken, the larger of the entry's least and that arc's least, so a token
  with which no binding exists is passed over. Such an arc chooses after
  the arc that reaches.
- The arrival check has one home, `Net::admit_reach`, which every path
  reaches. At a port it asks the subnet's arcs and those of the net around
  through the window, which the subnet keeps from the outer build, whichever
  net the token arrives by (alignment round). Open: a window of a carried
  net, which a reach does not find by name.
- Alignment round: a most of 0 is allowed on a reach alone, for an entry
  that only removes. It reserves nothing, so a full place does not hold the
  transition back, a put there is refused as made, and it counts as a most
  on arrival; drawn `puts none`. Replaced 2026-12-14 by an entry that
  states its removal (`reachrules.md`).

Step 4, both libraries, by the assistant:

- The topology tells a place's `capacity` and `minimum` (above 0), every
  output arc's `count` or `at_least` and `at_most` (`count: 1` by
  default), its `passes_on`, and each reach entry in the same words.
- The state tells `out` and `coming` at a place with a capacity, a
  firing's `room_reserved` and `left_behind`, a carried net's place by its
  `nested_id`, and `held_back` where a limit alone holds a transition
  back, in `enabled` too. `reserved` and `launched` carry the firing's
  two lists.
- A write from outside a firing is refused `place_full` or
  `below_minimum`. Room at a port moves both nets' versions; a carried
  net's version does not move as its token is taken, so its `coming` is
  read from the outer firing's `room_reserved`.
