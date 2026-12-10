//! Encapsulated nets: every net takes tokens from outside it only at its ports,
//! unless its definition declares it exposed, a body is held to what its arc
//! declares, and an encapsulated net shields the nets inside it (DESIGN §6.9;
//! stage one 2026-11-23, stage two 2026-11-28).
//!
//! Two checks live here, and every public method of [`Net`] that writes
//! tokens asks one of them first:
//!
//! - **Tokens** ([`Net::admit`]). Putting, taking, removing, replacing or
//!   setting a token at a place of a net, in this order:
//!   1. while [`Net::press`] runs one of the net's own controls, the
//!      handler is inside, and writes anywhere;
//!   2. a body that holds the net, lent it by an input arc (the net carries
//!      the firing's mark), writes an encapsulated net at the ports the arc
//!      names in its [`reaching`](crate::TakeArc::reaching) and nowhere else,
//!      and an exposed net anywhere but at a window onto an encapsulated
//!      subnet. Nothing around the net counts: the body is on its side of it;
//!   3. anyone else, the program, its drivers, the runner, and a body at a
//!      net no arc handed it, writes an encapsulated net at its ports only and an
//!      exposed one anywhere, unless the net is *shielded*: lent by
//!      [`Net::nested_scope`] or [`Net::subnet_scope`] from inside an encapsulated
//!      net, at any depth, when nothing lands.
//!
//!   The net's own moves go round the check by internal paths: its seeds,
//!   a firing's outputs, a failed firing's restore, an import, a duplicate,
//!   and the firings it makes in the nets inside it.
//! - **Imports** ([`Net::admit_import`]). An import writes every place:
//!   refused into a shielded net.
//!
//! A net's knobs, firing it by name and draining its events need `&mut
//! Net`, which no body has: a body is lent a token's net as a
//! [`CarriedNet`](crate::CarriedNet), which reads it and writes at its
//! ports.
//!
//! **The mark.** A net a firing lends its body carries a [`Mark`], a
//! [`Weak`] to the [`Hold`] the firing owns and the index of the input arc
//! that lent it, whose ports the hold keeps. It lapses by itself when the
//! body has returned and the firing lands, or when the firing is dropped,
//! before any token the firing took is dropped: a token used up is held
//! by nothing, and its `Drop` may do what it likes with its nets. A
//! refusal is recorded on the hold, and the firing fails with the first one
//! after its body returns, even when the body dropped the `Err` that told
//! it; the ids of the nets it names go beside the firing's `Failed` event
//! (`said.rs`).
//!
//! **The shield.** A scope opened on an encapsulated net, or on a shielded one,
//! lends the nets inside it with a [`Weak`] to the name and id of the
//! nearest encapsulated net around (through a window, the subnet behind it
//! first), kept by the scope: it lapses when the scope ends, also when the
//! closure panics, and no duplicate, save or copy carries it. A
//! scope opened by a net's own control handler shields nothing by that
//! net, the handler being inside it, and the looking stops at a net a body
//! holds, whose side the body is on.

use std::sync::{Arc, Mutex, PoisonError, Weak};

use crate::carried::{Act, Write};
use crate::error::{EncapsulatedRefusal, NetError};
use crate::ids::{NetId, PlaceId, TokenId};
use crate::nested::NestedVtable;
use crate::net::Net;
use crate::place::{ErasedToken, PlaceSlot, Window, exclusive};

/// What a refused token write was, as [`NetError::EncapsulatedNet`] says it.
pub(crate) const PUT: &str = "put a token into";
/// See [`PUT`].
pub(crate) const ADD: &str = "add tokens to";
/// See [`PUT`].
pub(crate) const SET: &str = "set the tokens of";
/// See [`PUT`].
pub(crate) const REMOVE: &str = "remove a token from";
/// See [`PUT`].
pub(crate) const REPLACE: &str = "replace a token in";
/// The act of [`Net::nested_scope`] as a [`NetError::BeingRead`] names it.
pub(crate) const REACH_INTO: &str = "reach into a token of";
/// A turn in a token's nets, as [`Net::waiting`] names it when a reader
/// holds the token.
pub(crate) const STEP_THE_NETS_IN: &str = "step the nets of a token of";

