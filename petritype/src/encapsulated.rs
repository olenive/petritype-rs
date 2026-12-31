//! Encapsulated nets: every net takes tokens from outside it only at its ports,
//! unless its definition declares it exposed, a transition function is held
//! to what its arc declares, and an encapsulated net shields the nets
//! inside it (DESIGN §6.9).
//!
//! Two checks live by this rule:
//!
//! - **Tokens** (`outside.rs`, the one ordered check of a write). Putting,
//!   taking, removing, replacing or setting a token at a place of a net:
//!   1. while [`Net::press`] applies the command of one of the net's own
//!      controls, the command is inside, and writes anywhere;
//!   2. a transition function that holds the net, lent it by an input arc
//!      (the net carries the firing's mark), changes only the places the
//!      arc names in its [`reaching`](crate::TakeArc::reaching): in an
//!      encapsulated net those that are ports, in an exposed net any of
//!      them ([`Net::beyond_reach`]). A window is a place of the subnet
//!      behind it, a net inside the one it holds, and refused before this
//!      check
//!      ([`CarriedNet`](crate::CarriedNet)). Nothing around the net
//!      counts: the transition function is on its side of it;
//!   3. anyone else, the program, its drivers, the runner, and a transition
//!      function at a net no arc handed it, writes an encapsulated net at
//!      its ports only and an exposed one anywhere, unless the net is
//!      *shielded*: lent by [`Net::nested_scope`] or [`Net::subnet_scope`]
//!      from inside an encapsulated net, at any depth, when nothing lands.
//!      The rule is one of the reasons that check finds in their order,
//!      with a subnet that a firing of the net holds at its ports, whose
//!      ports take no write, a control's command included.
//!
//!   The net's own moves go round the check by internal paths: its seeds,
//!   a firing's outputs, a failed firing's restore, an import, a duplicate,
//!   and the firings it makes in the nets inside it.
//! - **Imports** (`Net::judge_load`). An import writes every place:
//!   refused into a shielded net.
//!
//! A net's knobs, firing it by name and draining its events need `&mut
//! Net`, which no transition function has: a function is lent a token's
//! net as a [`CarriedNet`](crate::CarriedNet), which reads it and writes at
//! its ports.
//!
//! **The mark.** A net a firing lends its transition function carries a
//! [`Mark`], a [`Weak`] to the [`Hold`] the firing owns and the index of
//! the input arc that lent it, whose ports the hold keeps. It lapses by
//! itself when the transition function has returned and the firing lands,
//! or when the firing is dropped, before any token the firing took is
//! dropped: a token used up is held by nothing, and its `Drop` may do what
//! it likes with its nets. A refusal is recorded on the hold, and the
//! firing fails with the first one after its transition function returns,
//! even when the function dropped the `Err` that told it, what the
//! function came to after it told after it; a limit or a cancel that ends
//! the firing is told before it, the refusal taken off the hold as the
//! function returns or the engine abandons it. One met once the engine has
//! abandoned the function, judged under the lock the abandonment takes, is
//! told only where the function fails with it as it returns. The ids of the
//! nets it names go beside the firing's `Failed` event (`said.rs`).
//!
//! **The shield.** A scope opened on an encapsulated net, or on a shielded one,
//! lends the nets inside it with a [`Weak`] to the name and id of the
//! nearest encapsulated net around (through a window, the subnet behind it
//! first), kept by the scope: it lapses when the scope ends, also when the
//! closure panics, and no duplicate, save or copy carries it. The looking
//! stops at a net a transition function holds, whose side the function is
//! on.

use std::sync::{Arc, Mutex, PoisonError, Weak};

use crate::carried::{Act, Write};
use crate::error::{EncapsulatedRefusal, NetError};
use crate::ids::{NetId, PlaceId, TokenId};
use crate::nested::NestedVtable;
use crate::net::Net;
use crate::place::{ErasedToken, PlaceMeta, Window, exclusive};
use crate::reach::Reach;
use crate::runs_inside::{LentBy, Opening};
use crate::transition::OutputRule;

/// What a refused token write was, as [`NetError::EncapsulatedNet`] says it.
pub(crate) const PUT: &str = "put a token into";
/// See [`PUT`].
pub(crate) const ADD: &str = "add tokens to";
/// See [`PUT`].
pub(crate) const SET: &str = "set the tokens of";
/// See [`PUT`].
pub(crate) const REMOVE: &str = "remove a token from";
/// See [`PUT`].
pub(crate) const TAKE: &str = "take tokens out of";
/// See [`PUT`].
pub(crate) const REPLACE: &str = "replace a token in";
/// `act`, one of those above, as a refusal at a quantitative place begins,
/// which names the call: what is called by a place's id is a command, or
/// [`Net::remove`].
pub(crate) fn act_at(act: &str) -> &'static str {
    match act {
        ADD => "an Extend at",
        SET => "a SetTokens at",
        REPLACE => "a Replace at",
        TAKE => "a take from",
        REMOVE => "a removal from",
        _ => "a put into",
    }
}
/// The act of [`Net::nested_scope`] as a [`NetError::BeingRead`] names it.
pub(crate) const REACH_INTO: &str = "reach into a token of";

