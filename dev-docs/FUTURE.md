# Future additions

Things the owner wants Petritype to have later. None is being built. The API
model (`API_MODEL.md`) must not rule any of them out. Add to this list
freely; an entry moves out when it is designed.

- **Analysis of nets.** The field's main strength: showing that a net
  cannot reach a dead marking, that a place stays within a count, that a
  pipeline always finishes (soundness, for workflow nets). A structure
  that exports cleanly to the standard exchange format (PNML) could let
  existing tools do this.
- **Quantitative Petri nets**, in the sense of systems biology (Heiner,
  Gilbert): one structure read three ways, with no time, with random
  delays, or with continuous flows. The owner wants this; the model must not
  block it. What it adds to quantitative places:
  - A **rate** on a transition: a registered function of its inputs'
    amounts and the net's parameters, the guard's rule again, with
    standard ones (mass action). An added field of the definition.
  - **Stochastic:** whole numbers, a random delay drawn from the rate, a
    timed transition's delay with its tokens open to a rival (a race),
    and randomness the engine owns and seeds.
  - **Continuous:** real numbers, every rate integrated together between
    events: a structured way of writing ordinary differential equations,
    and with ordinary transitions beside it a hybrid net. Space, for
    partial differential equations, is cut into cells; a quantitative
    place that holds an array suits that better than a place per cell.
    Continuous change has no launch and landing, so callers get samples.
  - A place must be able to shape a rate without being taken from (the
    Snoopy tool's modifier arc), so quantitative places need arcs that
    read an amount; these are built with the places.
  - Not asked for: the same digits from the two libraries, or from two
    runs (the owner); agreement is within a tolerance.
- **Fusion places.** One place shared by several modules, such as sibling
  subnets.
- **Hosting across machines.** A transition function, or a whole subnet,
  run on another machine, with hosting kept apart from the net's
  definition (as a pipeline tool would, without tying the logical net to
  its hosting). The model keeps this possible; the hard parts (a machine
  that dies mid-firing, exactly-once delivery across a boundary, a viewer
  merging several runners' events, a full In port telling its sender to
  wait) belong to a hosting layer outside the library.
- **Invocation transitions.** A transition whose function is "run this
  template to a dead marking": tokens are handed to a new net instance at
  launch and its results handed back at landing, as arguments and results
  of a call. The third way of putting one net in another, beside a net
  held in a subnet place (long-lived, tokens in and out at any time) and a
  net carried by a token. Transition functions written this way exist
  today in both libraries, but the library cannot see the inner net, so it
  is not drawn, reported or stepped. Declared, it needs only the template,
  which places take the arguments, which give the results, and when it is
  finished. It lets a transition be defined wholly as data, and is the
  simplest thing to host on another machine. One of the five hierarchy
  constructs of the first coloured Petri net proposal.
- **A visualizer option that makes ports stand out.**
- **Clocks that run at different rates inside one tree** (the owner,
  2026-12-30). A net inside would declare a rate against the clock of
  the net around it, as for the characters of a game whose time runs
  slower. Time is still moved only at the outermost net, and each
  reading inside is worked out from it. Today different rates need
  separate trees. Open: what is due next across the tree, which clock
  an observer is told instants in, what a save keeps, and how it meets
  firing over time.
- **A transition function run elsewhere is outside the thread limit.**
  Once a transition function, a transition or a whole net can run on
  another machine (above), it uses none of the thread limit of its net or
  its runner, and the designer must be able to say so for a transition or
  a net (the owner, 2026-12-07). Today an inline or async transition function
  uses none, and `per_thread` counts many calls for each thread; work sent
  elsewhere will want a limit of its own.
- **Killing an abandoned function.** A function on a thread that runs
  past its real-time limit runs on (an async one is stopped), and its tree
  launches nothing until it returns; one that never returns blocks it
  until the program ends. Neither language can safely stop a function
  on a thread, so killing one means running transition functions in a
  process of their own: tokens and results copied across, no memory shared
  with the program, a dearer firing (the owner, 2026-12-07). A transition
  function can end itself by asking its firing whether it was abandoned,
  and the viewer says plainly that the net is blocked.
- **More of async functions in Rust** (decided 2026-12-18, not built):
  - a "local" kind, whose future need not be `Send`, launched only on an
    executor that says it runs on the calling thread;
  - a wait that is itself awaited, for a program whose executor runs on
    the calling thread;
  - an async function that reaches into the nets its tokens carry, or on
    a transition with an arc that cancels what is reserved there, both
    refused when the net is built for now;
  - a struct of arcs from `#[derive(Inputs)]` taken by
    `transition_async`, its fields owned loans: `InputArc` requires the
    borrowing extraction, so it needs async twins of `InputArc` and
    `InputArcs`, `Reads` for the loan types and a second derived impl.
- **Fewer refusals of a step that waits.** On a calling-thread spawner a
  step asked to wait is refused wherever a firable transition is async,
  even one that waits for its launch, which a step only reserves. Left
  strict for now (2026-12-18); leaving those out is a possible loosening.
- **Specialising a net.** For a net that makes frequent decisions with
  short functions, where the engine's choosing costs more than the
  functions it calls. One net is kept: it runs through the library
  while it is developed and drawn, and runs of forced firings, where no
  input and no competing transition can change what comes next, are
  replaced by direct calls of the same transition functions. The engine
  stays in charge everywhere else. What a specialised section did can
  still be told: firing by firing while something observes the net, and
  as counts otherwise, since recording every firing could cost more
  than the firings themselves. The name is the compiler literature's,
  for an interpreter specialised to one program. The fusing step alone
  is the Petri net literature's agglomeration (Berthelot's reductions),
  whose published conditions it would take. Not designed. What it would
  have to respect:
  - It is a second executor, so it belongs in the library beside the
    engine, with one test suite holding both to the same behaviour
    after every input, not only at the end.
  - It accepts a section of a net only when every feature the section
    uses is one it is known to reproduce, and says why it left each
    other section to the engine.
  - Making the engine's own choosing faster comes first; if that is
    enough, nothing is specialised.