/// What a refused import was, as [`NetError::EncapsulatedNet`] says it.
#[cfg(feature = "serde")]
pub(crate) const IMPORT: &str = "import a marking into";

/// What a firing shares with every net it lends its body: the first
/// refusal one of those nets gave, the ports each input arc of its
/// transition names, and what the body wrote.
///
/// The firing owns the [`Arc`] and each net it reaches holds a [`Weak`] in
/// its [`Mark`] (`Net::held`), so a net is held exactly while the firing
/// that marked it is under way. It is `Send + Sync`, because a body may run
/// on another thread with the token it was lent.
#[derive(Debug)]
pub(crate) struct Hold {
    /// The first refusal, kept until the firing takes it, and the nets it
    /// names, kept until the firing ends.
    refusal: Mutex<(Option<NetError>, Option<RefusedNets>)>,
    /// The transition's `reaches`, one entry per input arc, in arc order.
    reaches: Arc<[Vec<String>]>,
    /// What the body wrote into the nets of the tokens it took, in the
    /// order it wrote, for the landing to check and apply.
    writes: Mutex<Vec<Write>>,
    /// What the firing's body has done, against its real-time limit: once
    /// the engine abandons it, every write it tries is refused.
    watch: Arc<crate::firing::BodyWatch>,
}

/// The nets a refusal names, by id: the net it names first, and for
/// [`EncapsulatedRefusal::Around`] the encapsulated net around.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RefusedNets {
    pub(crate) net: NetId,
    pub(crate) around: Option<NetId>,
}

