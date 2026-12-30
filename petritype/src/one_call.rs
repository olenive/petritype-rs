//! One call on a net, and the keys it leaves to work out.
//!
//! A key may read the nets its token carries, so a change of one of those
//! nets, at any depth, has the token's keys worked out again once the change
//! is whole (`rules/nets-and-tokens.md` 9). The change is the program's call,
//! a named fire that first lands what has returned, a catch-up that lands
//! several firings, an unnamed fire that launches and lands an inline one inside: however
//! often it changed the nets a token carries, the token's keys are asked for
//! once, as it ends.
//!
//! Each change on the way *notes* the token that carries the changed net
//! ([`Net::keys_changed`]): its keys are to be worked out again, and it
//! leaves the key index. The nets one level inside hand their notes out with
//! what they lift ([`Lifted`](crate::observe::Lifted)), each with the way
//! down to its net, so the net the call was made on holds them all, in the
//! order the changes reached them. They are worked out in that order, but
//! each after those of the tokens inside its own, wherever the tokens rest
//! by then ([`innermost_first`]). A read before the
//! call ends, a filter's or an observer's, works the keys it reads out then,
//! once ([`KeptKeys::read`]), and they are not asked again as the call ends.
//!
//! The library's own work on the nets inside joins the call that does it
//! ([`Net::joined`]); a program's call on a net a scope lends it is one of
//! its own, and the scope works out the keys of the token it reached into as
//! it ends.
//!
//! A key that fails stops the call nowhere: it does all it would have done,
//! and then meets the failures ([`Net::one_call`]).

use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};

use crate::deep::{Level, Way, keep_key, one_level_out};
use crate::error::{KeyFault, KeyRefused, PathStep};
use crate::ids::{NetId, PlaceId, TokenId};
use crate::nested::NestedVtable;
use crate::net::Net;
use crate::observe::Panic;
use crate::place::{ErasedToken, KeptKeys, exclusive};

/// A token whose keys the call under way is to work out again, or a key of
/// one that failed as a read worked it out, to be told as the call ends.
pub(crate) struct Due {
    /// The way down to the net that holds the token, as it was noted; empty
    /// for the net that keeps this.
    way: Way,
    place: PlaceId,
    token: TokenId,
    /// The failure a read met, where the token has left its place, or its
    /// nets changed again, since.
    refused: Option<Box<KeyRefused>>,
    /// Which parts of the call changed the token's nets.
    by: ChangedBy,
}

/// The part a launching or cancelling call is at.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Part {
    /// It lands what has returned, fails what is out of time and launches
    /// the tries due: what it finds.
    Finds,
    /// It does what it was asked.
    Own,
}

/// Which parts of a call changed the nets of a token.
#[derive(Clone, Copy)]
struct ChangedBy {
    finds: bool,
    own: bool,
    /// A change made at no part of a call of the net that noted it: in a net
    /// the library reached into for a call on a net around, which says as it
    /// takes the note over ([`at`](ChangedBy::at)), or by a scope or a
    /// program's put, which are what was asked.
    at_none: bool,
}

impl ChangedBy {
    fn of(part: Option<Part>) -> ChangedBy {
        ChangedBy {
            finds: part == Some(Part::Finds),
            own: part == Some(Part::Own),
            at_none: part.is_none(),
        }
    }

    /// This, taken over by a net whose call is at `part`.
    fn at(self, part: Option<Part>) -> ChangedBy {
        if !self.at_none || part.is_none() {
            return self;
        }
        let mut said = ChangedBy {
            at_none: false,
            ..self
        };
        said.join(ChangedBy::of(part));
        said
    }

    fn join(&mut self, other: ChangedBy) {
        self.finds |= other.finds;
        self.own |= other.own;
        self.at_none |= other.at_none;
    }
}

/// A key that failed in calls made one ([`Net::end_one_call`]).
///
/// Hidden: for the runner crate, which tells by it whose answer names the
/// key.
#[doc(hidden)]
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct FailedKey {
    /// The key, with none beside it.
    pub refused: KeyRefused,
    /// Whether what a fire, step, launch, cancel or catch-up found to land,
    /// to fail or to try changed a net its token carries.
    pub landed: bool,
    /// Whether what a call was asked changed one: always where nothing it
    /// found did.
    pub own: bool,
}

