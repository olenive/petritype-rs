//! Why a run ended (`rules/firing.md` 36), as its
//! [`RunSummary`](crate::drivers::RunSummary) says: every reason that holds
//! ([`EndReason`]), and everything the run waits for ([`WaitedFor`]) with what
//! holds each thing back ([`HeldBackBy`]), in one order.
//!
//! It rests on the answers of the run's last round. A run that ended at its
//! limit on launches, or was stopped, asks no function here: it names what the
//! net has noted. A net in which nothing is timed, under way or abandoned waits
//! for nothing, and is not looked into.

use crate::clock::{Due, DueKind, SystemTime};
use crate::error::{PathStep, SelectionFailed, TokenUse, abandoned_how, firing_of};
use crate::firing::{Outranker, held_by_switch};
use crate::ids::{FiringId, NetId, TransitionId};
use crate::net::Net;
use crate::runs_inside::Thing;
use crate::summary::among_alike;
use crate::thread_limit::{Call, Stands, said_where, way_to};
use crate::waiting::{
    HeldAs, HolderState, KeptBack, OnClock, Waiting, WaitingAmount, WaitingHolder, WaitingToken,
    below, waits_until_let_go,
};

/// A reason why a run ended, in the order of
/// [`RunSummary::reasons`](crate::drivers::RunSummary::reasons).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum EndReason {
    /// The clock reads the instant the run was given
    /// ([`Limits::until`](crate::drivers::Limits::until)), or later.
    InstantReached,
    /// Its signal stopped it ([`RunSignal::stop`](crate::drivers::RunSignal::stop)).
    Stopped,
    /// Its limit on launches is spent
    /// ([`Limits::stop_after_n_firings`](crate::drivers::Limits::stop_after_n_firings)).
    LaunchLimitReached,
    /// It waits for something that it cannot bring about itself, which
    /// [`RunSummary::waits_for`](crate::drivers::RunSummary::waits_for) names.
    Waiting,
    /// Asked of a net inside another, it may move the clock no further
    /// ([`HorizonForRunsInside`](crate::HorizonForRunsInside)).
    HorizonReached,
    /// Nothing is left for it to do, and it waits for nothing.
    AtRest,
}

impl EndReason {
    /// The reason by name, as the protocol writes it: `"instant_reached"`.
    pub fn name(self) -> &'static str {
        match self {
            EndReason::InstantReached => "instant_reached",
            EndReason::Stopped => "stopped",
            EndReason::LaunchLimitReached => "launch_limit_reached",
            EndReason::Waiting => "waiting",
            EndReason::HorizonReached => "horizon_reached",
            EndReason::AtRest => "at_rest",
        }
    }
}

/// One thing that a run which ended waits for
/// ([`RunSummary::waits_for`](crate::drivers::RunSummary::waits_for)).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct WaitedFor {
    /// What it is. Whatever has an instant is a
    /// [`Clock`](WaitedForKind::Clock), whatever holds it back.
    pub kind: WaitedForKind,
    /// The thing for people, said where, innermost first. A program reads the
    /// fields.
    pub words: String,
    /// The way from the **outermost** net down to the net it is in, whichever
    /// net the run was asked of; for [`Held`](WaitedForKind::Held), to the net
    /// that is held.
    pub path: Vec<PathStep>,
    /// Its transition, in its net; `None` for a net that is held.
    pub transition: Option<TransitionId>,
    /// That transition's name.
    pub name: Option<String>,
    /// Its firing, in its net, where it has one.
    pub firing: Option<FiringId>,
    /// Its instant, on the tree's clock, where it has one: at or before the
    /// clock's reading for what has come due.
    pub at: Option<SystemTime>,
    /// What is due then.
    pub what: Option<DueKind>,
    /// Everything the run knows to hold it back.
    pub held_back_by: Vec<HeldBackBy>,
}

/// What a [`WaitedFor`] is: the kinds of a [`Waiting`](crate::Waiting), and two
/// more.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum WaitedForKind {
    /// Something due at an instant.
    Clock,
    /// A firing reserved, which waits for its launch.
    Launch,
    /// A launch that waits for a thread.
    Thread,
    /// A firing between tries whose transition is switched off.
    Switch,
    /// A transition that waits for a token in use, or for an amount that is
    /// being read.
    FreeToken,
    /// A net that a firing holds, with something enabled in it.
    Held,
    /// A function that the engine abandoned and that has not returned.
    AbandonedFunction,
    /// A firing in flight that cannot land, its net held; or, in a net around
    /// the run's, one that keeps the run from moving the clock.
    InFlight,
}

impl WaitedForKind {
    /// The kind by name, as the protocol writes it: `"free_token"`.
    pub fn name(self) -> &'static str {
        match self {
            WaitedForKind::Clock => "clock",
            WaitedForKind::Launch => "launch",
            WaitedForKind::Thread => "thread",
            WaitedForKind::Switch => "switch",
            WaitedForKind::FreeToken => "free_token",
            WaitedForKind::Held => "held",
            WaitedForKind::AbandonedFunction => "abandoned_function",
            WaitedForKind::InFlight => "in_flight",
        }
    }
}

/// One thing that holds back what a run that ended waits for
/// ([`WaitedFor::held_back_by`]). The [`path`](WaitingHolder::path) of a holder
/// leads from the outermost net down.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum HeldBackBy {
    /// A firing holds its net, by a token that carries the net or at a port,
    /// so that nothing launches there.
    #[non_exhaustive]
    HeldNet {
        /// The first firing that holds it.
        holder: WaitingHolder,
        /// When that firing is tried again, where it is between tries.
        next_try_at: Option<SystemTime>,
    },
    /// The token it would use is in use, or the amount it would take is being
    /// read.
    #[non_exhaustive]
    Token {
        /// The firing that uses it.
        holder: Option<WaitingHolder>,
        /// When that firing is tried again, where it is between tries.
        next_try_at: Option<SystemTime>,
        /// The token; `None` for an amount.
        token: Option<WaitingToken>,
        /// The amount. Hidden: its type is not settled.
        #[doc(hidden)]
        amount: Option<WaitingAmount>,
        /// What the transition would do with it.
        token_use: TokenUse,
    },
    /// Every thread it could have is in use.
    #[non_exhaustive]
    Thread {
        /// The first firing that has one.
        holder: WaitingHolder,
    },
    /// The run launches nothing new in the net it is in.
    #[non_exhaustive]
    NotFiredHere {
        /// Why.
        why: NotFiredHere,
    },
    /// A transition of higher priority, or a firing of one, goes before it.
    #[non_exhaustive]
    Outranked {
        /// What outranks it.
        outranker: Outranker,
    },
    /// A function that the engine abandoned has not returned, so that nothing
    /// launches in the tree.
    #[non_exhaustive]
    AbandonedFunction {
        /// Its firing, which has ended.
        holder: WaitingHolder,
    },
    /// Its transition is switched off.
    SwitchedOff,
}

