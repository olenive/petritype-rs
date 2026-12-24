# Batch firing: the reasons

Batch firing is built (2026-12-14) and stated in `rules/firing.md` 29 to
35 and `rules/places.md` 20. This file keeps what the rules do not say:
why, and what was left out. All of it was decided with the owner on
2026-12-14.

Why: a chemical reaction takes its inputs in a ratio and should react as
much as fits in one firing, limited by whichever input runs short or by
the room where its products go. The first requirement is that a net
never takes too many tokens and never overflows a place.

- **On the transition, not a weight on an arc that takes all.** The
  ratio belongs to the whole reaction: one count sets what every arc
  takes and puts. So the arcs keep ordinary weights, which is how the
  literature writes stoichiometry (the stoichiometric matrix is the
  incidence matrix), and an arc that takes all still empties its place.
  A weight on such an arc would leave tokens behind under the name
  "all", and would not say what a plain arc beside it takes.
- **The name.** Batch deterministic and stochastic Petri nets have a
  batch firing whose index is shared by all its inputs and multiplies
  its outputs; there the index comes from the size of a batch token,
  here from what fits. In step semantics it is a step that holds its
  transition several times. The count is `times`, not a size: in that
  literature a batch's size is its number of tokens. "Batch arc" is
  used elsewhere for an arc that empties its place, so the word stays
  off arcs.
- **One call of the function.** One firing means one id, one call, one
  result and one landing everywhere else. A designer who wants a call
  for each time declares nothing and lets the transition fire many
  times, with a high priority if it must go first; one call for all is
  what a net could not otherwise say.
- **A guard and a filter see one time.** The count is then exactly how
  many bindings the search finds, and a guard reads the same with or
  without the declaration. A guard stays a yes or no for one binding:
  where pairing is more than a simple match, a function of an earlier
  transition takes all, puts each pair as one token and passes back the
  rest. A condition on the whole firing is not offered; the most covers
  the simple cases.
- **A read arc reads once.** It is a catalyst, a recipe or a setting.
  Where a guard pairs a taken token with a read one, a firing serves the
  tokens that go with its first read and the rest fire next.
- **A least and a most.** A most for a function that cannot take
  everything in one call; a least for a machine that runs only on a
  full load. Plain numbers, since a bound from a net parameter can be
  added later.
- **Strict first.** An arc that takes all is refused because its bound
  and the count depend on the same room, so one would have to be
  reckoned before the other. A reach is refused because the count would
  depend on the room in every net taken. Each can be allowed once a
  case shows what it should mean; some refusals are expected to prove
  too strict, and pre-empting the cases was judged worse.
- **The search is greedy.** With a guard or filters it takes the first
  binding it finds each time, so a cleverer pairing could at times fit
  one more. With plain weights the count is the largest that fits.

Left out, to add when a case shows what it should mean: a bound from a
net parameter; a condition on the whole firing; an arc that takes all or
a reach on a batch transition; telling what held the count where it is
at or above the least; a read for each time.

Still open:

- **Cost.** Each time is one more search, so a batch of n times costs
  about n squared token visits: fine for hundreds, slow for many
  thousands. A faster reckoning changes no rule.
- **Quantitative places** take the same declaration when they are built:
  a fixed amount on an arc scales by `times` as a weight does.
- **Recording 29 shows no `times` in a state**, since the harness waits
  for each firing to end; each library's own tests cover it.