impl Due {
    /// The net that holds the token, `None` for the net that keeps this.
    fn holder(&self) -> Option<NetId> {
        self.way.last().map(|level| level.id)
    }

    /// Whether both note one token to be worked out.
    fn notes_the_token_of(&self, other: &Due) -> bool {
        self.refused.is_none()
            && other.refused.is_none()
            && (self.holder(), self.place, self.token) == (other.holder(), other.place, other.token)
    }
}

/// What is due in a net and further in, in the order the changes reached
/// it: a change goes from the net it is made in outward.
#[derive(Default)]
pub(crate) struct Noted {
    due: Vec<Due>,
    /// How many of `due` the first change in the net, or further in, noted:
    /// the token around that carries the net comes after those. `None`
    /// before any change.
    first: Option<usize>,
}

/// The turn of a token that carries a net that changed, among what is due.
#[derive(Clone, Copy)]
pub(crate) struct Turn {
    at: usize,
    /// Whether the change is the first in the net that holds the token.
    first: bool,
}

/// What a net keeps of the call under way.
#[derive(Default)]
pub(crate) struct KeysDue {
    /// Whether a call on this net, or on a net around that reached into it,
    /// is under way, and works out what is due as it ends.
    open: bool,
    /// Whether that call is one on this net, which tells as it ends what is
    /// ahead here ([`Net::tell_ahead`]), so that no part of it does.
    tells: bool,
    noted: Noted,
    /// The part the launching or cancelling call asked of this net is at;
    /// `None` outside one.
    part: Option<Part>,
    /// The keys that failed beside the last call's own failure, which went
    /// on in their place, until taken or the next call
    /// ([`Net::take_keys_failed_beside`]).
    beside: Vec<KeyRefused>,
}

impl KeysDue {
    /// What is due, taken, for the net around or the end of the call.
    pub(crate) fn take(&mut self) -> Noted {
        std::mem::take(&mut self.noted)
    }

    /// Notes a change of the net's own, which reaches no token inside it.
    pub(crate) fn changed_here(&mut self) {
        self.noted.first.get_or_insert(0);
    }

    /// The launching or cancelling call asked of this net comes to `part`,
    /// or ends.
    pub(crate) fn is_at(&mut self, part: Option<Part>) {
        self.part = part;
    }
}

impl Net {
    /// `call`, one call on this net, or a part of the one under way. Once it
    /// ends, the keys it left to work out are worked out, whatever it came
    /// to, and where any failed it meets the failures: the first goes on, as
    /// the payload of a panic, the others beside it
    /// ([`KeyRefused::also`]). Where the call fails of its own, a panic or a
    /// result `failed` says is its error, that goes on, and each key's
    /// failure is logged. Where a run listens, each is told to it, which ends
    /// the run as a failed firing does ([`crate::drivers`]), and the call
    /// goes on.
    pub(crate) fn one_call<R>(
        &mut self,
        failed: impl FnOnce(&R) -> bool,
        call: impl FnOnce(&mut Net) -> R,
    ) -> R {
        if self.keys_due.open {
            let made = call(self);
            if !self.keys_due.tells {
                self.tell_ahead(true);
            }
            return made;
        }
        self.keys_due.open = true;
        self.keys_due.tells = true;
        self.keys_due.beside.clear();
        let made = catch_unwind(AssertUnwindSafe(|| call(&mut *self)));
        self.keys_due.open = false;
        self.keys_due.tells = false;
        self.tell_ahead(true);
        let refused = self.refused_keys();
        match made {
            Ok(made) if refused.is_empty() => made,
            Ok(made) if failed(&made) => {
                refused.iter().for_each(crate::deep::logged_beside);
                self.keys_due.beside = refused;
                made
            }
            Ok(_) => meet(None, refused),
            Err(panic) => {
                self.keep_beside(&panic, &refused);
                meet(Some(panic), refused)
            }
        }
    }

    /// Keeps `refused`, the keys that failed as a call that fails with
    /// `panic` ended, where `panic` is no key's failure and so goes on
    /// without them.
    fn keep_beside(&mut self, panic: &Panic, refused: &[KeyRefused]) {
        if !panic.is::<KeyRefused>() {
            self.keys_due.beside = refused.to_vec();
        }
    }