/// A priority and an amount are finite, so each is equal to itself.
impl Eq for HeldBackBy {}

/// Why a run launches nothing new in a net
/// ([`HeldBackBy::NotFiredHere`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum NotFiredHere {
    /// The net is around the run's net, or beside it.
    Around,
    /// It is inside a place whose [stepping](crate::Stepping) is passive.
    Passive,
    /// It is held still for a transition that waits for its token.
    HeldStill,
}

impl NotFiredHere {
    /// The reason by name, as the protocol writes it: `"held_still"`.
    pub fn name(self) -> &'static str {
        match self {
            NotFiredHere::Around => "around",
            NotFiredHere::Passive => "passive",
            NotFiredHere::HeldStill => "held_still",
        }
    }
}

/// Why a run ended, for its summary.
#[derive(Debug, Default)]
pub(crate) struct WhyEnded {
    /// The one answer of what the net waits for ([`Net::waiting`]).
    pub(crate) waiting: Option<Waiting>,
    /// Every reason, the primary first.
    pub(crate) reasons: Vec<EndReason>,
    pub(crate) waits_for: Vec<WaitedFor>,
}

/// What a run that ends goes by as it names what it waits for.
#[derive(Default)]
struct Named<'a> {
    /// The instant it was given: what is due by then and by the clock's reading
    /// is named, and nothing later; with none, what is due later is named.
    until: Option<SystemTime>,
    /// Whether functions may be asked.
    asks: bool,
    /// Whether a recheck due by `until` is named, which a round more makes.
    rechecks: bool,
    /// What the run ended at, in its net or below, which is always named.
    stuck: Option<&'a Due>,
    /// Whether a firing in flight in a net that nothing holds is named: the
    /// run left it, the program landing it itself.
    left: bool,
    /// What is around the run's net that it could not do.
    around: Vec<Thing>,
}

/// Where a thing comes among the others (`rules/firing.md` 36): one with an
/// instant first, by it; then net by net in the walk down the tree; then as its
/// net has it.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Order {
    undated: bool,
    at: Option<SystemTime>,
    /// Of a net that is no more in the tree.
    gone: bool,
    stands: Stands,
    among: (u8, u64, u8, u64),
}

impl Order {
    fn due(at: SystemTime, stands: &Stands, index: usize, kind: DueKind) -> Order {
        let (kind, which) = among_alike(index, kind);
        Order {
            undated: false,
            at: Some(at),
            gone: false,
            stands: stands.clone(),
            among: (kind, which, 0, 0),
        }
    }

    /// Of a transition of the net at `stands`, by its index, or of that net.
    fn undated(stands: &Stands, thing: &WaitedFor) -> Order {
        // For one transition: as `time.md` 20 lists them, then the two more.
        let kind = match thing.kind {
            WaitedForKind::Launch => 0,
            WaitedForKind::Thread => 1,
            WaitedForKind::Switch => 2,
            WaitedForKind::FreeToken => 3,
            WaitedForKind::AbandonedFunction => 4,
            _ => 5,
        };
        let firing = thing.firing.map_or(0, FiringId::get);
        Order {
            undated: true,
            at: None,
            gone: false,
            stands: stands.clone(),
            among: match thing.transition {
                None => (0, 0, 0, 0),
                Some(transition) => (1, u64::from(transition.0), kind, firing),
            },
        }
    }
}

/// A net that the names are looked for in, as the walk came to it.
struct Here<'a> {
    net: &'a Net,
    /// The way down to it from the run's net, and the net around it there.
    path: &'a [PathStep],
    around: Option<&'a Net>,
    stands: &'a Stands,
    /// How a firing inside the run's net holds it, and whether one does at a
    /// port, and by the token that carries this very net, still in its place.
    held: HeldAs,
    at_port: bool,
    own_token: bool,
    /// Whether a firing has taken a token on the way.
    taken: bool,
    /// Whether it is inside a passive place, and held still for a transition.
    passive: bool,
    still: bool,
    /// The nets that the nets around it hold still.
    above: &'a [NetId],
}

/// The work of naming.
struct Names<'a> {
    top: &'a Net,
    by: &'a Named<'a>,
    now: SystemTime,
    /// Where the run's net stands, and where that is in words.
    stands: Stands,
    within: String,
    /// The abandoned functions of the tree, as what holds a launch back.
    abandoned: Vec<HeldBackBy>,
    /// The launches that wait for a thread, and whose thread that is.
    threads: Option<(Vec<KeptBack>, Call)>,
    /// Whether a net with nothing under way or enabled is passed over.
    passes_quiet: bool,
    found: Vec<(Order, WaitedFor)>,
    /// What is due later, and the rechecks among it.
    later: Vec<(Order, WaitedFor)>,
    asked_again: Vec<(Order, WaitedFor)>,
}

/// Something of a net that is due: when, its transition's index, and what.
type DueHere = (SystemTime, usize, DueKind);

