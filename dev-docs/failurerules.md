# A failed firing: the reasons

What a net does when a firing fails is built (2026-12-14) and stated in
`rules/firing.md` 4, 19 and 24 to 28 and `rules/time.md` 23 and 24.
This file keeps what the rules do not say: why, and what was left out.
All of it was decided with the owner on 2026-12-14.

Why: some nets must keep running whatever fails (many calls to outside
services), others must stop at the first thing that goes wrong. The
designer says which, and the default loses nothing.

- **No level on the run.** Tries and the switch-off are a transition's,
  else its net's. A level on the run would not be on the drawing, a
  program can already catch a run's error and run again, and a
  declaration that takes its argument from a net parameter can be
  changed while the net lives.
- **No function says which failures are tried again.** The transition's
  function sees its own error first: an outcome that is not a failure (a
  card declined) it returns as a token for a place, which is drawn.
- **No way to fail for good while tries are declared.** A function that
  must sometimes fail without another try declares no tries and tries
  again inside itself. Those tries hold the thread through their waits,
  wait in real time, share one real-time limit and are not told or
  drawn.
- **No failure arc.** A designer who wants a failed token in a place of
  its own uses ordinary arcs: the function catches its error and returns
  the token for that place, and a timed transition may lead back from
  there, which is a retry drawn in the net.
- **Not offered after the last try:** the tokens back with the
  transition left on, since it fires again at once, for ever; and the
  tokens consumed with nothing put anywhere.
- **No standard wait is random.**
- **A function that will not return.** Neither language can stop a
  function on a thread; killing one would mean transition functions in a
  process of their own (`FUTURE.md`). So the designer chooses what a run
  does when it needs to launch where one has not returned, and the
  choice is the switch-off: a net that must flag anything unusual gets
  the error; a net that must keep going is trusted to hold functions
  that end.
- **Left out, to add if it is missed:** handing the function the number
  of its try. Without it a function cannot tell its last try, so a
  designer who wants both declared tries and a place for what failed
  tries again inside the function or in the net.
