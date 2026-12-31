# Naming conventions

The words the two libraries share. Each rename and its reason is in
`API_MODEL.md`, "Names"; the exact identifiers are in the code.

## Principles

1. **The Petri net literature's term where one exists**, and never a term
   in a sense the literature does not give it. Where none exists, plain
   words.
2. **One name for one thing in both libraries**, differing only where a
   language forces it: Rust has no type named bare `Arc`.
3. **A name comes from the concept**, not from a library underneath.
4. **No aliases.** An old name is gone when its new one lands.

## Vocabulary

| Concept | Word | Notes |
|---|---|---|
| The whole thing | net | `Net` in both |
| A typed container of tokens | place | `Place` in Python, `PlaceRef<T>` in Rust; a bag, kept in arrival order only to choose the same way each time |
| The most tokens a place may hold, and the fewest a firing leaves | capacity, minimum | A place's alone |
| A place that holds a whole or real number | quantitative place | Planned; plain words, since the literature has a name for each kind and none for both |
| A place that stands for one net | subnet place, its subnet | `SubnetPlace` in Python |
| A place of a net that the net around it may use | port | In, out, or both from stage 6 |
| An executable node | transition | `Transition` in Python |
| A transition's own function | transition function | `TransitionFn` in Rust; never "body" |
| What decides what a firing takes | binding function | Planned; one function for token and quantitative places |
| A connection | arc | Never "edge", which is a graph's word |
| An arc that takes a number of tokens | arc | `TakeArc` in Rust; the number is the arc weight |
| An arc that takes all | reset arc | With a least, it holds its transition back |
| An arc that reads a number, leaving them | read arc | Held, shared, until the firing lands |
| An arc that reads all | survey arc | Needs no token present |
| An arc that enables only while few enough tokens are present | inhibitor arc | Hands the transition function nothing |
| Which tokens an arc accepts | filter | A function; the standard ones take their arguments as data |
| A condition across a transition's inputs | guard | Handed its transition's inputs and the net's parameters |
| What says which token goes along which output arc, in what order | placement function | Named; handed the transition function's result alone; answers a placement, an ordered list of output arcs and tokens |
| A named value worked out from a token | key | A string, a whole number, true or false, or a number with a fraction |
| The tokens chosen for one firing | binding | The literature's sense, and the only one |
| A struct's fields tied to arcs (Rust) | wiring | `#[wiring(..)]` |
| One execution of a transition | firing | Launched, in flight, landed or failed |
| The start and the end of a firing | launch, land | The literature's start and end; one that ends otherwise has failed |
| A firing chosen, its tokens kept from rivals, its function not started | reserve | The literature's reserved tokens of timed nets; for a transition that `waits_for_launch`, until a launch is asked for |
| What names one firing | firing id | Counted per net, never used twice in it |
| Its own conditions hold | enabled | Switched on, arcs and guard satisfied, its firing within its places' limits and its auto-concurrency |
| May fire now | firable | The literature on time Petri nets: enabled, any delay passed, and not outranked |
| Held back by a transition of higher priority | outranked | Plain words: the literature has none |
| How many firings of one transition may be reserved, in flight or between tries at once | auto-concurrency | The literature's term; 1 unless declared |
| How many more firings a transition could start now | enabling degree | The literature's term; 0 for one enabled only by tokens in use |
| Every firing that can start now, launched together | step | The literature's maximal step; one firing is `fire` |
| The real time one firing may take, from its launch | real-time limit | Plain words; the net's clock is for timed transitions |
| A transition function run on the engine's own thread | inline | Plain words; any other runs on a thread of its own, or as a task where it is async |
| The most transition functions running on threads at once, over a tree of nets | thread limit | Never "capacity", which is a place's |
| A failed firing's function, let run on | abandoned | Its tree launches nothing until it returns |
| Kept by a firing: a token it reserves or reads, a net such a token carries | held | A held net fires nothing and takes nothing in until the firing ends; a net is held still while a transition around it waits for its token |
| The manual switch | switched on, switched off | The event is `switched` |
| Handing a taken token to an output as it is | pass on | The token keeps its id |
| A net written only at its ports, or anywhere | encapsulated, exposed | |
| A copy of a net | duplicate | |
| What a token looks like | fill | "Colour" only for a drawing's colours |
| A function that builds a net, by name | template; a net built from one is a net instance | |
| A net carried by a token, and the net holding that token | inner net, outer net | |
| The places of a carried net a transition function may change, as its arc names them | reach | |
| A set of places and transitions that only drawings read | group | Drawn open or closed |
| A widget a net declares, and running it | control, press | |
| How a conflict is settled | selector, tie-break | |
| No work outstanding in a net or in any net inside it: no transition enabled and no firing under way | quiescent | It does not say that the net reached its goal |
| What a place of a net holds when the net has reached its goal, as the net declares it, and a net that meets all it declares | completion criterion, completed | The literature's final marking gives every place's tokens; a criterion bounds one place |

Still in today's words, to change in the stage named: `path` and `nested`
(6), the operations' names (8).

Kept on purpose, each in another sense: "edge" for a graph that is not a
net, in another library's names (DOT's `edge`) and for the edge of a box;
open and closed for a group drawn so, a connection, a file and an
example's doors; the toggle widget (`Control::toggle`); colour for a
drawing (DOT's `color`, `Rgb`); and plan for a layout's plan (`BoxPlan`)
and in ordinary English.

## Naming arcs

An arc's name is the designer's; `rules/arcs.md` 1 says what is enforced,
and in Python an input's name is the transition function's argument.
Guidelines:

- An input says what the token is to the transition function: `order`,
  `courier`.
- An output says what the function returns there: the thing (`invoice`),
  where it goes when the function chooses between places for the same kind
  of thing (`depot`, `central`), or what is done to it (`deliver`).
- A name that only repeats its place's adds nothing.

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
- Events are past tense: `Reserved`, `Launched`, `Landed`, `Failed`,
  `Added`, `Removed`, `Switched`.
- One constructor per type (`new()` plus chainable methods); sugar, if
  ever wanted, is a macro, not a second constructor.