impl Names<'_> {
    /// The way from the outermost net, of `path` from the run's net.
    fn whole_way(&self, path: &[PathStep]) -> Vec<PathStep> {
        below(&way_to(&self.stands), path)
    }

    fn holder(&self, holder: WaitingHolder) -> WaitingHolder {
        let path = holder.path.as_deref();
        WaitingHolder {
            path: path.map(|path| self.whole_way(path)),
            ..holder
        }
    }

    /// The firing that holds `here`, as what holds back, and in words.
    fn held_by(&self, here: &Here<'_>) -> Option<(HeldBackBy, String)> {
        if here.held == HeldAs::Free {
            return None;
        }
        if let Some((side, path, holder, who)) = self.top.holder_with_path(here.net.id, here.held) {
            let next_try_at = side.next_try_of(holder.firing);
            let holder = self.holder(WaitingHolder {
                path: Some(path),
                ..holder
            });
            let by = HeldBackBy::HeldNet {
                holder,
                next_try_at,
            };
            return Some((by, who));
        }
        let (holder, who) = self.top.loan_on_the_way(here.path)?;
        let by = HeldBackBy::HeldNet {
            holder: self.holder(holder),
            next_try_at: None,
        };
        Some((by, who))
    }

    /// The token in use that the transition at `index` of `here`, enabled, waits
    /// for, with the words that say so.
    fn token(&self, here: &Here<'_>, index: usize) -> Option<(HeldBackBy, String)> {
        if !self.by.asks {
            return None;
        }
        let net = here.net;
        if !net.kept_enabled(index) || net.kept_can_launch(index) {
            return None;
        }
        let held = net.token_in_use(TransitionId::of(net.family(), index))?;
        let found = net.free_token(self.top, here.path, index, held);
        let mut holder = found.holder;
        // A firing of the net around a subnet, which reads at a port of it.
        if holder.is_none()
            && let (Some(token), Some(around)) = (&found.token, here.around)
            && let Some(PathStep::Subnet { place }) = here.path.last()
            && let Some(window) = around.window_of(*place, token.place)
            && let Some(of_around) = around.token_holder(window, token.id)
        {
            holder = Some(of_around.under(&here.path[..here.path.len() - 1]));
        }
        let next_try_at = holder.as_ref().and_then(|holder| {
            let side = self.top.net_along(holder.path.as_deref()?)?;
            side.next_try_of(holder.firing)
        });
        let by = HeldBackBy::Token {
            holder: holder.map(|holder| self.holder(holder)),
            next_try_at,
            token: found.token,
            amount: found.amount,
            token_use: found.token_use,
        };
        Some((by, format!("{}{}", found.words, self.within)))
    }

    /// The thread that a launch of the transition at `index` of `here`, or the
    /// next try of its firing `firing`, waits for.
    fn thread(
        &self,
        here: &Here<'_>,
        index: usize,
        firing: Option<FiringId>,
    ) -> Option<HeldBackBy> {
        let (kept_back, has) = self.threads.as_ref()?;
        let waits = |each: &KeptBack| {
            each.path == here.path
                && each.transition.0 as usize == index
                && each.due.map(|(_, firing)| firing) == firing
        };
        kept_back.iter().any(waits).then(|| HeldBackBy::Thread {
            holder: WaitingHolder {
                path: Some(way_to(&has.stands)),
                ..has.holder()
            },
        })
    }

    /// What outranks the transition at `index` of `here`, which is due.
    fn outranker(&self, here: &Here<'_>, index: usize) -> Option<Outranker> {
        if !self.by.asks {
            return None;
        }
        let by = self.by.until.map_or(self.now, |until| until.min(self.now));
        here.net.outranker_at(index, by)
    }

    /// What holds back something of `here` that is due: where it is due by now,
    /// the firing that holds its net; the token, `token` where that is known
    /// already, or the thread it waits for; that the run launches nothing new
    /// there, or what outranks it; and each abandoned function. And, whenever it
    /// is due, that its transition is switched off.
    fn holding_back(
        &self,
        here: &Here<'_>,
        (at, index, kind): DueHere,
        token: Option<HeldBackBy>,
        switched_off: bool,
    ) -> Vec<HeldBackBy> {
        let mut by = Vec::new();
        if at <= self.now {
            let fires = kind == DueKind::Fire;
            let held = waits_until_let_go(kind, here.held);
            if held {
                by.extend(self.held_by(here).map(|(held, _)| held));
            }
            if fires {
                by.extend(token.or_else(|| Some(self.token(here, index)?.0)));
            }
            if fires || matches!(kind, DueKind::Try(_)) {
                by.extend(self.thread(here, index, firing_of_kind(kind)));
            }
            let why = match (here.passive, here.still) {
                (true, _) => Some(NotFiredHere::Passive),
                (false, true) => Some(NotFiredHere::HeldStill),
                (false, false) => None,
            };
            let why = why.filter(|_| fires || kind == DueKind::Recheck);
            if let Some(why) = why {
                by.push(HeldBackBy::NotFiredHere { why });
            } else if fires && !held {
                let outranker = self.outranker(here, index);
                by.extend(outranker.map(|outranker| HeldBackBy::Outranked { outranker }));
            }
            if fires || matches!(kind, DueKind::Try(_)) {
                by.extend(self.abandoned.iter().cloned());
            }
        }
        by.extend(switched_off.then_some(HeldBackBy::SwitchedOff));
        by
    }

    /// `due`, of `here`, with its order.
    fn dated(
        &self,
        here: &Here<'_>,
        due: DueHere,
        token: Option<HeldBackBy>,
    ) -> (Order, WaitedFor) {
        let (at, index, kind) = due;
        let said = here.net.due_here(index, at, kind);
        let held = (at <= self.now && waits_until_let_go(kind, here.held))
            .then(|| self.held_by(here))
            .flatten();
        let held = held.map_or_else(String::new, |(_, who)| format!(", its net held by {who}"));
        let waited = WaitedFor {
            kind: WaitedForKind::Clock,
            words: format!(
                "waits for the clock: {}{held}{}",
                said.words,
                said_where(here.stands)
            ),
            path: way_to(here.stands),
            transition: Some(said.transition),
            name: Some(said.name),
            firing: firing_of_kind(kind),
            at: Some(at),
            what: Some(kind),
            held_back_by: self.holding_back(here, due, token, said.switched_off),
        };
        (Order::due(at, here.stands, index, kind), waited)
    }

    /// Something of `here` that has no instant: of the transition at `index`,
    /// and its firing, or of the net itself.
    fn undated(
        &mut self,
        here: &Here<'_>,
        kind: WaitedForKind,
        (index, firing): (Option<usize>, Option<FiringId>),
        words: String,
        held_back_by: Vec<HeldBackBy>,
    ) {
        let waited = WaitedFor {
            kind,
            words,
            path: way_to(here.stands),
            transition: index.map(|index| TransitionId::of(here.net.family(), index)),
            name: index.map(|index| here.net.transitions[index].name.clone()),
            firing,
            at: None,
            what: None,
            held_back_by,
        };
        self.found
            .push((Order::undated(here.stands, &waited), waited));
    }

    /// What is waited for in `here`, and then in the nets inside it.
    fn walk(&mut self, here: &Here<'_>) {
        let named = self.dues(here);
        let named = self.enabled(here, named);
        self.under_way(here, &named);
        if !here.net.holds_nets {
            return;
        }
        let mut above = here.above.to_vec();
        above.extend(here.net.holds.iter().map(|&(_, held)| held));
        here.net.each_inside(&mut |inside| {
            if self.passes_quiet && inside.net.is_quiet_as_kept() {
                return;
            }
            let by_token = matches!(inside.step, PathStep::Token { .. });
            let held = inside.held || !inside.at_rest;
            let as_held = match (by_token, held) {
                (_, false) => HeldAs::Free,
                (true, true) => HeldAs::ByToken,
                (false, true) => HeldAs::AtPort,
            };
            let mut path = here.path.to_vec();
            path.push(inside.step.clone());
            let mut stands = here.stands.clone();
            stands.extend(here.net.stand_of(&inside.step));
            let passive = here.net.steps_past(inside.step.place());
            self.walk(&Here {
                net: inside.net,
                path: &path,
                around: Some(here.net),
                stands: &stands,
                held: here.held.max(as_held),
                at_port: here.at_port || as_held == HeldAs::AtPort,
                own_token: by_token && inside.held && inside.at_rest,
                taken: here.taken || !inside.at_rest,
                passive: here.passive || passive,
                still: here.still || above.contains(&inside.net.id),
                above: &above,
            });
        });
    }

    /// What is due in `here` that the run waits for: by its instant and the
    /// reading; what waits in a held net; and, for a run given no instant,
    /// later, in a net it fires in, or, a try or a deadline between tries, in a
    /// passive place's. What was named.
    fn dues(&mut self, here: &Here<'_>) -> Vec<(usize, Option<FiringId>)> {
        let mut named = Vec::new();
        for due in here.net.own_dues_in_order(self.by.asks) {
            let (at, index, kind) = due;
            let stuck = self.by.stuck.is_some_and(|stuck| {
                (stuck.at, stuck.kind) == (at, kind)
                    && stuck.transition.0 as usize == index
                    && stuck.path == here.path
            });
            if !stuck && self.by.until.is_some_and(|until| at > until) {
                continue;
            }
            let flight =
                firing_of_kind(kind).and_then(|firing| here.net.transitions[index].flight(firing));
            let flying = flight.filter(|flight| {
                matches!(kind, DueKind::Deadline(_)) && !flight.is_between_tries()
            });
            let held = waits_until_let_go(kind, here.held);
            let recheck = kind == DueKind::Recheck;
            let names = match flying {
                _ if stuck => true,
                Some(flight) => at <= self.now && held && !flight.watch.returned_in_time(),
                None if at <= self.now => {
                    held || self.by.until.is_some() && (self.by.rechecks || !recheck)
                }
                None => {
                    let between = matches!(kind, DueKind::Try(_) | DueKind::Deadline(_));
                    if self.by.until.is_none()
                        && here.held == HeldAs::Free
                        && (between || !here.passive)
                    {
                        let dated = self.dated(here, due, None);
                        named.push((index, firing_of_kind(kind)));
                        match recheck {
                            true => self.asked_again.push(dated),
                            false => self.later.push(dated),
                        }
                    }
                    false
                }
            };
            if names {
                let dated = self.dated(here, due, None);
                self.found.push(dated);
                named.push((index, firing_of_kind(kind)));
            }
        }
        named
    }

    /// What of `here` rests on what is enabled: each launch that waits for a
    /// thread; that the net is held with something enabled in it; and each
    /// transition that waits for a token in use, in a net the run fires in or
    /// one held so. Nothing of a net in a passive place, whose token a firing
    /// has taken, or that one holds at a port. What was named, with `named`.
    fn enabled(
        &mut self,
        here: &Here<'_>,
        mut named: Vec<(usize, Option<FiringId>)>,
    ) -> Vec<(usize, Option<FiringId>)> {
        if !self.by.asks {
            return named;
        }
        let timed_due = |index: usize| here.net.noted_due(index);
        for (index, firing, due, words) in self.threads_of(here) {
            if named.contains(&(index, firing)) {
                continue;
            }
            let due = match (due, timed_due(index)) {
                (Some(at), _) => firing.map(|firing| (at, index, DueKind::Try(firing))),
                (None, Some(at)) => Some((at, index, DueKind::Fire)),
                (None, None) => None,
            };
            match due {
                None => {
                    let by = self.thread(here, index, None).into_iter().collect();
                    let of = (Some(index), None);
                    self.undated(here, WaitedForKind::Thread, of, words, by);
                }
                Some(due) if self.by.until.is_none() => {
                    let dated = self.dated(here, due, None);
                    self.found.push(dated);
                    named.push((index, firing));
                }
                Some(_) => {}
            }
        }
        if here.passive || here.taken || here.at_port {
            return named;
        }
        if !here.net.readiness().busy {
            return named;
        }
        let held = self.held_by(here);
        if here.own_token
            && let Some((by, who)) = &held
            && here.net.enabled_deep()
        {
            let words = format!(
                "the net has something enabled and is held by {who}{}",
                said_where(here.stands)
            );
            let by = vec![by.clone()];
            self.undated(here, WaitedForKind::Held, (None, None), words, by);
        }
        for index in 0..here.net.transitions.len() {
            if named.contains(&(index, None)) {
                continue;
            }
            let Some((token, words)) = self.token(here, index) else {
                continue;
            };
            match timed_due(index) {
                None => {
                    let by = held.iter().map(|(by, _)| by.clone()).chain([token]);
                    let of = (Some(index), None);
                    self.undated(here, WaitedForKind::FreeToken, of, words, by.collect());
                }
                Some(at) if self.by.until.is_none() && at <= self.now => {
                    let dated = self.dated(here, (at, index, DueKind::Fire), Some(token));
                    self.found.push(dated);
                }
                Some(_) => {}
            }
        }
        named
    }

    /// The launches of `here` that wait for a thread: the transition's index,
    /// for a due try its firing and when it came due, and the words.
    fn threads_of(
        &self,
        here: &Here<'_>,
    ) -> Vec<(usize, Option<FiringId>, Option<SystemTime>, String)> {
        let Some((kept_back, has)) = &self.threads else {
            return Vec::new();
        };
        let of_here = kept_back.iter().filter(|each| each.path == here.path);
        of_here
            .map(|each| {
                let words = format!("{}{}", each.words(has), said_where(here.stands));
                let index = each.transition.0 as usize;
                let (at, firing) = each.due.unzip();
                (index, firing, at, words)
            })
            .collect()
    }

    /// The firings under way in `here` that wait with no instant, but for those
    /// `named`: one reserved, for its launch; one between tries, for its switch;
    /// one in flight, for its net to be let go.
    fn under_way(&mut self, here: &Here<'_>, named: &[(usize, Option<FiringId>)]) {
        for (index, slot) in here.net.transitions.iter().enumerate() {
            for flight in &slot.flights {
                if named.contains(&(index, Some(flight.id)))
                    || flight.is_reserved() && flight.cancel_asked()
                {
                    continue;
                }
                let firing = firing_of(flight.id, &slot.name);
                let held = self.held_by(here);
                let (kind, words) = match flight {
                    flight if flight.is_reserved() => (
                        WaitedForKind::Launch,
                        format!("{firing} waits for a launch"),
                    ),
                    flight if flight.is_between_tries() => {
                        if slot.switched_on || flight.cancel_asked() {
                            continue;
                        }
                        (WaitedForKind::Switch, held_by_switch(flight.id, &slot.name))
                    }
                    _ => {
                        let by_token = held.as_ref().filter(|_| here.held == HeldAs::ByToken);
                        let words = match by_token {
                            Some((_, who)) => {
                                format!("{firing} is in flight, its net held by {who}")
                            }
                            None if self.by.left => format!("{firing} is in flight"),
                            None => continue,
                        };
                        (WaitedForKind::InFlight, words)
                    }
                };
                let mut by: Vec<HeldBackBy> = held.into_iter().map(|(by, _)| by).collect();
                if kind == WaitedForKind::Launch && !slot.switched_on {
                    by.push(HeldBackBy::SwitchedOff);
                }
                let words = format!("{words}{}", said_where(here.stands));
                self.undated(here, kind, (Some(index), Some(flight.id)), words, by);
            }
        }
    }

    /// Each abandoned function of the tree that has not returned.
    fn abandoned(&mut self) {
        for each in self.top.abandoned_everywhere() {
            let stands = each.stands.clone().unwrap_or_default();
            let waited = WaitedFor {
                kind: WaitedForKind::AbandonedFunction,
                words: format!(
                    "the function of {}, abandoned when its firing {}, has not returned{}",
                    firing_of(each.firing, &each.name),
                    abandoned_how(each.kind),
                    said_where(&stands)
                ),
                path: way_to(&stands),
                transition: Some(each.transition),
                name: Some(each.name),
                firing: Some(each.firing),
                at: None,
                what: None,
                held_back_by: Vec::new(),
            };
            let order = Order {
                gone: each.stands.is_none(),
                ..Order::undated(&stands, &waited)
            };
            self.found.push((order, waited));
        }
    }

    /// What is around the run's net: each thing due, and each firing in flight
    /// that is not named with an instant.
    fn around(&mut self) {
        for thing in &self.by.around {
            let named = |other: &Thing| {
                other.due.is_some()
                    && other.stands == thing.stands
                    && (other.transition, other.firing) == (thing.transition, thing.firing)
            };
            let recheck = matches!(thing.due, Some((_, DueKind::Recheck)));
            let late = thing.due.is_some_and(|(at, _)| Some(at) > self.by.until);
            if recheck && !self.by.rechecks
                || late
                || thing.due.is_none() && self.by.around.iter().any(named)
            {
                continue;
            }
            let mut by: Vec<HeldBackBy> = Vec::new();
            by.extend(thing.held.as_ref().map(|held| HeldBackBy::HeldNet {
                holder: held.holder.clone(),
                next_try_at: held.next_try_at,
            }));
            by.push(HeldBackBy::NotFiredHere {
                why: NotFiredHere::Around,
            });
            if matches!(thing.due, Some((_, DueKind::Fire | DueKind::Try(_)))) {
                by.extend(self.abandoned.iter().cloned());
            }
            by.extend(thing.switched_off.then_some(HeldBackBy::SwitchedOff));
            let waited = WaitedFor {
                kind: match thing.due {
                    Some(_) => WaitedForKind::Clock,
                    None => WaitedForKind::InFlight,
                },
                words: format!("{}{}", thing.words(None), said_where(&thing.stands)),
                path: way_to(&thing.stands),
                transition: Some(thing.transition),
                name: Some(thing.name.clone()),
                firing: thing.firing,
                at: thing.due.map(|(at, _)| at),
                what: thing.due.map(|(_, kind)| kind),
                held_back_by: by,
            };
            let order = match thing.due {
                Some((at, kind)) => {
                    Order::due(at, &thing.stands, thing.transition.0 as usize, kind)
                }
                None => Order::undated(&thing.stands, &waited),
            };
            self.found.push((order, waited));
        }
    }
}