- **Output alternatives.** A transition could declare which of its
  output arcs occur together: for example that each firing puts a token
  along `even` or along `odd`, never both and never neither. Today each
  output arc declares only its own least and most, so a drawing cannot
  tell "one of these" from "any of these", room is reserved for all of
  them, and a result along both is accepted. Declared alternatives would
  be drawn, a result outside them would fail its firing as an
  unplaceable result does, room could be reserved for the largest
  alternative and not for the sum, and a net's structure could be
  followed without running a function, which specialising a net needs.
  Not designed. It is a new declaration on the transition, so it waits
  for a net that needs it.
- **A place whose tokens are not saved.** A place could declare that its
  tokens are deliberately left out of a save and made again after a
  restore: a connection, or a cache that is dearer to write than to work
  out. Today every place's tokens are saved or the save is refused. Not
  designed: what makes them again, and what a transition that needs one
  does until then.
- **A secret value type.** A value that is never shown, logged, drawn or
  saved, for a key a transition function needs. A parameter is saved and
  shown, so it holds none, and today a program hands a secret to a function
  through what the function captures. Not designed: where such a value
  lives, and how a restored net is given it again.
- **A simulated clock that declares its step** (decided 2026-12-24, not
  built). Every instant is a whole millisecond of a calendar date today.
  A simulated clock would say what one step is, a femtosecond or a year,
  and tell its instants as a count of whole steps from its start; the
  real clock keeps milliseconds and dates. Instants stay whole numbers,
  so firings due at one instant stay in one order in every library.
- **A refused write with its names styled in the viewer.** Today it is the
  library's one sentence, its names unstyled: each further reason on the
  wire (`data.also`) has a code and a message and no typed fields. Giving
  them fields changes both runners and `PROTOCOL.md`.
- **An observer that changes its net** (decided against for now,
  2026-12-24). An observer only reads; switches and controls direct the
  flow through a net. Allowing it would need a design for the order in
  which other observers hear events, for a write made in the middle of
  another write, and for what a call made from an observer returns.
- **A step that takes the net's turn.** Among nets that take turns a `step`
  is no turn, as a fire that names a transition is none; only a fire that
  names none takes turns (decided 2026-12-25). So a designer chooses by the
  call a button makes: one speeds up the net's normal order, the other steps
  in. A parameter on the net by which a step takes the net's own turn waits
  for a use that the calls cannot express.
- **A level for every function at a token place** (decided for
  quantitative places 2026-12-25, not built for tokens). At a
  quantitative place every designer function that names an arc is handed
  the arc's number with the level of its place, so a guard or a priority
  function can judge how full a place is. At a token place only the
  binding function is handed a level. Token places should follow, in all
  three libraries, so that the two kinds of place agree.
