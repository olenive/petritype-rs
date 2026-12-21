# A reach that states what it removes: the reasons

Built on 2026-12-14 and stated in `rules/nets-inside-nets.md` 11 to 19
and `rules/places.md` 11. This file keeps why, as decided with the owner.

- **Why a removal is stated.** A transition of the outer net could not
  swap the one token at a full place of an inner net it took (a taxi's
  driver). A reach stated only what the transition function puts, so the
  firing reserved room for one more token in a full place and was never
  enabled. From the transition's side the inner place is both taken from
  and put into, and the reach had only the half that puts.
- **Why the tokens to remove must be there at the firing's first
  moment.** Without it a firing would take a token whose net lacks them
  and fail at landing every time.
- **Why arrows.** The direction of an arrow shows the direction tokens
  move, so what is put and what is removed need no sign and no words.