impl Hold {
    /// Keeps `refusal`, which names `nets`, unless an earlier one is kept
    /// already.
    fn record(&self, refusal: NetError, nets: RefusedNets) {
        let mut kept = self.refusal.lock().unwrap_or_else(PoisonError::into_inner);
        if kept.1.is_none() {
            *kept = (Some(refusal), Some(nets));
        }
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
    /// into the net `net`, which the firing fails with, and gives it back.
    pub(crate) fn refuse_write(&self, net: NetId, refusal: impl Fn() -> NetError) -> NetError {
        self.record(refusal(), RefusedNets { net, around: None });
        refusal()
    }

    /// The refusal of every write by a body the engine has abandoned, its
    /// time up: kept, and given back.
    pub(crate) fn refuse_if_abandoned(&self, net: NetId) -> Result<(), NetError> {
        if !self.watch.abandoned() {
            return Ok(());
        }
        let firing = self.watch.firing;
        Err(self.refuse_write(net, || NetError::FiringAbandoned { firing }))
    }

    /// Keeps a write the body made, for the landing.
    pub(crate) fn write(&self, write: Write) {
        self.writes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(write);
    }

    /// Whether the body removed `token` from `place` of the net `at` names
    /// already.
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

    /// Every write the body made, in order, taken out.
    pub(crate) fn take_writes(&self) -> Vec<Write> {
        std::mem::take(&mut *self.writes.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Whether the input arc at `arc` names `port` in its reaching.
    fn reaches(&self, arc: usize, port: &str) -> bool {
        self.reaches
            .get(arc)
            .is_some_and(|names| names.iter().any(|name| name == port))
    }
}

/// How a body holds a net: the firing's [`Hold`], and the arc that lent it
/// the net.
#[derive(Debug, Clone)]
pub(crate) struct Mark {
    /// The firing's hold, which lapses when the firing ends.
    hold: Weak<Hold>,
    /// The input arc at this index, in the transition's arc order, lent the
    /// body the net: an encapsulated one takes the body's writes at the ports
    /// the arc names.
    arc: usize,
}

impl Mark {
    /// The mark of the input arc at `arc` of the firing whose hold is
    /// `hold`, which is made the first time a firing lends a net, with its
    /// transition's `reaches`: most firings lend none, and allocate
    /// nothing.
    pub(crate) fn by_arc(
        hold: &mut Option<Arc<Hold>>,
        reaches: &Arc<[Vec<String>]>,
        arc: usize,
        watch: &Arc<crate::firing::BodyWatch>,
    ) -> Mark {
        let hold = hold.get_or_insert_with(|| {
            Arc::new(Hold {
                refusal: Mutex::default(),
                reaches: Arc::clone(reaches),
                writes: Mutex::default(),
                watch: Arc::clone(watch),
            })
        });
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
/// encapsulated or shielded itself.
///
/// The scope keeps it until it ends, also when the closure panics: the
/// shield lives in it, so every net it shielded is shielded no longer once
/// it is dropped, wherever that net went.
pub(crate) struct Lending {
    /// The nearest encapsulated net around the nets lent.
    shield: Option<Arc<Shield>>,
    /// The functions abandoned in the net the scope is opened on, in the
    /// nets inside it and around it, that still run: while one does, the
    /// nets lent launch nothing either (since 2026-12-06).
    abandoned: Option<Arc<Vec<crate::firing::Elsewhere>>>,
    /// What holds the nets lent still (since 2026-12-07), none when
    /// nothing does.
    held: Option<Arc<HeldStill>>,
}

/// What holds still the nets a scope lends, and the nets inside them
/// (since 2026-12-07): the hold on the net the scope is opened on, which
/// holds every net inside it, and every net at any depth inside it that a
/// transition of it or of a net around it holds, by the held net's id.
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

/// The nearest encapsulated net around a lent net, as a refusal names it: by
/// name, and by id.
#[derive(Debug)]
pub(crate) struct Shield {
    pub(crate) name: String,
    pub(crate) id: NetId,
}

/// What a [`Lending`] found on one net, for [`Lending::restore`].
pub(crate) struct Found {
    shield: Option<Weak<Shield>>,
    around: Option<Weak<Vec<crate::firing::Elsewhere>>>,
    held_still: Option<Weak<HeldStill>>,
}

impl Lending {
    /// Lends `net` with this lending's shield, and gives back what it had.
    pub(crate) fn lend(&self, net: &mut Net) -> Found {
        Found {
            shield: std::mem::replace(&mut net.shield, self.shield.as_ref().map(Arc::downgrade)),
            around: std::mem::replace(&mut net.around, self.abandoned.as_ref().map(Arc::downgrade)),
            held_still: std::mem::replace(
                &mut net.held_still,
                self.held.as_ref().map(Arc::downgrade),
            ),
        }
    }

    /// [`lend`](Lending::lend) for every net of an erased token of a place
    /// with `nested`'s vtable, each found by the net's id, for
    /// [`restore_all`](Lending::restore_all). A token a firing reads lends
    /// nothing: a scope refuses it before it lends.
    pub(crate) fn lend_all(
        &self,
        nested: NestedVtable,
        value: &mut ErasedToken,
    ) -> Vec<(NetId, Found)> {
        let Some(value) = exclusive(value) else {
            return Vec::new();
        };
        (nested.nets_mut)(value)
            .into_iter()
            .map(|(_, inner)| (inner.id(), self.lend(inner)))
            .collect()
    }

    /// Puts back on `net` what [`lend`](Lending::lend) found there.
    pub(crate) fn restore(net: &mut Net, found: Found) {
        net.shield = found.shield;
        net.around = found.around;
        net.held_still = found.held_still;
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
                }),
            );
        }
    }
}

/// A refusal of the token check, before the act is known: the net and the
/// place it names, and why, and the nets it names by id.
struct Refused {
    net: String,
    place: String,
    why: EncapsulatedRefusal,
    ids: RefusedNets,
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
    /// [exposed](crate::NetBuilder::exposed) (since 2026-11-28; from 2026-11-23
    /// only a net that marked a port was). An encapsulated net that marks no port
    /// takes no token from outside at all.
    ///
    /// Outside a net, for this rule: a body, guard or key function of a
    /// transition of the net around it, by any arc; the program and its
    /// drivers; a runner's requests. Inside it: its own transitions' bodies,
    /// guards and keys, the handlers of its own controls, and the tokens its
    /// definition starts it with. A write outside the ports of an encapsulated net
    /// is [`NetError::EncapsulatedNet`], which says the three ways to make it
    /// land: mark the place as a port, start the net with the token in its
    /// definition, or declare the net exposed. Reading, stepping and the
    /// whole-state acts (importing a marking, restoring, duplicating, saving)
    /// stay allowed for the program.
    ///
    /// A question changes no net: a guard, a priority and a selector are
    /// given `&Net` and a key function `&T`, so the compiler refuses them
    /// every change through this library. It cannot see a change through
    /// interior mutability in a token (a `Mutex` reached through `&T`) or
    /// through state the closure captured. An output distribution function
    /// owns the body's result, so a net that result carries is under the
    /// body's rule there.
    ///
    /// Three more rules (since 2026-11-28), each a [`EncapsulatedRefusal`]:
    ///
    /// - **A body is held to its arc.** A body writes an encapsulated net it holds
    ///   only at the ports that the input arc which handed it the net names
    ///   in its [`reaching`](crate::TakeArc::reaching): an arc that names none lets
    ///   it write no port ([`EncapsulatedRefusal::Undeclared`]). Naming a port the
    ///   body never writes, or one the net lacks, is no error.
    /// - **A body writes no encapsulated net inside the one it holds**, a net one
    ///   of its tokens carries or a subnet, at any depth, at a port or not
    ///   ([`EncapsulatedRefusal::Deeper`]): an arc names ports of the net it
    ///   hands over only.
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
    /// body that holds the exposed net is refused a window onto an encapsulated
    /// subnet, a net inside the one it holds.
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