fn firing_of_kind(kind: DueKind) -> Option<FiringId> {
    match kind {
        DueKind::Deadline(firing) | DueKind::Try(firing) => Some(firing),
        DueKind::Fire | DueKind::Recheck => None,
    }
}

impl Net {
    /// Everything that a run of this net that ends waits for, `by` what it goes
    /// by. Where nothing in the net or a net inside it is timed, under way or
    /// abandoned, no net is looked into.
    fn waited_for(&self, by: &Named<'_>) -> Vec<WaitedFor> {
        if self.waits_for_nothing() && by.around.is_empty() {
            return Vec::new();
        }
        let summary = self.summary();
        let in_use = !summary.is_at_rest() || !self.abandoned_everywhere().is_empty();
        let threads = by.asks.then(|| self.kept_back_for_a_thread()).flatten();
        let own = self.kept.any_timed() || self.kept.reads_external();
        if !(in_use || own || self.holds_nets || threads.is_some() || !by.around.is_empty()) {
            return Vec::new();
        }
        let now = self.now();
        let stands = self.clock.stands_now();
        let mut abandoned = self.abandoned_everywhere();
        abandoned.sort_by(|one, other| {
            let order =
                |each: &crate::firing::Elsewhere| (each.stands.is_none(), each.stands.clone());
            order(one).cmp(&order(other))
        });
        let abandoned = abandoned
            .into_iter()
            .map(|each| HeldBackBy::AbandonedFunction {
                holder: WaitingHolder {
                    firing: each.firing,
                    transition: each.transition,
                    name: each.name,
                    path: Some(way_to(&each.stands.unwrap_or_default())),
                    state: HolderState::Keeps,
                    cancel_asked: false,
                },
            });
        // What is due by an instant may be in a passive place's net, which a
        // net that has nothing else to tell does not tell the net around it.
        let passes_quiet = by.until.is_none() || self.due_as_noted().is_none_or(|due| due > now);
        let mut names = Names {
            top: self,
            by: &Named {
                asks: by.asks && (in_use || threads.is_some()),
                around: by.around.clone(),
                ..*by
            },
            now,
            within: said_where(&stands),
            abandoned: abandoned.collect(),
            threads,
            passes_quiet,
            found: Vec::new(),
            later: Vec::new(),
            asked_again: Vec::new(),
            stands: stands.clone(),
        };
        if in_use || own || self.holds_nets || names.threads.is_some() {
            names.walk(&Here {
                net: self,
                path: &[],
                around: None,
                stands: &stands,
                held: HeldAs::Free,
                at_port: false,
                own_token: false,
                taken: false,
                passive: false,
                still: false,
                above: &self.held_from_around(),
            });
        }
        names.abandoned();
        names.around();
        let Names {
            mut found,
            later,
            asked_again,
            ..
        } = names;
        // A recheck that comes sooner than everything else that is due later.
        if let Some(first) = later.iter().filter_map(|(order, _)| order.at).min() {
            let sooner = |(order, _): &(Order, WaitedFor)| order.at < Some(first);
            found.extend(asked_again.into_iter().filter(sooner));
            found.extend(later);
        }
        found.sort_by(|(one, _), (other, _)| one.cmp(other));
        found.into_iter().map(|(_, waited)| waited).collect()
    }

