# Transitions with more than twelve inputs or outputs

The Cyberpunk2020-Simulation game's proposal of 2026-10-15, written after
its fight refactor met the cap of twelve positions. Reviewed the same day by
the planning thread with the owner: R3, the cap raised to 16, stands and is
built (as R1 of `BINDING_BY_NAME.md`); R1, R2, D1 and D4, a `Group` wrapper,
were replaced by binding by name, which takes this document's §1 problem
and §2 till as its own. The cap is `for_each_arity!` in
`petritype/src/arity.rs`; DESIGN §5 states it.

## 1. The problem

A transition's input and output tuples, and the traits over them, stopped
at twelve positions. The game's firefight had moved what were fields on a
fighter token into actor-keyed places (nine mechanics states read through
`SurveyEdge` and changed through `DrainEdge`), so its busiest transitions
sat exactly at twelve inputs or outputs, and the next slice, the character
condition cluster, would need 14 to 16 inputs and 13 to 15 outputs. Every
way of staying under the cap was worse than the cap:

- **Bundle** several states into one token: this hides from the viewer what
  the places were made to show, and a change of one state drains and
  re-emits the bundle.
- **Split** a transition into two firings: the net then shows a stage that
  exists only to dodge a tuple limit.
- **Read inside the body** through the net: bodies have no net, and an edge
  is what the viewer draws and what `restore_tokens_on_failure` protects.

The Python runtime has no cap: its edges are lists.

## 2. The example: a till

One transition, `Serve`, reads fourteen places and writes thirteen. Inputs:
`Orders` (`TakeEdge`, the customer's order), `Till Open` (`SnapshotEdge`, a
marker), `Prices` (`Param<Prices>`) and eleven shelves `Shelf 1` to
`Shelf 11` (`SurveyEdge`, each a list of item names, possibly empty).
Outputs: `Receipts`, `Restock 1` to `Restock 11` (an item name for every
shelf the order emptied, usually none) and `Served` (the customer's name).
The body prices the order from what is on the shelves and writes one
receipt, one `Served` and a restock request for each shelf now empty.

Script: with every shelf holding two items and `Orders = [Ada: milk,
bread]`, a step gives one receipt, `Served = [Ada]` and no restock. With a
shelf holding one item and an order that takes it, that shelf's restock
place gets one token and the others none. With `Orders` empty, `Serve` is
not fireable however full the shelves are.

## 4. Requirements

- **R1, R2. Grouped inputs and outputs**: a `Group` wrapper making several
  edges, or several output places, one position, flattened for everything
  downstream. Not built: replaced by binding by name.
- **R3. Raise the flat cap to 16**, where Bevy's `IntoSystem` and axum's
  handlers stop, measuring the compile time and keeping 12 if 16 costs more
  than a few seconds. Built (As built, below).
- **R4, R5.** Diagnostics and docs for groups. Not built, with groups.
- **R6. Python**: nothing, lists have no cap.
- **R7. Non-goals**: a derive over a struct of edges (D3), and a dynamic,
  untyped transition form.

## 6. Expected results

The §2 net builds and runs with fourteen inputs and thirteen outputs:
`Serve` fires on one order, writes one receipt and one `Served`, restocks
only an emptied shelf, and is not fireable while `Orders` is empty whatever
the shelves hold. The topology lists fourteen input edges and thirteen
output edges for it, with no trace of grouping.
`assert_no_source_transitions` still sees the one `TakeEdge`. A failing
`Serve` restores the order (a take) and nothing else, since the surveys
consumed nothing.

## 7. Decisions

- **D1 Form**: groups plus a raised cap. Only the cap was built.
  Alternatives weighed: the cap alone (16, 24 or 32; each arity is one impl
  per trait), or groups alone with the cap kept at 12.
- **D2 The flat cap**: 16, or 24 if compile time allowed. 16 was built.
- **D3 A derive macro for a struct of inputs**: later, if groups read
  badly. Binding by name later derived from a struct of values instead.
- **D4 Name**: `Group` (or `Bundle`, `Edges`, `Many`). Not built.

## As built

Built 2026-10-15 on the branch `arity-16`. `for_each_arity!` runs its macro
for arities 0 to 16; the edge, body and output macros were unchanged and
emitted twelve impls per arity, thirteen since binding by name added
`TupleOfPlaces`. No API, behaviour, wire or diagnostic changed.
`petritype/tests/arity16.rs` holds the §2 till written flat with the §6
checks, and a test at the cap: sixteen `TakeEdge`s in, sixteen places out,
the body reversing its inputs so that positions 12 to 15 must land where
they were declared.

**One difference from §6.** "Fourteen input edges" counts the
`Param<Prices>`, an input position but not an edge of the net (DESIGN §10):
the topology lists thirteen input edges and the price list under `params`.

**Compile time.** `cargo clean -p petritype`, then `cargo build -p petritype
--features serde` (debug, dependencies built; rustc 1.98.1, arm64, 14
cores, on a machine shared with other builds, so each side ran twice under
the same load). The library took 1.32 s at the cap of 12 and 1.41 s at 16,
each the mean of six runs: about 0.1 s, or 7%, for the four arities. The
tests build moved less than its own noise. R3's condition held with room to
spare.
