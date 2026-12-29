# Rules

These files state how Petritype nets behave, as short numbered rules.
Each file numbers its own rules. The text is the same in the Python,
Rust and TypeScript libraries.

- The Python and Rust libraries behave as the rules say. Where a rule
  says what is drawn, their DOT drawings show it.
- The TypeScript library is catching up. Its `CATCHING_UP.md` lists
  where it does not yet follow the rules.
- The rules describe only what the Python and Rust libraries have
  built. The two files about a single language are the exception.
- The code and its tests are the source of truth.

## The files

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
- `in-python.md` and `in-rust.md`: how each library reads the types of
  its language, and what it does in its own way while a net runs. Each
  file is true of its own library only. It covers:
  - what a transition function is handed;
  - what a list or an absent value returned by a transition function
    means, and when each is checked;
  - what a binding function is handed and what it answers;
  - how an async transition function runs;
  - what an abandoned transition function reads;
  - in Rust, what a call can reach on a net that a scope lends.

## What may differ between the libraries

### The same by default

The Python, Rust and TypeScript libraries implement one model. Given
the same net and the same requests, they must behave the same in
everything a program or a reader can see:

- what fits, what fires and what is refused;
- the codes, names and figures they report, and the order of events;
- the sentences of their messages, word for word;
- what a drawing shows. How a drawing looks may differ.

This is the standard that every difference is judged against. The
TypeScript library does not meet it everywhere yet.

### Only two kinds of difference are allowed

1. A difference the language forces.
   - Where a language sets a different limit, the behaviour is the
     same: the same refusal, the same code and the same sentence, and
     each library names its own limit.
   - Where a language cannot do a thing at all, the library does the
     nearest thing it can, and its own rules file says what that is
     and why.
   - In a sentence, a library may use its own name for one of its
     calls or types.
2. A difference the rules or the protocol expressly leave to each
   library.

### Anything else is a fault

A difference of neither kind is a fault in one library or a gap in the
rules. It is mended, or it is decided and written down as one of the
two kinds. It is not left standing.