    /// Whether, by its own parts alone, this net waits for nothing: an outermost
    /// net that holds no nets, in which nothing is under way, abandoned or timed,
    /// no function that is over keeps a token and nothing reads external state.
    fn waits_for_nothing(&self) -> bool {
        !self.holds_nets
            && self.clock.is_outermost()
            && self.abandoned.is_empty()
            && self.unreleased.is_empty()
            && self.loaned.is_empty()
            && self.elsewhere.is_empty()
            && !self.kept.any_timed()
            && !self.kept.reads_external()
            && self.transitions.iter().all(|slot| slot.flights.is_empty())
    }

    /// Why a run of this net, given `until`, ends that came to rest: `None`
    /// where it goes on, a launch that waited for a thread of a firing around
    /// this net having been given one since its round looked.
    ///
    /// A run given an instant, on a clock that stands still, may have ended
    /// short of it at something due by the clock's reading that it could not do,
    /// around its net too (`time.md` 26): the clock then names that.
    pub(crate) fn why_at_rest(&self, until: Option<SystemTime>) -> Option<WhyEnded> {
        if self.waits_for_nothing() {
            #[cfg(feature = "check-kept-answers")]
            assert_eq!(self.waiting(), None, "a net with nothing under way waits");
            return Some(self.waited_for_nothing(until, EndReason::AtRest));
        }
        let _work = self.begin_need();
        let now = self.now();
        let still = self.clock_rate() == Some(0.0);
        let (horizon, around) = match until.filter(|_| still).and_then(|_| self.around_a_run()) {
            Some((horizon, things)) => (Some(horizon), things),
            None => (None, Vec::new()),
        };
        let own = until
            .and_then(|_| self.first_due())
            .filter(|due| due.at <= now);
        let first_around = around
            .iter()
            .filter(|thing| thing.due.is_some())
            .min_by_key(|thing| thing.when());
        let own_first = |own: &Due, thing: &Thing| {
            let stands = self.stands_along(&own.path);
            let among = among_alike(own.transition.0 as usize, own.kind);
            Some((own.at, &stands, among)) < thing.when()
        };
        let first_around =
            first_around.filter(|thing| !own.as_ref().is_some_and(|own| own_first(own, thing)));
        let waiting = match (first_around, &own) {
            (Some(thing), _) => self.waiting_for_what_is_around(thing),
            (None, Some(due)) => self.waiting_for_what_is_due(due.clone()),
            (None, None) => self.waiting(),
        };
        if waiting.is_none() && self.may_launch_beside_others() {
            return None;
        }
        let stuck = own.is_some() || first_around.is_some();
        let reached = until.is_some_and(|until| self.clock.shared().has_come_to(until));
        let may_move = until
            .zip(horizon)
            .is_some_and(|(until, horizon)| horizon.as_far_as(until, now).is_some());
        // A firing in flight around holds the clock where nothing else does.
        let clock_held = !stuck && !reached && may_move && !around.is_empty();
        let around = around
            .into_iter()
            .filter(|thing| clock_held || thing.due.is_some())
            .collect();
        let (rests, waiting) = self.ended(waiting);
        let waits_for = match rests && !clock_held {
            true => Vec::new(),
            false => self.waited_for(&Named {
                until,
                asks: true,
                rechecks: true,
                stuck: own.as_ref(),
                left: true,
                around,
            }),
        };
        #[cfg(feature = "check-kept-answers")]
        if until.is_none() {
            let named = waiting
                .as_ref()
                .is_none_or(|waiting| waits_for.iter().any(|each| each.is(waiting)));
            assert!(
                named,
                "a run waits for {waiting:?}, and names {waits_for:?}"
            );
        }
        let at_horizon = until
            .zip(horizon)
            .is_some_and(|(until, horizon)| horizon.is_reached(until, now));
        Some(WhyEnded::of(
            waiting,
            waits_for,
            &[
                (EndReason::InstantReached, reached),
                (EndReason::HorizonReached, at_horizon),
                (EndReason::AtRest, rests && !clock_held),
            ],
        ))
    }

