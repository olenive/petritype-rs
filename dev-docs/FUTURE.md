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
  One example guard reads the clock today ("at most every five seconds"),
  which the tightened guard rule no longer allows.
- **Fusion places.** One place shared by several modules. The subnet
  design lists a place shared by sibling subnets as out of scope.
- **Hosting across machines.** A body, or a whole subnet, run on another
  machine, with hosting kept apart from the net's definition (as a
  pipeline tool would, without tying the logical net to its hosting). The
  model keeps this possible; the hard parts (a machine that dies
  mid-firing, exactly-once delivery across a boundary, a viewer merging
  several runners' events, a full In port telling its sender to wait)
  belong to a hosting layer outside the library.
- **A place minimum**, after capacity.
- **In-place editing of a net's structure**, as a shorthand for
  replacement.
- **A visualizer option that makes ports stand out.**