    /// Whether a firing has lent this net to its body and has not ended.
    pub(crate) fn is_held(&self) -> bool {
        self.held.as_ref().is_some_and(Mark::is_live)
    }

    /// The mark this net carries, while the firing that set it lasts.
    fn live_mark(&self) -> Option<&Mark> {
        self.held.as_ref().filter(|mark| mark.is_live())
    }

    /// The hold of the firing whose body holds this net, while it lasts.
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
    pub(crate) fn lending(&self, window: Option<Window>) -> Lending {
        let abandoned = self.abandoned_everywhere();
        Lending {
            shield: self.shield_for(window).map(Arc::new),
            abandoned: (!abandoned.is_empty()).then(|| Arc::new(abandoned)),
            held: self.held_lent(),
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
            let by = crate::error::NetHeld {
                transition,
                name: self.transition_name(transition),
                net: self.id,
                path: self
                    .find_way(held)
                    .map(|way| crate::deep::split(&way).0)
                    .unwrap_or_default(),
            };
            (held, by)
        }));
        Some(Arc::new(HeldStill { around, each }))
    }

    /// The nearest encapsulated net around the nets a scope opened on this net
    /// lends, if there is one the opener is outside of.
    fn shield_for(&self, window: Option<Window>) -> Option<Shield> {
        let shield = |net: &Net| Shield {
            name: net.display_name(),
            id: net.id,
        };
        if let Some(window) = window {
            let subnet = self.subnet_at(window);
            if subnet.is_encapsulated() {
                return Some(shield(subnet));
            }
        }
        if self.inside {
            // A handler of this net's own control is inside it.
            return None;
        }
        if self.is_encapsulated() {
            return Some(shield(self));
        }
        if self.is_held() {
            // A body is on its side of the net its arc lent it.
            return None;
        }
        self.live_shield().map(|around| Shield {
            name: around.name.clone(),
            id: around.id,
        })
    }

    /// The subnet behind a window, to read.
    fn subnet_at(&self, window: Window) -> &Net {
        &self.places[window.subnet.0 as usize]
            .subnet
            .as_deref()
            .expect("a window's subnet place holds its subnet")
            .net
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

    /// The refusal `refusal()` makes, which names `nets`, recorded on the
    /// mark first when a body holds this net.
    fn refuse(&self, nets: RefusedNets, refusal: impl Fn() -> NetError) -> NetError {
        if let Some(hold) = self.live_mark().and_then(|mark| mark.hold.upgrade()) {
            hold.record(refusal(), nets);
        }
        refusal()
    }

    /// The token check, as the module comment orders it:
    /// [`NetError::EncapsulatedNet`] for a write from outside at a place of this
    /// net that the rule refuses, `act` saying what the write was ("put a
    /// token into").
    ///
    /// A place this net does not have passes, so that the caller's own
    /// check reports it as it always has.
    pub(crate) fn admit(&self, place: PlaceId, act: &'static str) -> Result<(), NetError> {
        if self.inside {
            return Ok(());
        }
        let Some(slot) = self.places.get(place.0 as usize) else {
            return Ok(());
        };
        let here = |why| Refused {
            net: self.display_name(),
            place: slot.meta.name.clone(),
            why,
            ids: RefusedNets {
                net: self.id,
                around: None,
            },
        };
        let refused = match (self.live_mark(), self.is_encapsulated()) {
            (Some(_), true) if !slot.meta.port => Some(here(EncapsulatedRefusal::NotAPort)),
            (Some(mark), true) => {
                let named = mark
                    .hold
                    .upgrade()
                    .is_some_and(|hold| hold.reaches(mark.arc, &slot.meta.name));
                (!named).then(|| here(EncapsulatedRefusal::Undeclared))
            }
            (Some(_), false) => self.behind_encapsulated_window(slot),
            (None, true) if !slot.meta.port => Some(here(EncapsulatedRefusal::NotAPort)),
            (None, _) => self.around(slot),
        };
        match refused {
            None => Ok(()),
            Some(Refused {
                net,
                place,
                why,
                ids,
            }) => Err(self.refuse(ids, || NetError::EncapsulatedNet {
                net: net.clone(),
                place: Some(place.clone()),
                act,
                why: why.clone(),
            })),
        }
    }

    /// For a body, a window of this exposed net onto an encapsulated subnet: a net
    /// inside the one it holds, named with its port.
    fn behind_encapsulated_window(&self, slot: &PlaceSlot) -> Option<Refused> {
        let window = slot.meta.window?;
        let subnet = self.subnet_at(window);
        subnet.is_encapsulated().then(|| Refused {
            net: subnet.display_name(),
            place: subnet.places[window.port.0 as usize].meta.name.clone(),
            why: EncapsulatedRefusal::Deeper,
            ids: RefusedNets {
                net: subnet.id,
                around: None,
            },
        })
    }

    /// The shield's refusal at `slot`, while a scope lends this net from
    /// inside an encapsulated one.
    fn around(&self, slot: &PlaceSlot) -> Option<Refused> {
        self.live_shield().map(|around| Refused {
            net: self.display_name(),
            place: slot.meta.name.clone(),
            why: EncapsulatedRefusal::Around {
                net: around.name.clone(),
            },
            ids: RefusedNets {
                net: self.id,
                around: Some(around.id),
            },
        })
    }

    /// [`admit`](Net::admit) for a method that has no `Result` to return
    /// it in: the refusal's message is the panic's.
    pub(crate) fn admit_or_panic(&self, place: PlaceId, act: &'static str) {
        if let Err(refusal) = self.admit(place, act) {
            panic!("{refusal}");
        }
    }

    /// The import check: [`NetError::InFlight`] while a firing of this
    /// net, or of one of its subnets at any depth, is in flight, which
    /// would land into the marking imported; and [`NetError::EncapsulatedNet`]
    /// with no place while a scope lends it from inside an encapsulated net, since
    /// an import writes every place.
    #[cfg(feature = "serde")]
    pub(crate) fn admit_import(&self) -> Result<(), NetError> {
        self.check_landed_deep()?;
        if self.inside {
            return Ok(());
        }
        match self.live_shield() {
            None => Ok(()),
            Some(around) => Err(NetError::EncapsulatedNet {
                net: self.display_name(),
                place: None,
                act: IMPORT,
                why: EncapsulatedRefusal::Around {
                    net: around.name.clone(),
                },
            }),
        }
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
}