    /// Why a run on a clock that moves ends at its instant `until`, nothing of
    /// it in flight, its limit on launches spent where `capped`
    /// ([`left_at`](Net::left_at)).
    ///
    /// # Errors
    ///
    /// As [`would_launch`](Net::would_launch)'s, its panics among them.
    pub(crate) fn why_at(
        &self,
        until: SystemTime,
        capped: bool,
    ) -> Result<WhyEnded, SelectionFailed> {
        let _work = self.begin_need();
        let (more, rests, waiting) = self.left_at(until, capped)?;
        let waits_for = self.waited_for(&Named {
            until: Some(until),
            asks: !capped,
            rechecks: !more,
            ..Named::default()
        });
        let rests = rests && waits_for.is_empty();
        Ok(WhyEnded::of(
            waiting,
            waits_for,
            &[
                (EndReason::InstantReached, true),
                (EndReason::LaunchLimitReached, capped),
                (EndReason::AtRest, rests),
            ],
        ))
    }

    /// Why a run of this net, given `until`, ended because of `ended`, waiting
    /// for nothing: that, after its instant where the clock has come to it.
    fn waited_for_nothing(&self, until: Option<SystemTime>, ended: EndReason) -> WhyEnded {
        let reached = until.is_some_and(|until| self.clock.shared().has_come_to(until));
        WhyEnded {
            reasons: match reached {
                true => vec![EndReason::InstantReached, ended],
                false => vec![ended],
            },
            ..WhyEnded::default()
        }
    }

