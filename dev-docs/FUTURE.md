# Future additions

Things Oleg wants Petritype to have later. None is being built. The API
model (`API_MODEL.md`) must not rule any of them out. Add to this list
freely; an entry moves out when it is designed.

- **Analysis of nets.** The field's main strength: showing that a net
  cannot reach a dead marking, that a place stays within a count, that a
  pipeline always finishes (soundness, for workflow nets). A structure
  that exports cleanly to the standard exchange format (PNML) could let
  existing tools do this.
- **Timed transitions.** A transition with a declared delay or schedule.
  Now part of the coming release and being designed (`API_BUILD_PLAN.md`,
  P9), since nets in use keep their cadences with guards that read the
  clock; this entry goes when the design is in `API_MODEL.md`. The literature has two
  schemes and the design must hold both: a duration between launch and
  landing, with the tokens out of their places (what the model has), and
  a delay before an instant firing, with the tokens still in place and
  open to a rival (stochastic nets: enabling time, settled by a race).
- **Quantitative Petri nets**, in the sense of systems biology (Heiner,
  Gilbert): one structure read three ways, with no time, with random
  delays, or with continuous flows. Oleg wants this; the model must not
  block it. What it adds to quantitative places:
  - A **rate** on a transition: a registered function of its inputs'
    amounts and the net's parameters, the guard's rule again, with
    standard ones (mass action). An added field of the definition.
  - **Stochastic:** whole numbers, a random delay drawn from the rate, the
    second timing scheme above, and randomness the engine owns and seeds.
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
    runs (Oleg); agreement is within a tolerance.
- **Fusion places.** One place shared by several modules. The subnet
  design lists a place shared by sibling subnets as out of scope.
- **Hosting across machines.** A body, or a whole subnet, run on another
  machine, with hosting kept apart from the net's definition (as a
  pipeline tool would, without tying the logical net to its hosting). The
  model keeps this possible; the hard parts (a machine that dies
  mid-firing, exactly-once delivery across a boundary, a viewer merging
  several runners' events, a full In port telling its sender to wait)
  belong to a hosting layer outside the library.
- **Invocation transitions.** A transition whose body is "run this
  template to a dead marking": tokens are handed to a new net instance at
  launch and its results handed back at landing, as arguments and results
  of a call. The third way of putting one net in another, beside a net
  held in a subnet place (long-lived, tokens in and out at any time) and a
  net carried by a token. Bodies written this way exist today in both
  libraries, but the library cannot see the inner net, so it is not drawn,
  reported or stepped. Declared, it needs only the template, which places
  take the arguments, which give the results, and when it is finished. It
  lets a transition be defined wholly as data, and is the simplest thing
  to host on another machine. One of the five hierarchy constructs of the
  first coloured Petri net proposal.
- **In-place editing of a net's structure**, as a shorthand for
  replacement.
- **A visualizer option that makes ports stand out.**
