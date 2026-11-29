# Binding a transition's inputs and outputs by name

Written 2026-10-15 by the planning thread, after the review of
`TRANSITION_ARITY.md`, and built the same day: R2 to R9 as slice 23 on the
branch `binding-by-name`, R1 on a branch of its own. It takes that
document's problem (its §1) and its cap (its R3, here R1), and replaces its
`Group` (its R1, R2, D1, D4) with binding by name. DESIGN §4.4 ("Binding by
name"), §4.5 ("Named"), §5 and §16 describe what was built; the derives are
in `petritype-derive`, `Reads` in `petritype/src/edge.rs`, `Accepts` in
`body.rs`, and the hidden engine traits in `petritype::binding`. This file
keeps the reasons, the requirements by id, and where the build differed.

## 1. The problem, and the shape of the answer

Binding by position goes wrong at the sizes a game reaches (twelve to
sixteen positions each way): every insertion shifts every later parameter,
and two positions of one type swap silently. A struct of edges, the obvious
fix, ties the function to how each place is read, so it cannot be reused in
a net that reads differently. The owner's requirement was a library of
domain functions, each wired into several nets in slightly different ways,
so the function's structs name no place and no edge kind.

Three ways to bind a function to a net, on either side, are the vocabulary:
**by position** (tuples), **by name** (this document) and **by type**
(routed outputs). Inputs and outputs are both edges with a kind. The output
side has one kind, put, and its wiring is shaped so that another (replace,
put at the front, upsert by key, broadcast) can be added as a struct, as
drain and survey were on the input side. The prose says "return position"
where it said "slot"; the wire's `slot` keeps its name.

Python already bound inputs by name and outputs by type or `return_index`,
and needed nothing.

## 2. The example

A pricing library whose structs name no place and no edge kind,
`#[derive(Inputs)] Pricing { order, promos, prices }` and
`#[derive(Outputs)] Priced { order, note: Option<Note>, restock: Vec<Item> }`,
with `price(Pricing) -> Priced`, wired into two nets. The shop takes the
order, surveys the promotions and reads the prices as a `Param`. The
wholesaler, with the same function, takes trade orders by key, reads the
price list off a place with a snapshot, writes to other places and restores
on failure. An input struct is one position, so it mixes with the tuple
form beside other edges; an output struct is the whole return.

Built as `petritype/examples/pricing.rs`, the library in
`examples/pricing/library.rs` and the nets in `examples/pricing/nets.rs`.
Where it differs from the first text: every struct of edges sits inside the
input tuple, `(PricingEdges { .. },)`, since R6 was dropped; `Promo` carries
`percent: u32` so that the tests compare totals exactly; the mixed form is a
second transition of the shop net, `Price and Stamp`; and the wholesaler is
built by `build_wholesale_with(prices, body)`, generic over the body, since
`price` cannot fail and the restore needs a body that does. On 2026-10-16
the owner asked for promotions never to be drained, so the wholesaler
surveys them too, where it first drained them; the drain's example is the
traffic light.

## 4. Requirements

- **R1. Cap to 16**, on its own branch (`arity-16`) so that the owner could
  merge it alone, with the compile time measured. Built; the numbers are in
  `TRANSITION_ARITY.md`'s As built.
- **R2. An input position may bind several edges.** `EdgeSealed` describes
  into a vec and extracts from a cursor; launch, restore, the index, the
  read API, the topology and the wire see only the flat list, in
  declaration order. Built. The wrapper calls `finish()` on the cursor after
  the body, failing the firing if a position took fewer inputs than it
  described, since a token never handed to the body would otherwise be lost
  silently. No nested tuple is an `InputEdge`: it would have collided with
  R6's blanket, and nothing needs it.
- **R3. `Reads<V>`, the bound a wiring field carries.** Take, snapshot,
  take-where and `Param` read `T`; take-all, drain and survey `Vec<T>`;
  mutate and mutate-where `&'a mut T`; since 2026-11-23 read and read-where
  `&'a T`, and read-all `Vec<&'a T>`. A wrong kind fails at the literal,
  naming the field and the type it must read. Built, tied to the cursor's
  lifetime through a hidden subtrait, `binding::Extract<'a, V>: Reads<V>`,
  written out per kind rather than generated so that rustc's help shows the
  impl, not a macro. A blanket `Extract` over `EdgeSealed` compiled too, but
  gave a wrong kind a second error (E0271) naming `EdgeSealed`.
- **R4. `#[derive(Inputs)]`**, generating the wiring struct
  `<Name>Edges<F0, ..>`, one type parameter per field bounded by `Reads`,
  field order the wire order. Built, with the derive implementing the
  engine traits for the wiring directly: with a core blanket over a hidden
  wiring trait in reach, rustc explained the plainest mistake, a place
  handle in the tuple, as "`PlaceRef<u32>: InputWiring` is not satisfied".
  Beyond the spec: `#[binding(inputs = "..", outputs = "..")]`, so that one
  struct can derive both bindings without their wirings colliding, and the
  wiring and each of its fields take the struct's visibility, so that a
  library struct with private fields can still be wired.
- **R5. Named outputs.** `Accepts<V>` for `PlaceRef<T>` with `T`,
  `Option<T>` and `Vec<T>`, where a future output kind adds its impls;
  `#[derive(Outputs)]`; a marker `Named` beside `Positional` and `Routed`, so
  that the forms do not overlap. Built. The overlap with `Routed` was real
  for a struct deriving both, so the routed form now asks for a tuple of
  places (`TupleOfPlaces`).
- **R6. A lone struct without the tuple** (optional). Dropped (D5). The
  blanket was coherent and a lone struct compiled, but fifteen UI cases got
  worse: a one-tuple of a place handle was reported as "a transition's
  inputs must be a tuple of input edges", a closure's wrong parameter or
  arity lost rustc's expected and found signatures, and every mismatch of
  the outputs was reported as one of the inputs. Two impls in reach of every
  input tuple cause it, and `#[diagnostic::do_not_recommend]` does not remove
  it.
  A derive-generated conversion trait, tried in a prototype, kept those
  messages but moved a place handle's error to the call and named the hidden
  trait for a wrong field. `fail_inputs_without_tuple.rs` pins what a lone
  struct is told.
- **R7. Diagnostics**: a UI case for each mistake (`tests/ui/fail_inputs_*`,
  `fail_outputs_*`, `pass_inputs_*`), and the named form in the
  `on_unimplemented` texts. Built.
- **R8. Docs**: DESIGN, README and the `pricing` example. Built. Python:
  nothing.
- **R9. Non-goals**: `Group` or nested tuples as public API; a new output
  kind; arrays of edges `[E; N]` as a position (maybe later); an output
  struct inside an output tuple; a derive on enums; changes to the wire, the
  viewer, the runner or the transcripts. Held.

## 6. Expected results

`price` is wired unchanged into both nets of §2, and both run: an order
with a running promotion comes out priced with a note, a failing body's
firing is restored by `restore_tokens_on_failure`, and the mixed form
compiles and fires. The till builds by name with fourteen inputs and
thirteen outputs, as `TRANSITION_ARITY.md` §6 says. The read API and the
topology list a struct's edges in field order with no trace of the struct;
a named return is `positional`, its `slot` running from 0 in field order;
the shared transcripts replay; `assert_no_source_transitions` counts only
the always-consuming edges inside a struct; and every `fail_*` UI case
has a message a user can act on.

## 7. Decisions

- **D1** Derive names `Inputs` and `Outputs`, generated suffix `Edges`
  (alternatives `Wiring`, `Binding`). Taken.
- **D2** Trait names `Reads<V>` and `Accepts<V>` (alternatives `InputOf`,
  `OutputOf`). Taken.
- **D3** Mutate fields in v1 if the bound compiles on stable, else owned
  fields only. They are in: it compiles on stable with no `unsafe`.
- **D4** A named return is positional for the read API and the wire, with
  `slot` by field order: the order is real and the wire has no third value.
  Taken.
- **D5** The lone-struct form is attempted and dropped if it costs
  coherence or diagnostics. Dropped (R6).
- **D6** The hidden engine module is `petritype::binding`. Taken.

## As built

All of the expected results held. The till of `TRANSITION_ARITY.md` §2 is
built by name in `petritype/tests/binding.rs`, one struct of fourteen
inputs and one of thirteen outputs. Its fourteen inputs are thirteen edges
and the `Param` price list, so the topology lists thirteen input edges and
one parameter, not fourteen input edges as that document's §6 counts them.
The runner's `slot` for a named return is checked by a unit test in its
`translate` module, and the shared transcripts replay unchanged.