    /// Why a run of this net, given `until`, ended because of `ended`, its limit
    /// on launches or a stop: that, with every other reason that no function is
    /// asked for, and what is known without asking. It does not say that the
    /// nets are at rest, which would ask.
    pub(crate) fn why_without_asking(
        &self,
        ended: EndReason,
        until: Option<SystemTime>,
    ) -> WhyEnded {
        if self.waits_for_nothing() {
            return self.waited_for_nothing(until, ended);
        }
        let still = until.filter(|_| self.clock_rate() == Some(0.0));
        let around = still.and_then(|until| Some((until, self.around_a_run()?)));
        let now = self.now();
        let (at_horizon, mut around) = match around {
            Some((until, (horizon, things))) => (horizon.is_reached(until, now), things),
            None => (false, Vec::new()),
        };
        around.retain(|thing| thing.due.is_some());
        let waits_for = self.waited_for(&Named {
            until,
            around,
            ..Named::default()
        });
        let reached = until.is_some_and(|until| self.clock.shared().has_come_to(until));
        WhyEnded::of(
            None,
            waits_for,
            &[
                (EndReason::InstantReached, reached),
                (ended, true),
                (EndReason::HorizonReached, at_horizon),
            ],
        )
    }

    /// What this net waits for, a run of it having ended at `thing` around it
    /// ([`waiting`](Net::waiting)): the clock names that, by its net, since no
    /// way down from this one leads there.
    fn waiting_for_what_is_around(&self, thing: &Thing) -> Option<Waiting> {
        let (at, what) = thing.due?;
        let clock = crate::waiting::ClockWaiting {
            words: thing.words(Some(&thing.net.name())),
            at,
            what,
            transition: thing.transition,
            name: thing.name.clone(),
            path: Vec::new(),
            switched_off: thing.switched_off,
            holder: thing.held.as_ref().map(|held| WaitingHolder {
                path: None,
                ..held.holder.clone()
            }),
        };
        let stuck = OnClock {
            clock,
            around: None,
        };
        self.first_waiting(Some(stuck), self.seen())
            .map(|(waiting, _)| waiting)
    }

    /// Everything that a run of this net, an outermost one, waits for as it ends
    /// at rest, given `until`; and whether the net is at rest.
    ///
    /// Hidden: for the runner crate, whose started net says it once it stops.
    #[doc(hidden)]
    pub fn why_a_run_ends(&self, until: Option<SystemTime>) -> (Vec<EndReason>, Vec<WaitedFor>) {
        let ended = self.why_at_rest(until).unwrap_or_default();
        (ended.reasons, ended.waits_for)
    }

    /// The same of a run that ends at its instant `until` on a clock that moves,
    /// `in_flight` where a firing it does not wait for is, read in the piece of
    /// work numbered `since` ([`last_piece_of_work`](Net::last_piece_of_work)).
    ///
    /// # Errors
    ///
    /// As [`would_launch`](Net::would_launch)'s, its panics among them.
    ///
    /// Hidden: for the runner crate, whose started net stops there.
    #[doc(hidden)]
    pub fn why_a_run_ends_at(
        &self,
        until: SystemTime,
        since: u64,
    ) -> Result<(Vec<EndReason>, Vec<WaitedFor>), SelectionFailed> {
        let _work = crate::clock::Work::resume(&self.clock, since);
        let more = self.would_launch()? || self.summary().flights > 0;
        let waits_for = self.waited_for(&Named {
            until: Some(until),
            asks: true,
            rechecks: !more,
            ..Named::default()
        });
        let rests = !more && waits_for.is_empty() && self.waiting().is_none();
        let ended = WhyEnded::of(
            None,
            waits_for,
            &[
                (EndReason::InstantReached, true),
                (EndReason::AtRest, rests),
            ],
        );
        Ok((ended.reasons, ended.waits_for))
    }