    /// The keys that failed as the last call on this net ended, where the
    /// call failed of its own, a refusal or a panic that went on in their
    /// place: the first, each other in its
    /// [`also`](KeyRefused::also), taken. `None` where there is none. Each
    /// was logged; what a program that tells its failures, such as the
    /// runner, tells beside that failure.
    #[doc(hidden)]
    pub fn take_keys_failed_beside(&mut self) -> Option<KeyRefused> {
        let mut beside = std::mem::take(&mut self.keys_due.beside).into_iter();
        let mut first = beside.next()?;
        beside.for_each(|each| first.beside(each));
        Some(first)
    }

    /// Makes the calls from here to [`end_one_call`](Net::end_one_call) one
    /// call as far as keys go: those of the tokens whose nets they change,
    /// here and through scopes at any depth, are worked out once, as it
    /// ends, or by the first read before that, and no call between meets one
    /// that fails.
    ///
    /// Hidden: for the runner crate, whose request may make several calls.
    #[doc(hidden)]
    pub fn begin_one_call(&mut self) {
        self.keys_due.open = true;
        self.keys_due.beside.clear();
    }

    /// Ends what [`begin_one_call`](Net::begin_one_call) began: the keys that
    /// failed in it, in order, for the caller to tell.
    ///
    /// Hidden: for the runner crate.
    #[doc(hidden)]
    pub fn end_one_call(&mut self) -> Vec<FailedKey> {
        self.keys_due.open = false;
        let failed = self.keys_failed().into_iter();
        failed
            .map(|(refused, by)| FailedKey {
                refused,
                landed: by.finds,
                own: by.own || by.at_none,
            })
            .collect()
    }

    /// The keys that failed in the call that ends
    /// ([`keys_failed`](Net::keys_failed)).
    fn refused_keys(&mut self) -> Vec<KeyRefused> {
        let failed = self.keys_failed().into_iter();
        failed.map(|(refused, _)| refused).collect()
    }

    /// Has a program's calls on this net, which a scope of a net around
    /// lends it, join the one under way there, where `open` says there is
    /// one ([`begin_one_call`](Net::begin_one_call)); `false` ends that.
    pub(crate) fn join_one_call(&mut self, open: bool) {
        self.keys_due.open = open;
    }

    /// Whether one call, or several made one, is under way here.
    pub(crate) fn in_one_call(&self) -> bool {
        self.keys_due.open
    }

    /// `f`, the library's own work on this net for a call on a net around
    /// it, which works out what `f` leaves due: a part of that call.
    pub(crate) fn joined<R>(&mut self, f: impl FnOnce(&mut Net) -> R) -> R {
        let open = std::mem::replace(&mut self.keys_due.open, true);
        let done = catch_unwind(AssertUnwindSafe(|| f(&mut *self)));
        self.keys_due.open = open;
        done.unwrap_or_else(|panic| resume_unwind(panic))
    }

    /// Leaves a scope that lent a program nets inside this one, once what
    /// they had to tell is lifted: `result` is what the program's closure
    /// came to. The keys its changes left to work out are worked out, unless
    /// a call around the scope does so, and a failure is met as
    /// [`one_call`](Net::one_call) meets it. One the closure panicked with
    /// goes on first, `into` giving the way from this net to the net it
    /// leads down from, by that net's id, for one that came from the nets
    /// lent.
    pub(crate) fn leave_scope<R>(
        &mut self,
        result: std::thread::Result<R>,
        into: impl FnOnce(NetId) -> Option<Way>,
    ) -> R {
        let refused = if self.keys_due.open {
            Vec::new()
        } else {
            self.keys_due.beside.clear();
            self.refused_keys()
        };
        match result {
            Ok(result) if refused.is_empty() => result,
            Ok(_) => meet(None, refused),
            Err(panic) => {
                self.keep_beside(&panic, &refused);
                meet(Some(one_level_out(panic, into, self.id)), refused)
            }
        }
    }

    /// Notes that a net the token `token` in `place` carries changed: what
    /// the functions of the net answered about it is forgotten, and its keys are to be
    /// worked out again as the call ends, or by the first read before that.
    /// No keys for a place that declares none, and for no such token at rest.
    pub(crate) fn keys_changed(&mut self, place: PlaceId, token: TokenId) {
        self.keys_changed_in_turn(place, token, None);
    }

