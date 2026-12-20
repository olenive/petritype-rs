# From outside a firing

What a program, its drivers or a runner may do to a net between and
beside its firings. Firing it is in `firing.md`.

## Writes

1. The program may put tokens into a place, take the oldest tokens out
   of it, remove a token by its id, replace a token, or set all of a
   place's tokens, where the rules of encapsulated nets allow
   (`nets-inside-nets.md`).
2. A write is checked whole before anything changes: a refused write
   changes nothing.
3. Each token put in is new, with a new id, the newest of its place. A
   replacement keeps the token's id and its position.
4. A token taken by a firing cannot be taken out, removed or replaced.
   Nor can a token a firing reserved or in flight reads, nor one whose
   net has a firing reserved or in flight, in it or in a net inside it.
   A set of a place's tokens is refused while any such token is there.
   Setting a place's tokens leaves out those a firing took from it; if
   that firing fails they come back beside the new ones.
5. A write that would take a place over its capacity, or leave fewer
   tokens than before and fewer than its minimum, is refused
   (`places.md`).

## Parameters, switches and controls

6. A caller may set a net's parameters, each to a value of the kind it
   was declared or built with, and switch its transitions on and off; a
   switched-off transition is not enabled. A transition function sets
   neither. A transition may also be switched off by a failure of its
   firing (`firing.md` 28).
7. A net may declare controls. A control's function is handed the
   value pressed and the net; it reads what it likes, changes nothing,
   and gives one command or none. The nine commands: put tokens into a
   place, set all of a place's tokens, remove a token by its id, replace
   a token, switch a transition on or off, set a parameter, fire a
   transition, and launch or cancel a reservation, the oldest of a
   transition or one by its firing's id, or cancel a firing between
   tries by its id (`firing.md` 26). A command is applied whole or
   refused whole, as the program's same act is, except that a control is
   inside its net, so what it writes lands at any place.

## Observers

8. An observer attached to a net is called once for every event from
   then on, in order, within the call that makes the change and on its
   thread. What a firing does is told on the thread that lands it, never
   on its transition function's. Unless told otherwise it is called for
   the nets inside too; a net that arrives inside is told as it stands.
9. An observer that fails never disturbs the change it was told of: the
   change is made whole and every other observer is called. By default
   the net then carries on.

## Saving, loading and duplicating

10. A net built from a registered template saves as the template's name,
    its marking, which transitions are switched on, and each transition's
    landed and failed counts. A net inside a token or a subnet place is
    saved within it and restored through its template.
11. A save holds only landed work: a token a firing reserved or in flight
    took is written in its place, where it was among the others, and the
    nets it carries as they were before the firing wrote into them. The
    firing is not saved, so after a restore its tokens are free and its
    transition may fire again.
12. A restored net counts the sum of landed and failed as both reserved
    and launched. A save holds no note.
13. A load replaces the whole marking, a place not listed being emptied,
    each token with a new id, and changes nothing if any of it is
    refused. It is refused while a firing is reserved or in flight in the
    net or in any net inside it.
14. A load restores a marking below a minimum, never over a capacity. A
    load into a net inside an encapsulated net is refused; load the net
    around it as a whole.
15. A duplicate is what a save and a restore would give, in a new net:
    the same marking, each token with the id a restore gives it, the same
    parameters, switches, and landed and failed counts, counting their
    sum as reserved and launched. The nets inside it are duplicated
    alike. No observer of the original observes it, it numbers its
    firings from 1, its round robin and its turns start afresh, its waits
    start over, and it goes by a copy of the original's clock. A firing
    reserved or in flight in the original was never made in the
    duplicate: its tokens are in their places.