    /// The next try of the firing `firing` of this net, where it is between
    /// tries and is to be tried again.
    fn next_try_of(&self, firing: FiringId) -> Option<SystemTime> {
        let tries = self.next_tries().into_iter();
        tries
            .filter(|&(_, _, id)| id == firing)
            .map(|(at, ..)| at)
            .next()
    }

    /// The net that `path` leads down to from this one.
    fn net_along(&self, path: &[PathStep]) -> Option<&Net> {
        path.iter().try_fold(self, |net, step| net.step_into(step))
    }

    /// The loan, not yet dropped, that keeps a token on the way `path` down from
    /// this net: the firing whose function was handed it, and that in words.
    fn loan_on_the_way(&self, path: &[PathStep]) -> Option<(WaitingHolder, String)> {
        let mut net = self;
        // The net around, where the last step was into its subnet: a loan of a
        // token at a port may be of a firing there.
        let mut around: Option<(&Net, crate::PlaceId)> = None;
        for (at, step) in path.iter().enumerate() {
            if let PathStep::Token { place, token, .. } = step {
                let here = net
                    .token_holder(*place, *token)
                    .map(|found| (net, at, found));
                let found = here.or_else(|| {
                    let (outer, subnet) = around?;
                    let window = outer.window_of(subnet, *place)?;
                    Some((outer, at - 1, outer.token_holder(window, *token)?))
                });
                if let Some((side, up_to, found)) = found.filter(|(.., found)| found.loan) {
                    let who = format!(
                        "a loan that {} of net {:?} was handed, until it is dropped",
                        firing_of(found.holder.firing, &found.holder.name),
                        side.display_name()
                    );
                    return Some((found.under(&path[..up_to]), who));
                }
            }
            around = match step {
                PathStep::Subnet { place } => Some((net, *place)),
                PathStep::Token { .. } => None,
            };
            net = net.step_into(step)?;
        }
        None
    }

    /// When the timed transition at `index` is due, as last noted, where it is
    /// enabled.
    fn noted_due(&self, index: usize) -> Option<SystemTime> {
        if !self.kept.any_timed() {
            return None;
        }
        self.kept.waits().each.get(index)?.as_ref()?.due?.ok()
    }

    /// The place this net has for the port `port` of its subnet place `place`.
    fn window_of(&self, place: crate::PlaceId, port: crate::PlaceId) -> Option<crate::PlaceId> {
        let onto = |slot: &crate::place::PlaceSlot| {
            let window = slot.meta.window;
            window.is_some_and(|window| window.subnet == place && window.port == port)
        };
        let at = self.places.iter().position(onto)?;
        Some(crate::PlaceId(at as u32))
    }

    /// Whether no step of this net enters the nets of its place `place`.
    fn steps_past(&self, place: crate::PlaceId) -> bool {
        let slot = self.places.get(place.0 as usize);
        slot.is_some_and(|slot| slot.meta.stepping == crate::Stepping::Passive)
    }
}

#[cfg(feature = "check-kept-answers")]
impl WaitedFor {
    /// Whether this is what `waiting` tells, as far as names say.
    fn is(&self, waiting: &Waiting) -> bool {
        let of = |kind, name: &str, firing: Option<FiringId>| {
            (self.kind, self.name.as_deref()) == (kind, Some(name)) && self.firing == firing
        };
        match waiting {
            Waiting::Clock(clock) => {
                of(
                    WaitedForKind::Clock,
                    &clock.name,
                    firing_of_kind(clock.what),
                ) && (self.at, self.what) == (Some(clock.at), Some(clock.what))
            }
            Waiting::Launch(launch) => of(WaitedForKind::Launch, &launch.name, Some(launch.firing)),
            Waiting::Switch(switch) => of(WaitedForKind::Switch, &switch.name, Some(switch.firing)),
            // Of a timed transition or a try, named with its instant.
            Waiting::Thread(thread) => {
                of(WaitedForKind::Thread, &thread.name, None)
                    || of(WaitedForKind::Clock, &thread.name, thread.firing)
            }
            Waiting::FreeToken(free) => {
                of(WaitedForKind::FreeToken, &free.name, None)
                    || of(WaitedForKind::Clock, &free.name, None)
            }
            Waiting::Held(_) => {
                matches!(self.kind, WaitedForKind::Held | WaitedForKind::InFlight)
            }
        }
    }
}

impl WhyEnded {
    /// Of `waiting` and `waits_for`, with those of `others` that hold.
    fn of(
        waiting: Option<Waiting>,
        waits_for: Vec<WaitedFor>,
        others: &[(EndReason, bool)],
    ) -> WhyEnded {
        let waits = (EndReason::Waiting, !waits_for.is_empty());
        let mut reasons: Vec<EndReason> = others
            .iter()
            .chain([&waits])
            .filter(|(_, holds)| *holds)
            .map(|(reason, _)| *reason)
            .collect();
        reasons.sort();
        #[cfg(feature = "check-kept-answers")]
        assert!(
            !reasons.is_empty(),
            "a run ended for no reason, waiting for {waiting:?}"
        );
        WhyEnded {
            waiting,
            reasons,
            waits_for,
        }
    }
}

impl Thing {
    /// It in words, of the net called `net` where that is given: what is due,
    /// with the firing that holds its net, or that it is in flight.
    fn words(&self, net: Option<&str>) -> String {
        let of = net.map_or_else(String::new, |net| format!(" of net {net:?}"));
        let Some((at, kind)) = self.due else {
            let firing = self
                .firing
                .map_or_else(String::new, |firing| firing_of(firing, &self.name));
            return format!("{firing}{of} is in flight");
        };
        let what = match (kind, self.switched_off, net) {
            (DueKind::Deadline(firing), true, _) => format!(
                "{} waits between tries for its transition to be switched on, and reached its \
                 net_time_deadline at {}",
                format_args!("{}{of}", firing_of(firing, &self.name)),
                crate::clock::written(at)
            ),
            (_, _, Some(net)) => crate::error::due_what_of(&self.name, net, at, kind),
            (_, _, None) => crate::error::due_what(&self.name, at, kind, true),
        };
        let held = self.held.as_ref();
        let held = held.map_or_else(String::new, |held| {
            format!(", its net held by {}", held.who())
        });
        format!("waits for the clock: {what}{held}")
    }
}