    /// [`keys_changed`](Net::keys_changed) for the token `token` that a
    /// firing which changed its nets lands in `place`: its turn is after
    /// what the firing left due inside them, a carrier it moved there
    /// through a port say, which is handed out only as they are lifted.
    pub(crate) fn landed_keys_changed(&mut self, place: PlaceId, token: TokenId) {
        let fresh = self.keys_due.noted.first.is_none();
        for (level, inside) in self.due_inside(place, token) {
            self.join_due(&level, inside);
        }
        self.keys_changed(place, token);
        let noted = &mut self.keys_due.noted;
        if fresh && noted.first.is_some() {
            noted.first = Some(noted.due.len());
        }
    }

    /// What is due in each net the token `token` in `place` carries, taken,
    /// with the level that leads there.
    fn due_inside(&mut self, place: PlaceId, token: TokenId) -> Vec<(Level, Noted)> {
        let (holder, at) = self.holder_mut(place);
        let slot = &mut holder.places[at.0 as usize];
        let (Some(nested), Some(index)) = (slot.meta.nested, slot.position(token)) else {
            return Vec::new();
        };
        let Some(value) = exclusive(slot.tokens.value_mut(index)) else {
            return Vec::new();
        };
        (nested.nets_mut)(value)
            .into_iter()
            .map(|(name, inner)| {
                let level = Level::of_token(place, token, name.to_owned(), inner.id);
                (level, inner.keys_due.take())
            })
            .collect()
    }

    /// [`keys_changed`](Net::keys_changed), the token's turn among what is
    /// due `turn`, or the last.
    pub(crate) fn keys_changed_in_turn(
        &mut self,
        place: PlaceId,
        token: TokenId,
        turn: Option<Turn>,
    ) {
        let (way, _) = self.where_held(place);
        self.forget_answers(place, token);
        let (holder, at) = self.holder_mut(place);
        let id = holder.id;
        let slot = &mut holder.places[at.0 as usize];
        let Some(index) = slot.position(token) else {
            return;
        };
        let waited = slot.tokens.kept_at(index).is_some_and(KeptKeys::is_unread);
        let (noted, refused) = crate::index::stale_keys(slot, &mut holder.index, id, at, index);
        if !noted {
            return;
        }
        self.note(way, (at, token), (waited, turn), refused);
    }

    /// The way to the net that holds the tokens of `place`, and the place
    /// there: empty for a place of this net's own, and into the subnet for a
    /// window.
    fn where_held(&self, place: PlaceId) -> (Way, PlaceId) {
        let Some(window) = self.places[place.0 as usize].meta.window else {
            return (Way::new(), place);
        };
        let subnet = self.places[window.subnet.0 as usize].subnet.as_deref();
        let id = subnet
            .expect("a window's subnet place holds its subnet")
            .net
            .id;
        (vec![into_subnet(window.subnet, id)], window.port)
    }

    /// Keeps what [`stale_keys`](crate::index::stale_keys) noted of the token
    /// `token` of `place`, in the net `way` leads to: one that `waited`
    /// already keeps its turn, and any other takes `turn`, or the last.
    fn note(
        &mut self,
        way: Way,
        (place, token): (PlaceId, TokenId),
        (waited, turn): (bool, Option<Turn>),
        refused: Option<KeyRefused>,
    ) {
        let by = ChangedBy::of(self.keys_due.part);
        let due = |refused, by| Due {
            way: way.clone(),
            place,
            token,
            refused,
            by,
        };
        let noted = due(None, by);
        let Noted { due: kept, first } = &mut self.keys_due.noted;
        let before = kept.iter().position(|each| each.notes_the_token_of(&noted));
        // What a read met before this change is of the changes before.
        let read_after = before.map_or(by, |before| kept[before].by);
        if let Some(before) = before.filter(|_| waited) {
            kept[before].by.join(by);
        }
        if before.is_none() || !waited {
            let at = turn.map_or(kept.len(), |turn| turn.at.min(kept.len()));
            kept.insert(at, noted);
            if let Some(before) = before {
                // It has been read since: this is a turn of its own.
                kept.remove(before + usize::from(at <= before));
            } else if turn.is_some_and(|turn| turn.first)
                && let Some(first) = first
            {
                // The change that reached it is the first in this net.
                *first += 1;
            }
        }
        if let Some(refused) = refused {
            kept.push(due(Some(Box::new(refused)), read_after));
        }
    }

