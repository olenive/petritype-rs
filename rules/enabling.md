# Enabling and choice

## Enabled and firable

1. A binding is a choice of tokens for a transition's input arcs, as many
   as each arc needs and no token for two arcs, that their filters and
   its guard accept, while each inhibitor arc finds fewer than its count.
2. A transition is enabled when it is switched on, a binding exists, its
   firing fits its places' limits (`places.md`), and fewer of its firings
   are reserved, in flight or between tries than its auto-concurrency.
3. The engine searches for a binding with the arcs in declaration order
   and each arc's tokens oldest first, going back to an earlier arc's next
   token where a later arc or the guard finds nothing, or a limit that
   depends on the tokens chosen refuses them (`places.md`). It takes the
   first binding it finds. A token in use is passed over for as long as
   it stays in use.
4. A guard is a function handed the tokens of the input arcs it names, as
   each hands the transition function (`arcs.md`), and the net parameters
   it names, never the net.
5. The standard guard "same key" pairs two input arcs of one token each,
   neither declaring a list, by a key of each. A token that lacks its
   key, or whose partner is not there, waits without holding back the
   tokens behind it. Guards are joined by "all of". On a batch
   transition (`firing.md` 29) it pairs arcs that take a list of 1, or
   one such arc with a read arc of one token. The two arcs may share a
   place.
6. Auto-concurrency is the most firings of a transition that may be
   reserved, in flight or between tries at once: a whole number of 1 or
   more, 1 unless declared. Above 1 no order is promised between them.
7. The enabling degree is how many more firings its tokens, its places'
   limits and its auto-concurrency allow now, whatever its priority,
   delay or threads: the search made again with what each firing found
   would take set aside, and what it would read in use to an arc that
   takes. A batch firing counts as one.
8. A transition whose every binding needs a token in use is enabled with
   degree 0, waiting for a free token. A token is in use to an arc that
   takes while a reserved or launched firing reads it. It is in use to
   any arc but an inhibitor arc while a net it carries has a firing in
   flight at any depth. It is in use to an arc that takes while a net it
   carries has a firing reserved at any depth, unless the arc cancels what
   is reserved (`arcs.md` 3) or every token it takes is passed on. Every
   token an arc takes is passed on where an output arc of the transition
   passes the arc on and declares nothing else, or where a reach entry
   that declares nothing else passes it on into the net of a token of
   another arc whose own tokens are all passed on. A token put back while
   its function is abandoned is in use until that function returns.
9. A transition is firable when it is enabled, any delay it declares has
   passed, and no transition of higher priority in its net is firable or
   has a firing in flight.

Drawn: in the transition's box, `×3` under the name where the
auto-concurrency is above 1, and the guard as one bracketed line,
`[parcel.zone = van.zone and fits]`, a designer's guard by its name.

## Readers and takers

10. Any number of firings may read one token at once; a firing that takes
    a token needs it alone.
11. An arc that takes passes over a token in use and chooses among the
    free ones as the search does. A reset arc waits while a token it would
    take is in use.

## Priority and choice

12. A priority is a finite number, 0 unless declared, or a function handed
    what a guard is handed; an answer that is not finite is an error. It
    is asked of the binding a launch would take, or, for a transition
    waiting for a free token, of its oldest binding counting the tokens in
    use. A transition with no binding has none and holds nothing back. A
    firing keeps the priority it was chosen at.
13. A priority holds back the transitions of lower priority in its own
    net: they are not firable while it is firable or has a firing in
    flight. Within one step, the transitions firable when it began may all
    launch, even after a launch makes a higher one firable.
14. When a net chooses, its selector is handed the names of the firable
    transitions that can launch now, which share one priority, of the
    timed ones only those due earliest, and the parameters it names. It
    answers one of them; a decline or a name not offered is an error. A
    net without a selector goes by its tie-break: the first declared (the
    default), the last declared, or round robin, the first declared after
    the one the tie-break chose last, wrapping round. A restored net
    starts round robin afresh.
15. A firable transition that cannot launch now, waiting for a token in
    use or for a thread (`firing.md` 15), is not offered to the selector
    and still holds lower ones back.

Drawn: `priority 5` in the transition's box, or `priority urgency` for a
function so named, where not 0; one line under the net,
`selector: prefer_urgent`, `ties: last declared` or `ties: round robin`,
and nothing for the default.
