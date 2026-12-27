# Rules

How Petritype nets behave, in short numbered rules, each file with its
own numbers. The text is the same in the Python and the Rust library,
and both behave as it says; where a rule says what is drawn, both
libraries' DOT drawings write it. It holds only what both libraries have
built, except in the two files on one language alone. The code and its
tests are the source of truth.

- `nets-and-tokens.md`: nets, places, tokens, keys, and the functions a
  net is given.
- `arcs.md`: what input arcs and output arcs declare, and how a
  transition function's result reaches its output arcs.
- `enabling.md`: enabled and firable, readers and takers, priority and
  choice, the binding function.
- `firing.md`: fire, step and run, the life of a firing, threads, tasks
  and the real-time limit, failure, tries and batch firing.
- `places.md`: a place's capacity and minimum.
- `quantitative-places.md`: a place that holds one number in place of
  tokens, the arcs that move, read and name amounts, and their firings.
- `nets-inside-nets.md`: tokens that carry nets, subnet places, ports,
  encapsulated and exposed nets, a transition function's reach, turns.
- `time.md`: the clock, timed transitions, deadlines and waits.
- `from-outside.md`: writes, parameters, switches, controls, observers,
  saving, loading and duplicating.
- `in-python.md` and `in-rust.md`: how each library reads its language's
  types, and what it does in its own way as a net runs: what a
  transition function is handed, what a list or an absent value it
  returns means, and when each is checked; what a binding function is
  handed and answers; how an async one runs; what an abandoned one
  reads; and, in Rust, what a call on a net a scope lends reaches. Each
  is true of its own library alone.