    /// Notes again a token that went back to `place` with its keys still to
    /// be worked out, a failed firing having taken it so.
    pub(crate) fn keys_still_due(&mut self, place: PlaceId, token: TokenId) {
        let (way, at) = self.where_held(place);
        self.note(way, (at, token), (true, None), None);
    }

    /// Keeps the failure of a key of the token `token`, taken out of
    /// `place`, that a read worked out while a firing held it, to be told as
    /// the call ends.
    pub(crate) fn key_failed_in_hold(
        &mut self,
        place: PlaceId,
        token: TokenId,
        refused: KeyRefused,
    ) {
        let (way, at) = self.where_held(place);
        self.keys_due.noted.due.push(Due {
            way,
            place: at,
            token,
            refused: Some(Box::new(refused)),
            by: ChangedBy::of(self.keys_due.part),
        });
    }

    /// What the net `level` leads to left due, `inside`, kept here with
    /// `level` in front of each way: a token of a window is in its subnet's
    /// port. Gives the turn of the token that carries the net: after what
    /// the first change in there noted.
    pub(crate) fn join_due(&mut self, level: &Level, inside: Noted) -> Turn {
        let Noted { due, first } = inside;
        let into = (!due.is_empty()).then(|| self.in_its_net(level));
        let part = self.keys_due.part;
        let kept = &mut self.keys_due.noted;
        let mut turn = kept.due.len();
        for (at, mut each) in due.into_iter().enumerate() {
            each.way
                .splice(0..0, into.iter().flat_map(|into| into.iter().cloned()));
            each.by = each.by.at(part);
            let mut before = kept.due.iter_mut();
            if let Some(before) = before.find(|kept| kept.notes_the_token_of(&each)) {
                before.by.join(each.by);
            } else {
                kept.due.push(each);
                turn += usize::from(first.is_some_and(|first| at < first));
            }
        }
        let is_first = kept.first.is_none() && first.is_some();
        if is_first {
            kept.first = Some(turn);
        }
        Turn {
            at: turn,
            first: is_first,
        }
    }

    /// The way `level` stands for, through the subnet that holds the token
    /// where its place is a window.
    fn in_its_net(&self, level: &Level) -> Way {
        let PathStep::Token { place, token, net } = &level.step else {
            return vec![level.clone()];
        };
        let (mut way, place) = self.where_held(*place);
        way.push(Level::of_token(place, *token, net.clone(), level.id));
        way
    }

    /// The token a firing took from `place`, `value`, is about to be used up,
    /// and the nets it carries with it: no key of a token inside them is
    /// worked out any more, since nothing can read it
    /// (`rules/nets-and-tokens.md` 9). A failure a read met there earlier in
    /// the call is kept to be told, the way to it leading by the place the
    /// token was taken from.
    pub(crate) fn keys_due_in_used_up(
        &mut self,
        place: PlaceId,
        nested: NestedVtable,
        value: &ErasedToken,
    ) {
        if self.keys_due.noted.due.is_empty() {
            return;
        }
        for (_, inner) in (nested.nets)(&**value) {
            let depth = self.where_held(place).0.len() + 1;
            self.keys_due.noted.due.retain_mut(|each| {
                if each.refused.is_some()
                    || each.way.get(depth - 1).map(|into| into.id) != Some(inner.id)
                {
                    return true;
                }
                each.refused = inner
                    .follow(&each.way[depth..])
                    .and_then(|net| net.key_refused_at(each.place, each.token, false))
                    .map(Box::new);
                each.refused.is_some()
            });
        }
    }