/// What a refused import was, as [`NetError::EncapsulatedNet`] says it.
#[cfg(feature = "serde")]
pub(crate) const IMPORT: &str = "import a marking into";

/// What a refused load of a saved form was, as [`IMPORT`] says.
#[cfg(feature = "serde")]
pub(crate) const LOAD: &str = "load a saved form into";

/// What a firing shares with every net it lends its transition function:
/// the first refusal one of those nets gave, the reach of each input arc of
/// its transition, the room it reserved in those nets, and what the
/// function wrote.
///
/// The firing owns the [`Arc`] and each net it reaches holds a [`Weak`] in
/// its [`Mark`] (`Net::held`), so a net is held exactly while the firing
/// that marked it is under way. It is `Send + Sync`, because a function may
/// run on another thread with the token it was lent.
#[derive(Debug)]
pub(crate) struct Hold {
    /// The first refusal, kept until the firing takes it, and the nets it
    /// names, kept until the firing ends.
    refusal: Mutex<(Option<NetError>, Option<RefusedNets>)>,
    /// The transition's reach, one entry per input arc, in arc order, and
    /// what each entry lets the transition function put, with how many
    /// tokens each input arc took, which a most that follows an arc reads.
    reach: Reaching,
    /// The room the firing reserved for its transition function's puts in
    /// the nets it took, by net and place: what each such place holds as
    /// coming while the firing is under way, given back as the firing lands
    /// or fails ([`ended`](Hold::ended)), or as the hold lapses.
    room: Vec<(NetId, PlaceId, u32)>,
    /// Whether the firing has landed or failed: set by its net as it ends
    /// the firing, within that call, so that the room above is given back
    /// then, also when an abandoned transition function has not returned
    /// and keeps the hold.
    ended: std::sync::atomic::AtomicBool,
    /// What the transition function wrote into the nets of the tokens it
    /// took, in the order it wrote, for the landing to check and apply.
    writes: Mutex<Vec<Write>>,
    /// Whether the transition function wrote into a place with a capacity
    /// or a minimum: only then are its writes checked against them again as
    /// it lands.
    limited: std::sync::atomic::AtomicBool,
    /// What the transition function of the firing's try under way has done,
    /// against its real-time limit: once the engine abandons it, every
    /// write it tries is refused. Each try of a firing that tries again has
    /// its own.
    watch: Mutex<Arc<crate::firing::FunctionWatch>>,
}

/// The nets a refusal names, by id: the net it names first, and for
/// [`EncapsulatedRefusal::Around`] the encapsulated net around.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RefusedNets {
    pub(crate) net: NetId,
    pub(crate) around: Option<NetId>,
}

impl Hold {
    /// Keeps a copy of `refusal`, which names `nets`, unless an earlier one is kept
    /// already, or the engine has abandoned the transition function that
    /// met it. Judged under the lock of the function's watch, which the
    /// engine takes as it abandons the function and takes what the hold
    /// keeps, to tell after what ended the firing
    /// ([`FunctionWatch::abandon`](crate::firing::FunctionWatch::abandon)):
    /// a refusal kept before that is told so; one met after it is a write
    /// of an abandoned function, which is not told (`firing.md` 19) and not
    /// kept here. The function is answered its refusal either way.
    fn record(&self, refusal: &NetError, nets: RefusedNets) {
        let watch = Arc::clone(&self.watch.lock().unwrap_or_else(PoisonError::into_inner));
        // An error of the function's own may quote it, whenever it was met.
        watch.keep_refused(refusal, nets);
        watch.unless_abandoned(|| {
            let mut kept = self.refusal.lock().unwrap_or_else(PoisonError::into_inner);
            if kept.1.is_none() {
                *kept = (Some(refusal.copied()), Some(nets));
            }
        });
    }

    /// The first refusal, if there was one, taken out.
    pub(crate) fn take_refusal(&self) -> Option<NetError> {
        self.refusal
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .0
            .take()
    }

    /// The nets the first refusal named, if there was one: what the firing
    /// that fails with it tells beside its `Failed` event.
    pub(crate) fn refused_nets(&self) -> Option<RefusedNets> {
        self.refusal
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .1
    }

    /// Keeps `refusal` of a write through a [`CarriedNet`](crate::CarriedNet)
    /// into the net `net`, which the firing fails with, and gives it back:
    /// one refusal, so that nothing is asked again for the one kept.
    pub(crate) fn refuse_write(&self, net: NetId, refusal: NetError) -> NetError {
        self.record(&refusal, RefusedNets { net, around: None });
        refusal
    }

    /// The refusal of every write by a transition function the engine has
    /// abandoned, its time up or its firing cancelled, saying which, and
    /// naming the write: `act` at `place`, the place, its name and the net
    /// it is of with that net's name as `at` gives them. Kept, and given
    /// back.
    pub(crate) fn refuse_if_abandoned(
        &self,
        act: &'static str,
        place: PlaceId,
        at: impl FnOnce() -> (String, NetId, String),
    ) -> Result<(), NetError> {
        let watch = Arc::clone(&self.watch.lock().unwrap_or_else(PoisonError::into_inner));
        let Some(kind) = watch.abandoned_as() else {
            return Ok(());
        };
        let firing = watch.firing;
        let (place_name, net, net_name) = at();
        let refusal = NetError::FiringAbandoned {
            firing,
            transition: self.reach.transition_id,
            name: self.reach.transition.as_str().into(),
            kind,
            act,
            place,
            place_name: place_name.into(),
            net,
            net_name: net_name.into(),
        };
        Err(self.refuse_write(net, refusal))
    }