    /// Works out what the call that ends left due, and gives the failures,
    /// each naming the way from this net to where its token rests now: first
    /// those a read met during the call, in the order noted, then the rest,
    /// the innermost first ([`innermost_first`]). A token no longer in the
    /// net it was noted in, or gone with it,
    /// is asked nothing. Those a run hears are told to it and left out.
    /// Beside each, which parts of the call changed its token's nets.
    fn keys_failed(&mut self) -> Vec<(KeyRefused, ChangedBy)> {
        let due = self.keys_due.take().due;
        if due.is_empty() {
            return Vec::new();
        }
        let mut refused = Vec::new();
        let mut rest = Vec::new();
        let mut ways: Vec<Way> = Vec::new();
        for each in due {
            let now = self.way_now(&each.way);
            if let Some(failure) = each.refused {
                let failure = failure.along(&now.unwrap_or(each.way), self.id);
                refused.push((failure, each.by));
                continue;
            }
            let Some((net, way)) = now.and_then(|way| Some((self.follow(&way)?, way))) else {
                continue;
            };
            match net.key_refused_at(each.place, each.token, false) {
                Some(failure) => refused.push((failure.along(&way, self.id), each.by)),
                None => rest.push((way.clone(), each.place, each.token, each.by)),
            }
            if !ways.contains(&way) {
                ways.push(way);
            }
        }
        for (way, place, token, by) in innermost_first(self.id, rest) {
            if let Some(net) = self.follow(&way)
                && let Some(failure) = net.key_refused_at(place, token, true)
            {
                refused.push((failure.along(&way, self.id), by));
            }
        }
        for way in ways {
            self.index_down(&way);
        }
        refused.retain(|(each, _)| !self.tell_listeners_key(each));
        refused
    }

    /// Whether a key has failed in the call under way so far: those its
    /// changes noted are worked out now, the innermost first, as the first
    /// read of them would, until one is found failed. Each is still told as
    /// the call ends, and none is asked again unless its nets change again.
    /// For a call of a run, which launches nothing after such a failure
    /// (`firing.md` 4, `nets-and-tokens.md` 12).
    pub(crate) fn a_key_failed_so_far(&self) -> bool {
        let due = &self.keys_due.noted.due;
        if due.iter().any(|each| each.refused.is_some()) {
            return true;
        }
        let resting = due
            .iter()
            .filter_map(|each| Some((self.way_now(&each.way)?, each.place, each.token, each.by)))
            .collect();
        innermost_first(self.id, resting)
            .iter()
            .any(|(way, place, token, _)| {
                self.follow(way)
                    .is_some_and(|net| net.key_has_failed(*place, *token))
            })
    }

    /// Whether a key of the token `token` of `place` has failed and is still
    /// to be told, worked out here first where the token rests there; one
    /// a firing holds is asked nothing.
    fn key_has_failed(&self, place: PlaceId, token: TokenId) -> bool {
        let Some(slot) = self.places.get(place.0 as usize) else {
            return false;
        };
        let Some(at) = slot.position(token) else {
            return slot
                .taken
                .iter()
                .any(|taken| taken.token == token && taken.keys.has_untold_failure());
        };
        slot.keys_at(at);
        slot.tokens
            .kept_at(at)
            .is_some_and(KeptKeys::has_untold_failure)
    }

    /// The failure of a key of the token `token` of `place`, not told yet:
    /// of keys to be worked out again, worked out here first where `work`
    /// says so and it rests in the place, or by a read before. A token a
    /// firing holds rests nowhere, and is asked nothing.
    fn key_refused_at(&self, place: PlaceId, token: TokenId, work: bool) -> Option<KeyRefused> {
        let slot = self.places.get(place.0 as usize)?;
        let Some(at) = slot.position(token) else {
            let taken = slot.taken.iter().find(|taken| taken.token == token)?;
            return taken.keys.untold_failure();
        };
        if work {
            slot.keys_at(at);
        }
        slot.tokens.kept_at(at)?.untold_failure()
    }

    /// The net at the end of `way`, whose tokens rest or are in a firing's
    /// hold; `None` where the way leads there no more.
    fn follow(&self, way: &[Level]) -> Option<&Net> {
        let mut at = self;
        for level in way {
            at = at.step_into(&level.step).filter(|net| net.id == level.id)?;
        }
        Some(at)
    }

    /// The way down now to the net `way` led to as it was noted: the call
    /// may have moved a token on it since. `None` where that net is in the
    /// tree no more.
    fn way_now(&self, way: &[Level]) -> Option<Way> {
        let Some(last) = way.last() else {
            return Some(Way::new());
        };
        if self.follow(way).is_some() {
            return Some(way.to_vec());
        }
        self.find_way_in_hold(last.id)
    }

    /// Indexes the keys worked out in the net at the end of `way`
    /// ([`index_worked_out`](Net::index_worked_out)). A token on the way
    /// that a firing reads or holds is not changed under it: the keys past
    /// it stay as they were worked out, found beside the index.
    fn index_down(&mut self, way: &[Level]) {
        let Some((level, rest)) = way.split_first() else {
            self.index_worked_out();
            return;
        };
        match &level.step {
            PathStep::Subnet { place } => {
                if let Some(subnet) = self.places[place.0 as usize].subnet.as_deref_mut() {
                    subnet.net.index_down(rest);
                }
            }
            PathStep::Token { place, token, .. } => {
                let slot = &mut self.places[place.0 as usize];
                let (Some(nested), Some(at)) = (slot.meta.nested, slot.position(*token)) else {
                    return;
                };
                let Some(value) = exclusive(slot.tokens.value_mut(at)) else {
                    return;
                };
                if let Some((_, inner)) = (nested.nets_mut)(value)
                    .into_iter()
                    .find(|(_, inner)| inner.id == level.id)
                {
                    inner.index_down(rest);
                }
            }
        }
    }
}

/// A token whose keys are to be worked out, where it rests: the way down
/// to the net that holds it, its place there and its id, and which parts of
/// the call changed its nets.
type Resting = (Way, PlaceId, TokenId, ChangedBy);

/// `due`, tokens in the tree of the net `outer`, in the order given, but
/// each after those inside it, at any depth. A change is noted from the net
/// it is made in outward, but a call may change a net inside, or move one
/// in, after it noted the token around.
fn innermost_first(outer: NetId, due: Vec<Resting>) -> Vec<Resting> {
    if due.len() < 2 {
        return due;
    }
    let at: HashMap<(NetId, PlaceId, TokenId), usize> = due
        .iter()
        .enumerate()
        .map(|(index, (way, place, token, _))| {
            let holder = way.last().map_or(outer, |level| level.id);
            ((holder, *place, *token), index)
        })
        .collect();
    let mut inside: Vec<Vec<usize>> = vec![Vec::new(); due.len()];
    for (index, (way, ..)) in due.iter().enumerate() {
        let mut holder = outer;
        for level in way {
            if let PathStep::Token { place, token, .. } = &level.step
                && let Some(&around) = at.get(&(holder, *place, *token))
            {
                inside[around].push(index);
            }
            holder = level.id;
        }
    }
    fn take(
        index: usize,
        inside: &[Vec<usize>],
        due: &mut [Option<Resting>],
        ordered: &mut Vec<Resting>,
    ) {
        if due[index].is_none() {
            return;
        }
        for &each in &inside[index] {
            take(each, inside, due, ordered);
        }
        ordered.extend(due[index].take());
    }
    let mut due: Vec<Option<Resting>> = due.into_iter().map(Some).collect();
    let mut ordered = Vec::with_capacity(due.len());
    for index in 0..due.len() {
        take(index, &inside, &mut due, &mut ordered);
    }
    ordered
}

/// The level that leads into the subnet `id` of the subnet place `place`.
pub(crate) fn into_subnet(place: PlaceId, id: NetId) -> Level {
    Level {
        step: PathStep::Subnet { place },
        id,
    }
}

/// Goes on with `first`, the panic a call came to, if any, and `refused`,
/// the keys that failed as it ended: a key's failure first with the others
/// beside it, which the panic hook is told of ([`tell_the_hook`]), any other
/// with the keys' logged.
fn meet(first: Option<Panic>, refused: Vec<KeyRefused>) -> ! {
    if first.as_ref().is_none_or(|first| first.is::<KeyRefused>()) {
        tell_the_hook(&refused);
    }
    let mut first = first;
    for each in refused {
        keep_key(&mut first, each);
    }
    resume_unwind(first.expect("a call that meets nothing goes on"))
}

/// Tells the panic hook, in one panic with the words of a [`KeyRefused`],
/// of those of `refused` whose key is not finite, as a program ends on them
/// if nothing catches what the call goes on with: that goes on with
/// [`resume_unwind`], which tells the hook nothing, and the hook the program
/// starts with has no words for a payload that is no text. A key function
/// that panicked told the hook itself.
fn tell_the_hook(refused: &[KeyRefused]) {
    let mut untold = refused
        .iter()
        .filter(|each| matches!(each.why, KeyFault::NotFinite(_)));
    let Some(first) = untold.next() else {
        return;
    };
    let mut told = first.clone();
    untold.for_each(|each| told.beside(each.clone()));
    let _ = catch_unwind(|| panic!("{told}"));
}