    /// Keeps a write the transition function made, for the landing.
    pub(crate) fn write(&self, write: Write) {
        self.writes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(write);
    }

    /// Whether the transition function removed `token` from `place` of the
    /// net `at` names already.
    pub(crate) fn removed(&self, at: (usize, usize), place: PlaceId, token: TokenId) -> bool {
        self.writes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .any(|write| {
                write.at == at
                    && write.place == place
                    && matches!(write.act, Act::Remove(t) if t == token)
            })
    }

    /// Notes that the transition function wrote into a place with a limit.
    pub(crate) fn note_limited(&self) {
        self.limited
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }

    /// Whether the transition function wrote into a place with a limit.
    pub(crate) fn wrote_limited(&self) -> bool {
        self.limited.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// How many tokens the transition function put or moved into `place` of
    /// the net `at` names, and how many it removed from there, so far.
    pub(crate) fn written(&self, at: (usize, usize), place: PlaceId) -> (usize, usize) {
        self.writes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|write| write.at == at && write.place == place)
            .fold((0, 0), |(added, removed), write| match write.act {
                Act::Remove(_) => (added, removed + 1),
                Act::Put(_) | Act::Move(_) => (added + 1, removed),
            })
    }

    /// Every write the transition function made, in order, taken out.
    pub(crate) fn take_writes(&self) -> Vec<Write> {
        std::mem::take(&mut *self.writes.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// The entry of the reach of the input arc at `arc` that names `place`,
    /// with what it lets the transition function put.
    fn entry(&self, arc: usize, place: &str) -> Option<(&Reach, OutputRule)> {
        let reaches = self.reach.reaches.get(arc)?;
        let at = reaches.iter().position(|reach| reach.place == place)?;
        Some((&reaches[at], self.reach.rules[arc][at]))
    }

    /// The most the transition function may put at `place` of a net that the input
    /// arc at `arc` lent it, `None` for any number, and the least it removes there.
    /// `None` where the arc's reach does not name the place, and once the firing has
    /// ended.
    pub(crate) fn may_put(&self, arc: usize, place: &str) -> Option<(Option<u32>, u32)> {
        if self.ended.load(std::sync::atomic::Ordering::Acquire) {
            return None;
        }
        let (reach, rule) = self.entry(arc, place)?;
        let took = |arc: usize| self.reach.took.get(arc).copied().unwrap_or(0);
        Some((
            rule.at_most.map(|most| most.of(took)),
            reach.removes_least(),
        ))
    }

    /// The room the firing reserved at `place` of the net `net`, which that
    /// place counts as coming.
    pub(crate) fn reserved(&self, net: NetId, place: PlaceId) -> u32 {
        self.room()
            .iter()
            .filter(|&&(at_net, at, _)| at_net == net && at == place)
            .map(|&(_, _, room)| room)
            .sum()
    }

    /// The room the firing reserved in the net `net`, by place.
    fn room_in(&self, net: NetId) -> Vec<(PlaceId, u32)> {
        self.room()
            .iter()
            .filter(|&&(at_net, ..)| at_net == net)
            .map(|&(_, place, room)| (place, room))
            .collect()
    }

    /// The room it holds: none once the firing has ended.
    fn room(&self) -> &[(NetId, PlaceId, u32)] {
        if self.ended.load(std::sync::atomic::Ordering::Acquire) {
            &[]
        } else {
            &self.room
        }
    }

    /// Gives the room back: the firing has landed or failed (PROTOCOL.md
    /// §5.3). Called by its net as it ends the firing, never by a thread
    /// that lets the hold go; a transition function abandoned keeps the
    /// nets held, and no room.
    pub(crate) fn ended(&self) {
        self.ended.store(true, std::sync::atomic::Ordering::Release);
    }

    /// Holds the room again, the firing having gone between tries in the
    /// call that ended it: it keeps its room until it lands or fails.
    pub(crate) fn resumed(&self) {
        self.ended
            .store(false, std::sync::atomic::Ordering::Release);
    }

    /// The next try of the firing begins, watched by `watch`: what an
    /// earlier try wrote, and a refusal it met, are let go of, so that the
    /// try is handed the nets as the first was.
    pub(crate) fn next_try(&self, watch: &Arc<crate::firing::FunctionWatch>) {
        *self.watch.lock().unwrap_or_else(PoisonError::into_inner) = Arc::clone(watch);
        drop(self.take_writes());
        *self.refusal.lock().unwrap_or_else(PoisonError::into_inner) = (None, None);
        self.limited
            .store(false, std::sync::atomic::Ordering::Relaxed);
    }
}

/// What a firing's [`Hold`] keeps of its transition's reach: the entries
/// and what each lets the transition function put, shared with the
/// transition, the names a refusal gives, and how many tokens each input
/// arc took.
#[derive(Debug)]
pub(crate) struct Reaching {
    /// Beside the transition's input arcs, each arc's reach.
    pub(crate) reaches: Arc<[Vec<Reach>]>,
    /// Beside `reaches`, what each entry lets the transition function put.
    pub(crate) rules: Arc<[Vec<OutputRule>]>,
    /// The transition's name.
    pub(crate) transition: String,
    /// The transition, in the net whose firing it is.
    pub(crate) transition_id: crate::ids::TransitionId,
    /// Its input arcs' names.
    pub(crate) arcs: Vec<String>,
    /// How many tokens each input arc took in this firing.
    pub(crate) took: Vec<u32>,
}

/// How a transition function holds a net: the firing's [`Hold`], and the
/// arc that lent it the net.
#[derive(Debug, Clone)]
pub(crate) struct Mark {
    /// The firing's hold, which lapses when the firing ends.
    hold: Weak<Hold>,
    /// The input arc at this index, in the transition's arc order, lent the
    /// transition function the net, which takes the function's changes at
    /// the places the arc reaches.
    arc: usize,
}

impl Mark {
    /// The mark of the input arc at `arc` of the firing whose hold is
    /// `hold`, which is made the first time a firing lends a net, with its
    /// transition's reach, `reach()`, and the room it reserved in the nets
    /// it took: most firings lend none, and allocate nothing.
    pub(crate) fn by_arc(
        hold: &mut Option<Arc<Hold>>,
        reach: impl FnOnce() -> (Reaching, Vec<(NetId, PlaceId, u32)>),
        arc: usize,
        watch: &Arc<crate::firing::FunctionWatch>,
    ) -> Mark {
        let hold = hold.get_or_insert_with(|| {
            let (reach, room) = reach();
            Arc::new(Hold {
                refusal: Mutex::default(),
                reach,
                room,
                ended: std::sync::atomic::AtomicBool::new(false),
                writes: Mutex::default(),
                limited: std::sync::atomic::AtomicBool::new(false),
                watch: Mutex::new(Arc::clone(watch)),
            })
        });
        watch.hold_by(hold);
        Mark {
            hold: Arc::downgrade(hold),
            arc,
        }
    }

    /// Whether the firing that set it is still under way.
    fn is_live(&self) -> bool {
        self.hold.strong_count() > 0
    }
}

/// Marks every net of an erased token of a place with `nested`'s vtable
/// with `mark`, which lapses when the firing that set it ends: a token a
/// firing is about to take, which no firing reads, since an arc that takes
/// passes over a token being read. A token being read is left unmarked: a
/// reader is lent `&T`, which reads the net and writes nothing, so it needs
/// no mark, and the program cannot reach the net while it is held.
pub(crate) fn mark(nested: NestedVtable, value: &mut ErasedToken, mark: &Mark) {
    let Some(value) = exclusive(value) else {
        return;
    };
    for (_, inner) in (nested.nets_mut)(value) {
        inner.held = Some(mark.clone());
    }
}

/// What a [`nested_scope`](Net::nested_scope) or a
/// [`subnet_scope`](Net::subnet_scope) lends its nets with, for the
/// closure's time: the shield, when the net the scope is opened on is
/// encapsulated or shielded itself; the functions abandoned and the holds
/// that keep them from launching; and the wake of the nearest net that has
/// one. The thread limit and the calls on threads are the tree's, on the
/// clock every net of it goes by, and need no lending.
///
/// The scope keeps it until it ends, also when the closure panics: the
/// shield lives in it, so every net it shielded is shielded no longer once
/// it is dropped, wherever that net went.
pub(crate) struct Lending {
    /// The nearest encapsulated net around the nets lent.
    shield: Option<Arc<Shield>>,
    /// The functions abandoned in the net the scope is opened on, in the
    /// nets inside it and around it, that have not returned: until each
    /// does, the nets lent launch nothing either.
    abandoned: Option<Arc<Vec<crate::firing::Elsewhere>>>,
    /// What holds the nets lent still, none when
    /// nothing does.
    held: Option<Arc<HeldStill>>,
    /// What a transition function launched in a net lent calls when it
    /// returns, beside what the outermost net was given, where that net has
    /// no wake of its own: the wake in force on the net the scope is opened
    /// on ([`Net::wake_in_force`]).
    wake: Option<crate::firing::WakeLent>,
    /// The scope, for a run until an instant of a net lent: until it is
    /// opened.
    opening: Option<Opening>,
}

/// What holds still the nets a scope lends, and the nets inside them: the
/// hold on the net the scope is opened on, which holds every net inside
/// it, and every net at any depth inside it that a transition of it or of
/// a net around it holds, by the held net's id.
#[derive(Debug, Default)]
pub(crate) struct HeldStill {
    pub(crate) around: Option<crate::error::NetHeld>,
    pub(crate) each: Vec<(NetId, crate::error::NetHeld)>,
}

impl HeldStill {
    /// What holds the net `id` still, lent so.
    pub(crate) fn of(&self, id: NetId) -> Option<&crate::error::NetHeld> {
        self.around.as_ref().or_else(|| {
            self.each
                .iter()
                .find(|(held, _)| *held == id)
                .map(|(_, by)| by)
        })
    }
}

/// The nearest encapsulated net around a lent net, by the name a refusal
/// gives it, and the next one out, kept as long as this one.
#[derive(Debug)]
pub(crate) struct Shield {
    pub(crate) name: String,
    pub(crate) outer: Option<Arc<Shield>>,
}

/// What a [`Lending`] found on one net, for [`Lending::restore`].
pub(crate) struct Found {
    shield: Option<Weak<Shield>>,
    around: Option<Weak<Vec<crate::firing::Elsewhere>>>,
    held_still: Option<Weak<HeldStill>>,
    wake_lent: Option<crate::firing::WakeLent>,
    lent_by: Option<LentBy>,
}

impl Lending {
    /// Lends `net` with this lending's shield, and gives back what it had.
    pub(crate) fn lend(&mut self, net: &mut Net) -> Found {
        let opening = self.opening.as_mut();
        let by = opening.map(|opening| opening.lend(std::iter::once(&*net)));
        self.lend_with(net, by)
    }

    fn lend_with(&self, net: &mut Net, by: Option<LentBy>) -> Found {
        Found {
            shield: std::mem::replace(&mut net.shield, self.shield.as_ref().map(Arc::downgrade)),
            around: std::mem::replace(&mut net.around, self.abandoned.as_ref().map(Arc::downgrade)),
            held_still: std::mem::replace(
                &mut net.held_still,
                self.held.as_ref().map(Arc::downgrade),
            ),
            wake_lent: std::mem::replace(&mut net.wake_lent, self.wake.clone()),
            lent_by: std::mem::replace(&mut net.lent_by, by),
        }
    }

    /// [`lend`](Lending::lend) for every net of an erased token of a place
    /// with `nested`'s vtable, each found by the net's id, for
    /// [`restore_all`](Lending::restore_all). A token a firing reads lends
    /// nothing: a scope refuses it before it lends.
    pub(crate) fn lend_all(
        &mut self,
        nested: NestedVtable,
        value: &mut ErasedToken,
    ) -> Vec<(NetId, Found)> {
        let Some(value) = exclusive(value) else {
            return Vec::new();
        };
        let nets = (nested.nets_mut)(value);
        let opening = self.opening.as_mut();
        let by = opening.map(|opening| opening.lend(nets.iter().map(|(_, inner)| &**inner)));
        nets.into_iter()
            .map(|(_, inner)| (inner.id(), self.lend_with(inner, by)))
            .collect()
    }

    /// The scope, now to be opened, where a run until an instant of a net lent
    /// may move the clock.
    pub(crate) fn opening(&mut self) -> Option<Opening> {
        self.opening.take()
    }

    /// Puts back on `net` what [`lend`](Lending::lend) found there.
    pub(crate) fn restore(net: &mut Net, found: Found) {
        net.shield = found.shield;
        net.around = found.around;
        net.held_still = found.held_still;
        net.wake_lent = found.wake_lent;
        net.lent_by = found.lent_by;
    }

    /// [`restore`](Lending::restore) for every net of the token, matched by
    /// the net's id. A net the token did not carry when it was lent, one the
    /// closure built or moved in, is shielded by nothing once the scope
    /// ends.
    pub(crate) fn restore_all(
        nested: NestedVtable,
        value: &mut ErasedToken,
        mut found: Vec<(NetId, Found)>,
    ) {
        let Some(value) = exclusive(value) else {
            return;
        };
        for (_, inner) in (nested.nets_mut)(value) {
            let id = inner.id();
            let was = found
                .iter()
                .position(|(lent, _)| *lent == id)
                .map(|at| found.swap_remove(at).1);
            Lending::restore(
                inner,
                was.unwrap_or(Found {
                    shield: None,
                    around: None,
                    held_still: None,
                    wake_lent: None,
                    lent_by: None,
                }),
            );
        }
    }
}

impl Net {
    /// Whether this net's definition declared it exposed, with
    /// [`NetBuilder::exposed`](crate::NetBuilder::exposed): anyone outside it may
    /// then write to any of its places, ports or not, unless an encapsulated net
    /// around it shields it.
    ///
    /// The declaration, not the rule's answer, which is
    /// [`is_encapsulated`](Net::is_encapsulated). It is part of the definition, so a
    /// duplicate, a restored net and a rebuild from the same factory keep it, and
    /// a saved marking does not carry it.
    pub fn is_exposed(&self) -> bool {
        self.exposed
    }

    /// Whether this net is **encapsulated**: from outside it, tokens may be put,
    /// taken, removed or replaced only at its
    /// [ports](crate::NetBuilder::port).
    ///
    /// Every net is encapsulated unless its definition declares it
    /// [exposed](crate::NetBuilder::exposed). An encapsulated net that marks no
    /// port takes no token from outside at all.
    ///
    /// Outside a net, for this rule: a transition function, guard or key
    /// function of a transition of the net around it, by any arc; the
    /// program and its drivers; a runner's requests. Inside it: its own
    /// transitions' functions, guards and keys, the commands of its own
    /// controls, and the tokens its definition starts it with. A write
    /// outside the ports of an encapsulated net is
    /// [`NetError::EncapsulatedNet`], which says the three ways to make it
    /// land: mark the place as a port, start the net with the token in its
    /// definition, or declare the net exposed. Reading, firing and the
    /// whole-state acts (importing a marking, restoring, duplicating,
    /// saving) stay allowed for the program.
    ///
    /// A question changes no net: a guard, a priority and a selector are
    /// given `&Net` and a key function `&T`, so the compiler refuses them
    /// every change through this library. It cannot see a change through
    /// interior mutability in a token (a `Mutex` reached through `&T`) or
    /// through state the closure captured. A placement function owns the
    /// transition function's result, so a net that result carries is under
    /// the transition function's rule there.
    ///
    /// Three more rules, each a [`EncapsulatedRefusal`]:
    ///
    /// - **A transition function is held to its arc.** A transition
    ///   function writes an encapsulated net it holds only at the ports
    ///   that the input arc which handed it the net names in its
    ///   [`reaching`](crate::TakeArc::reaching): an arc that names none
    ///   lets it write no port ([`EncapsulatedRefusal::Undeclared`]).
    ///   Naming a port the transition function never writes, or one the net
    ///   lacks, is no error.
    /// - **A transition function writes no net inside the one it holds**, a
    ///   net one of its tokens carries or a subnet, at any depth, at a port
    ///   or not, encapsulated or exposed, through a handle to its place or
    ///   through a window of the held net
    ///   ([`EncapsulatedRefusal::Deeper`]): an arc names ports of the net
    ///   it hands over only.
    /// - **An encapsulated net shields the nets inside it.** Lent by
    ///   [`nested_scope`](Net::nested_scope) or
    ///   [`subnet_scope`](Net::subnet_scope) from inside an encapsulated net, at
    ///   any depth, a net takes no token from the program, its drivers or
    ///   the runner, at a port or not, and no import
    ///   ([`EncapsulatedRefusal::Around`]). It lands only when every net around is
    ///   declared exposed, the net's own rule allowing it; or the encapsulated net is
    ///   given a port and a transition that carries the token in. The knobs
    ///   of a shielded net stay the program's.
    ///
    /// A *window*, the place a net has for a port of one of its subnet
    /// places ([`port_of`](crate::NetBuilder::port_of)), is a place of the
    /// net that holds it, and can never be one of that net's ports: a write
    /// at it from outside is judged by the holding net's rule first, so it
    /// is refused when the holding net is encapsulated, and lands, the subnet's
    /// port taking it, when the holding net is exposed (and not shielded). A
    /// transition function that holds the net is refused every window of
    /// it, since the subnet is a net inside the one it holds.
    ///
    /// ```
    /// use petritype::{NetBuilder, NetError};
    ///
    /// let mut b = NetBuilder::new();
    /// let inbox = b.place::<String>("Inbox");
    /// let ledger = b.place::<String>("Ledger");
    /// b.port(inbox);
    /// let mut post = b.build()?;
    ///
    /// assert!(post.is_encapsulated(), "it does not declare itself exposed");
    /// post.put(inbox, "Dear Ada".to_owned());
    /// let refused = post.try_put(ledger, "IOU".to_owned());
    /// assert!(matches!(refused, Err(NetError::EncapsulatedNet { .. })));
    /// assert_eq!(post.count(ledger.id()), 0, "nothing landed");
    /// # Ok::<(), petritype::BuildError>(())
    /// ```
    pub fn is_encapsulated(&self) -> bool {
        !self.exposed
    }

    /// Whether a firing has lent this net to its transition function and
    /// has not ended.
    pub(crate) fn is_held(&self) -> bool {
        self.held.as_ref().is_some_and(Mark::is_live)
    }

    /// The mark this net carries, while the firing that set it lasts.
    fn live_mark(&self) -> Option<&Mark> {
        self.held.as_ref().filter(|mark| mark.is_live())
    }

    /// The hold of the firing whose transition function holds this net,
    /// while it lasts.
    pub(crate) fn holder(&self) -> Option<Arc<Hold>> {
        self.live_mark().and_then(|mark| mark.hold.upgrade())
    }

    /// The nearest encapsulated net around this one, while a scope that lent it
    /// from inside one lasts.
    pub(crate) fn live_shield(&self) -> Option<Arc<Shield>> {
        self.shield.as_ref().and_then(Weak::upgrade)
    }

    /// What a scope opened on this net lends with: through `window` for
    /// [`nested_scope`](Net::nested_scope) on a window, whose tokens rest in
    /// a port of the subnet behind it, and `None` otherwise.
    pub(crate) fn lending(&mut self, window: Option<Window>) -> Lending {
        let abandoned = self.abandoned_everywhere();
        Lending {
            shield: self.shield_for(window),
            abandoned: (!abandoned.is_empty()).then(|| Arc::new(abandoned)),
            held: self.held_lent(),
            wake: self.wake_to_lend(),
            opening: self.opening(),
        }
    }

    /// What holds the nets a scope opened on this net lends still, none
    /// when nothing does: this net's own hold, lent from a net around,
    /// which holds every net inside it; and every net inside it that a
    /// transition of it, or of a net around it, holds.
    fn held_lent(&self) -> Option<Arc<HeldStill>> {
        let lent = self.held_still.as_ref().and_then(Weak::upgrade);
        if lent.is_none() && self.holds.is_empty() {
            return None;
        }
        let around = self.refuse_while_held().err();
        let mut each: Vec<(NetId, crate::error::NetHeld)> =
            lent.map(|lent| lent.each.clone()).unwrap_or_default();
        each.extend(self.holds.iter().map(|&(transition, held)| {
            let path = self
                .find_way(held)
                .map(|way| crate::deep::split(&way).0)
                .unwrap_or_default();
            let by = crate::error::NetHeld {
                transition,
                name: self.transition_name(transition),
                net: self.id,
                around: self.display_name(),
                path,
            };
            (held, by)
        }));
        Some(Arc::new(HeldStill { around, each }))
    }

    /// The encapsulated nets around the nets a scope opened on this net
    /// lends that the opener is outside of, the nearest first, each keeping
    /// the next.
    fn shield_for(&self, window: Option<Window>) -> Option<Arc<Shield>> {
        // A transition function is on its side of the net its arc lent it.
        let mut around = (!self.is_held()).then(|| self.live_shield()).flatten();
        if self.is_encapsulated() {
            around = Some(Arc::new(Shield::of(self, around)));
        }
        if let Some(window) = window {
            let subnet = self.subnet_at(window);
            if subnet.is_encapsulated() {
                around = Some(Arc::new(Shield::of(subnet, around)));
            }
        }
        around
    }

    /// The subnet behind a window, to read.
    fn subnet_at(&self, window: Window) -> &Net {
        self.places[window.subnet.0 as usize]
            .subnet
            .as_deref()
            .expect("a window's subnet place holds its subnet")
            .net()
    }

    /// How a refusal names this net: by the template that built it, or by
    /// its id when no template did.
    pub(crate) fn display_name(&self) -> String {
        #[cfg(feature = "serde")]
        if let Some(template) = self.template() {
            return template.to_owned();
        }
        format!("{:?}", self.id)
    }

    /// The hold of the firing whose transition function holds this net, and
    /// the position of the input arc that lent it the net.
    pub(crate) fn held_by_arc(&self) -> Option<(Arc<Hold>, usize)> {
        let mark = self.live_mark()?;
        Some((mark.hold.upgrade()?, mark.arc))
    }

    /// The refusal of `act` at `place`, a place of this net by its name, by
    /// the rule of encapsulated nets.
    pub(crate) fn shut(
        &self,
        place: &str,
        act: &'static str,
        why: EncapsulatedRefusal,
    ) -> NetError {
        NetError::EncapsulatedNet {
            net: self.display_name(),
            place: Some(place.to_owned()),
            act,
            why,
            also: Box::default(),
        }
    }

    /// The room the firing whose transition function holds this net
    /// reserved at `place`, which the place counts as coming while the
    /// firing lasts.
    pub(crate) fn reserved_by_holder(&self, place: PlaceId) -> u32 {
        self.holder()
            .map_or(0, |hold| hold.reserved(self.id, place))
    }

    /// The room the firing whose transition function holds this net
    /// reserved in its places, by place, while the firing lasts: room this
    /// net's own transitions find taken, as its places count it coming.
    /// Empty for a net no firing ever held, which asks nothing more.
    pub(crate) fn held_room(&self) -> Vec<(PlaceId, u32)> {
        if self.held.is_none() {
            return Vec::new();
        }
        self.holder()
            .map_or_else(Vec::new, |hold| hold.room_in(self.id))
    }

    /// What the reach of the input arc at `arc`, which handed the transition
    /// function of `hold`'s firing this net, does not allow of its write
    /// `act` at the place `meta` declares: a place it does not name
    /// ([`EncapsulatedRefusal::Undeclared`]), or else, `adding` a token, a
    /// put beyond the most the reach declares there
    /// ([`NetError::BeyondReach`]), or at a place with a capacity where it
    /// declares no most, which no firing could reserve room for
    /// ([`NetError::ReachWithoutMost`]); and, `removing` one, a removal
    /// where the entry states none, or beyond the most it removes
    /// ([`NetError::RemovalBeyondReach`]). `put` and `removed` count what
    /// the function put there and removed from there before.
    pub(crate) fn beyond_reach(
        &self,
        (hold, arc): (&Hold, usize),
        (meta, act): (&PlaceMeta, &'static str),
        (adding, removing): (bool, bool),
        (put, removed): (usize, usize),
    ) -> Vec<NetError> {
        let Some((reach, rule)) = hold.entry(arc, &meta.name) else {
            return vec![self.shut(&meta.name, act, EncapsulatedRefusal::Undeclared)];
        };
        let transition = &hold.reach.transition;
        let name = &hold.reach.arcs[arc];
        let mut found = Vec::new();
        if adding {
            let took = |arc: usize| hold.reach.took.get(arc).copied().unwrap_or(0);
            let most = rule.at_most.map(|most| most.of(took));
            let put = crate::place::count_u32(put);
            match (most, meta.capacity) {
                (Some(most), _) if put >= most => found.push(NetError::BeyondReach {
                    net: self.display_name(),
                    place: meta.name.clone(),
                    transition: transition.clone(),
                    arc: name.clone(),
                    most,
                    put,
                    also: Box::default(),
                }),
                (None, Some(capacity)) => found.push(NetError::ReachWithoutMost {
                    arriving: None,
                    transition: transition.clone(),
                    arc: name.clone(),
                    reached: meta.name.clone(),
                    capacity,
                    also: Box::default(),
                }),
                _ => {}
            }
        }
        if removing {
            let removed = crate::place::count_u32(removed);
            // No removal stated is a most of none.
            let most = reach.removes.map_or(Some(0), |removes| removes.allows().1);
            if let Some(most) = most.filter(|&most| removed >= most) {
                found.push(NetError::RemovalBeyondReach {
                    net: self.display_name(),
                    place: meta.name.clone(),
                    transition: transition.clone(),
                    arc: name.clone(),
                    most,
                    removed,
                    also: Box::default(),
                });
            }
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    use crate::{Net, NetBuilder};

    /// An encapsulated post: `Inbox`, its port.
    fn post() -> Net {
        let mut b = NetBuilder::new();
        let inbox = b.place::<String>("Inbox");
        b.port(inbox);
        b.build().expect("a post")
    }

    /// An encapsulated net with a post in a token of `Sacks` and one in the subnet
    /// place `Branch`.
    fn office() -> Net {
        let mut b = NetBuilder::new();
        let sacks = b.place_nested::<Net>("Sacks");
        b.seed(sacks, [post()]);
        b.subnet_place("Branch", post());
        b.build().expect("an office")
    }

    fn lent_nothing(net: &Net) -> bool {
        net.held.is_none() && net.shield.is_none()
    }

    #[test]
    fn a_scope_takes_its_shield_away_also_when_its_closure_panics() {
        let mut office = office();
        let sacks = office.place_named("Sacks").unwrap();
        let branch = office.place_named("Branch").unwrap();
        let (token, _) = office.tokens(sacks).next().unwrap();
        let broke = catch_unwind(AssertUnwindSafe(|| {
            office.nested_scope(sacks, token, |nets| {
                assert!(nets[0].1.live_shield().is_some(), "shielded in the scope");
                panic!("the closure broke");
            })
        }));
        assert!(broke.is_err());
        assert!(lent_nothing(office.nested(sacks, token).unwrap()[0].1));
        let broke = catch_unwind(AssertUnwindSafe(|| {
            office.subnet_scope(branch, |subnet| {
                assert!(subnet.live_shield().is_some(), "shielded in the scope");
                panic!("the closure broke");
            })
        }));
        assert!(broke.is_err());
        assert!(lent_nothing(office.subnet(branch).unwrap()));
    }

    /// Should a net change after it arrived, so that a reach with no most
    /// meets a place with a capacity, the transition function's put there
    /// is refused as it is made. No call of the program changes a token's
    /// net in place (a scope refuses the swap), so the change is made here
    /// by hand.
    #[test]
    fn a_put_where_a_net_changed_after_it_arrived_is_refused_as_it_is_made() {
        use crate::{FailureKind, Launch, Lent, NetError, Outcome, PassOn, TakeArc};

        fn bus(capacity: Option<u32>) -> Net {
            let mut b = NetBuilder::new();
            let seats = b.place::<String>("Seats");
            b.port(seats);
            if let Some(capacity) = capacity {
                b.capacity(seats, capacity);
            }
            b.build().unwrap()
        }
        fn note(_: Lent<String>, bus: Lent<Net>) -> Result<(PassOn<Net>,), NetError> {
            let seats = bus.place_ref::<String>("Seats").expect("seats");
            bus.net().put(seats, "a bag".to_owned())?;
            Ok((bus.pass_on(),))
        }
        let mut b = NetBuilder::new();
        let queue = b.place::<String>("Queue");
        let stop = b.place_nested::<Net>("Stop");
        let gone = b.place_nested::<Net>("Gone");
        b.exposed();
        b.seed(queue, ["Ada".to_owned()]);
        b.seed(stop, [bus(None)]);
        let board = b
            .transition(
                "Board",
                (
                    TakeArc::new(queue).named("rider"),
                    TakeArc::new(stop).reaching(["Seats"]).named("bus"),
                ),
                (gone.named("bus").passing_on("bus"),),
                note,
            )
            .id();
        let mut net = b.build().unwrap();
        let value = net.places[stop.id().0 as usize].tokens.value_mut(0);
        *super::exclusive(value)
            .and_then(|value| value.downcast_mut::<Net>())
            .expect("a bus no firing reads") = bus(Some(4));

        let firing = net.fire_with(board, Launch::WAIT).unwrap().expect("named");
        let Some(Outcome::Failed(failed)) = firing.outcome() else {
            panic!("failed, not {:?}", firing.outcome());
        };
        assert_eq!(failed.kind, FailureKind::TransitionFunction);
        assert!(matches!(
            failed.error.downcast_ref::<NetError>(),
            Some(NetError::ReachWithoutMost {
                arriving: None,
                capacity: 4,
                ..
            })
        ));
        assert_eq!(
            failed.error.to_string(),
            "cannot put a token into \"Seats\", which has a capacity of 4, from a transition \
             function: arc \"bus\" of transition \"Board\" reaches \"Seats\" and declares no most \
             there: declare a most on the reach, a number or as many as an input arc took, so that \
             each firing can reserve room there"
        );
    }
}
