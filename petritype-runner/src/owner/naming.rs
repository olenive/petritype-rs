//! The nets the core's text names by id, named as the wire names them: the
//! text of a failed firing, which the core writes with the names this
//! runner gives it
//! ([`Net::drain_events_naming`](petritype::Net::drain_events_naming)), a
//! choice that could not be made, and the core's refusals that name the
//! nets of a way down or a net around; and the refusals of a change to a
//! net a firing holds and of a launch of nothing reserved, which the runner
//! words itself.

use std::collections::HashMap;

use petritype::{
    DueFirst, Event, Holder, Net, NetError, NetId, NetMention, NotEnabledReason, NotReserved,
    PathStep, PlaceId, SelectionFailed, told_together,
};

use crate::errors::{CoreError, Named, WireNet, code_of, renamed};
use crate::protocol::{ErrorCode, OtherReason};

use super::address::{Found, Level, along, along_path, descend, find, find_live, walk_all_held};
use super::placed::{self, Placed};
use super::{Inner, Loaded, RpcError};

/// How the firings of a transition that does not wait for its launch
/// launch, said after a refusal for naming one.
const AS_CHOSEN: &str = "its firings launch as they are chosen";

impl Loaded {
    /// The words of `error`, a refusal of the core's that a request to the
    /// net `levels` lead to met: the core's, with each net inside that they
    /// name by the core's name for it, `net "NetId(9)"` or `net "Cabin"`,
    /// named as the wire names it (PROTOCOL.md §3), the loaded net by the
    /// name `load` gave it ([`said_nets`]), and each thing due, where
    /// several are told, in words of its own ([`due_said`](Loaded::due_said)).
    pub(super) fn said(&self, levels: &[Level], error: &NetError) -> String {
        if let NetError::DueFirst(first) = error {
            let others = first.also.iter().map(|due| ((), self.due_said(due, true)));
            let told = std::iter::once(((), self.due_said(first, false))).chain(others);
            return told_together(told.collect());
        }
        let words = error.message_naming(None, None);
        let Some(asked) = descend(&self.net, levels) else {
            return words;
        };
        let loaded = (self.net.id(), self.name);
        let nets: Vec<(&str, Named)> = said_nets(&self.net, asked, error)
            .into_iter()
            .map(|(lead, net)| (lead, Named::in_tree(net, loaded)))
            .collect();
        renamed(&words, &nets)
    }

    /// One thing due, as it leads a refusal or as it `follows` another, the
    /// net it is in named as the wire names it: the loaded net, which the
    /// core's words leave out, said to be its transition's, and one inside,
    /// which a firing may hold, with the way there from the loaded net.
    fn due_said(&self, due: &DueFirst, follows: bool) -> String {
        let words = due.words_alone(follows);
        if due.net == self.net.id() {
            let of = format!("transition {:?}", self.names.transition(due.transition));
            return words.replacen(&of, &format!("{of} of {}", WireNet::Loaded(self.name)), 1);
        }
        let Some(found) = find_live(&self.net, due.net) else {
            return words;
        };
        let nets: Vec<(&str, Named)> = named_on_a_way(&along_path(&self.net, &found.path))
            .into_iter()
            .map(|(lead, net)| (lead, Named::in_tree(net, (self.net.id(), self.name))))
            .collect();
        renamed(&words, &nets)
    }

    /// `text`, words of the program's, a panic's or an error's that is text
    /// alone, as the wire tells them: each net it names by the core's id as
    /// the wire names it, and no other id it spells as the core's messages do
    /// ([`petritype::for_a_reader`]).
    pub(super) fn read_out(&self, text: &str) -> String {
        petritype::for_a_reader(text, &mut |mention| {
            wire_of(mention, (self.net.id(), self.name), &self.inner).to_string()
        })
    }

    /// The answer to a request to the net `levels` lead to that the core
    /// refused with `error`: its code, and its words as
    /// [`said`](Loaded::said) gives them. Its `data.also` holds everything
    /// due but the first that an advance would pass (PROTOCOL.md §3).
    pub(super) fn refused(&self, levels: &[Level], error: &NetError) -> RpcError {
        let also: Vec<OtherReason> = match error {
            NetError::DueFirst(first) => &first.also[..],
            _ => &[],
        }
        .iter()
        .map(|due| OtherReason {
            code: ErrorCode::DueFirst,
            message: self.due_said(due, true),
        })
        .collect();
        RpcError {
            data: super::refused::others(also),
            ..RpcError::new(code_of(CoreError::Net(error)), self.said(levels, error))
        }
    }

    /// Every event the loaded net has logged, drained, the text of each
    /// failure in this runner's words: each net it names as the wire names
    /// it, and each place and transition by its name alone. Read before the
    /// records of the nets it names are pruned. With them, the tokens they
    /// name as each event found them ([`Placed`]).
    pub(super) fn drain_named(&mut self) -> (Vec<Event>, Placed) {
        let (loaded, name, inner) = (self.net.id(), self.name, &self.inner);
        let events = self.net.drain_events_naming(|mention| {
            let (first, again) = wire_of(mention, (loaded, name), inner).phrases();
            if mention.again { again } else { first }
        });
        (events, placed::drain(&self.placed))
    }

    /// For an inner net the runner keeps a record of, or finds in the
    /// marking, the template that built it as far as it is known; `None`
    /// for a net it knows nothing of.
    fn template_of(&self, id: NetId) -> Option<Option<String>> {
        if let Some(Some(template)) = self.inner.get(&id).map(|inner| &inner.template) {
            return Some(Some(template.clone()));
        }
        find(&self.net, |net| net.id() == id)
            .map(|(_, net)| net.template().map(str::to_owned))
            .or_else(|| self.inner.contains_key(&id).then_some(None))
    }

    /// The refusal of `act`, a request that would change the net `found`
    /// names, while firings hold that net (PROTOCOL.md §12.3):
    /// `held_by_firing`, naming each by its id and its transition, first
    /// those that hold it by a token that carries it, as
    /// [`Net::net_held_by`](petritype::Net::net_held_by) lists them, then
    /// those that hold still, at a port, a subnet that it is or is inside
    /// ([`held_at_ports`](Loaded::held_at_ports)); and saying the change can
    /// be made once each has ended, or, for an abandoned function, returned.
    /// `None` when nothing holds it. The library has no call that reaches
    /// such a net, so the words are the runner's.
    pub(super) fn held_refusal(&self, act: &str, found: &Found) -> Option<RpcError> {
        let holders = self.net.net_held_by(found.nested_id);
        let at_ports = self.held_at_ports(found, None);
        if holders.is_empty() && at_ports.is_empty() {
            return None;
        }
        Some(RpcError::new(
            ErrorCode::HeldByFiring,
            self.held_words(act, found, (&holders, &at_ports)),
        ))
    }

    /// The words of [`held_refusal`](Loaded::held_refusal) for `holders`,
    /// firings that hold the net by its token, and `at_ports`, those that
    /// hold it at a port, at least one in all.
    pub(super) fn held_words(
        &self,
        act: &str,
        found: &Found,
        (holders, at_ports): (&[Holder], &[HeldAtPort]),
    ) -> String {
        let net = self.wire_inner(found);
        let named: Vec<(String, bool)> = holders
            .iter()
            .map(|holder| self.holder_words(holder))
            .collect();
        // A firing between tries and the abandoned function of its last try both
        // hold it.
        let with_function: Vec<bool> = holders
            .iter()
            .map(|holder| {
                let of = self.in_the_tree(holder.net);
                of.is_some_and(|net| {
                    net.holds_net_with_its_function(holder.firing, found.nested_id)
                })
            })
            .collect();
        let beside = with_function.iter().filter(|with| **with).count();
        let flying = named.iter().filter(|(_, flying)| *flying).count();
        let returning = named.len() - flying + beside;
        // One between tries may end by failing for good or by a cancel.
        let between = (holders.iter().zip(&named))
            .any(|(holder, (_, flying))| holder.between_tries && *flying);
        let when = match (at_ports.len(), flying, returning) {
            (0, 1, 1) if named.len() == 1 => "the function has returned and that firing has ended",
            (0, 1, 0) if between => "that firing has ended",
            (0, 1, 0) => "that firing has landed",
            (0, _, 0) if between => "those firings have ended",
            (0, _, 0) => "those firings have landed",
            (0, 0, 1) => "that function has returned",
            (0, 0, _) => "those functions have returned",
            (0, _, _) if between => {
                "each firing that holds it has ended and each abandoned function has returned"
            }
            (0, _, _) => {
                "each firing in flight has landed and each abandoned function has returned"
            }
            (1, 0, 0) => "that firing has ended",
            (_, 0, 0) => "those firings have ended",
            (_, _, 0) => "each firing that holds it has ended",
            _ => "each firing that holds it has ended and each abandoned function has returned",
        };
        let names: Vec<String> = named
            .into_iter()
            .zip(&with_function)
            .map(|((words, _), with)| match with {
                true => format!("{words} and its abandoned function"),
                false => words,
            })
            .collect();
        let verb = if names.len() + beside == 1 {
            "holds"
        } else {
            "hold"
        };
        let until = match names.len() {
            1 if beside == 1 => {
                ", the function until it returns, and the firing until it lands, fails for good \
                 or is cancelled"
            }
            1 if between => ", until it lands, fails for good or is cancelled",
            _ => "",
        };
        let by_token = (!names.is_empty()).then(|| format!("{} {verb} it{until}", listed(&names)));
        let reasons = by_token
            .into_iter()
            .chain(at_ports.iter().map(HeldAtPort::words));
        // Each a kind of its own, so that every one is said.
        let told = told_together(reasons.enumerate().collect());
        format!("{act} into {net} is refused: {told}; the change can be made once {when}")
    }

    /// Each firing that holds still, at a port, a subnet that the net
    /// `found` names is or is inside, or the subnet of `subnet`, a place of
    /// that net, in the order holders are listed
    /// ([`Net::holding_subnets`](petritype::Net::holding_subnets)).
    pub(super) fn held_at_ports(&self, found: &Found, subnet: Option<PlaceId>) -> Vec<HeldAtPort> {
        let levels = &found.levels;
        let around = levels.iter().enumerate().filter_map(|(at, level)| {
            let Level::Subnet { place } = *level else {
                return None;
            };
            let net = descend(&self.net, &levels[..at])?;
            Some(((net, place), at + 1 < levels.len()))
        });
        let own = subnet.and_then(|place| Some(((descend(&self.net, levels)?, place), false)));
        let (at, inside): (Vec<_>, Vec<_>) = around.chain(own).unzip();
        // What an abandoned function keeps of a subnet around is listed among those that
        // hold the net itself ([`Net::net_held_by`]).
        let of_own = usize::from(subnet.is_some());
        let around = at.len() - of_own;
        let kept_around = |which: usize, held: &NetError| {
            let kept = matches!(
                held,
                NetError::SubnetHeld {
                    kept: Some(petritype::KeptBy::Function(_)),
                    ..
                }
            );
            kept && which < around
        };
        Net::holding_subnets(&at)
            .into_iter()
            .filter(|(which, held)| !kept_around(*which, held))
            .map(|(which, held)| HeldAtPort {
                held,
                inside: inside[which],
            })
            .collect()
    }

    /// The refusal of `act`, a write into the net `levels` leads to that
    /// the core refused as
    /// `held`, a [`NetError::SubnetHeld`]: a write at a port of a subnet that
    /// a firing holds still (PROTOCOL.md §12.3), `held_by_firing`.
    pub(super) fn port_write_refusal(
        &self,
        act: &str,
        levels: &[Level],
        held: &NetError,
    ) -> RpcError {
        let net = match descend(&self.net, levels) {
            Some(at) if !levels.is_empty() => WireNet::Inner {
                template: at.template().map(str::to_owned),
                nested_id: at.id(),
            },
            _ => WireNet::Loaded(self.name),
        };
        port_held(act, &net, held, false)
    }

    /// One firing that holds a net, as a refusal names it, and whether it is
    /// reserved, in flight or between tries, or else its function, abandoned, has not
    /// returned:
    /// `firing 3 of "Drive"`, `the abandoned function of firing 3 of
    /// "Drive"`, and either followed by its net when it is not the loaded
    /// net, and by `between tries` where the firing is.
    fn holder_words(&self, holder: &Holder) -> (String, bool) {
        let loaded = holder.net == self.net.id();
        let net = if loaded {
            Some(&self.net)
        } else {
            walk_all_held(&self.net, &mut |_, _, _, net| {
                (net.id() == holder.net).then_some(net)
            })
        };
        let flying = net.is_none_or(|net| {
            net.firings_in_flight()
                .iter()
                .any(|each| each.firing == holder.firing)
                || net
                    .firings_reserved()
                    .iter()
                    .any(|each| each.firing == holder.firing)
                || net
                    .firings_between_tries()
                    .iter()
                    .any(|each| each.firing == holder.firing)
        });
        let transition = if loaded {
            self.names.transition(holder.transition)
        } else {
            self.inner
                .get(&holder.net)
                .map(|record| record.names.transition(holder.transition))
                .or_else(|| {
                    net?.transitions()
                        .nth(holder.transition.index() as usize)
                        .map(|(_, info)| info.name.to_owned())
                })
                .unwrap_or_else(|| holder.transition.to_string())
        };
        let firing = format!("firing {} of {transition:?}", holder.firing.get());
        let mut words = if flying {
            firing
        } else {
            format!("the abandoned function of {firing}")
        };
        if !loaded {
            let template = net
                .and_then(Net::template)
                .map(str::to_owned)
                .or_else(|| self.inner.get(&holder.net)?.template.clone());
            let inner = WireNet::Inner {
                template,
                nested_id: holder.net,
            };
            words = format!("{words} in {inner}");
        }
        if flying && holder.between_tries {
            words.push_str(", between tries,");
        }
        (words, flying)
    }

    /// The text of a launch or a cancel refused for naming nothing reserved
    /// ([`NotReserved`]), its net named as the wire names it: the loaded
    /// net by its name, a net inside by its template and nested id, and
    /// what a launch launches or a cancel cancels.
    pub(super) fn not_reserved_text(&self, refused: &NotReserved) -> String {
        let net = if refused.net == self.net.id() {
            WireNet::Loaded(self.name)
        } else {
            WireNet::Inner {
                template: self.template_of(refused.net).flatten(),
                nested_id: refused.net,
            }
        };
        let acts_on = refused.acts_on();
        match (&refused.transition, refused.firing) {
            (Some((_, name)), _) if !refused.waits_for_launch => {
                format!("transition {name:?} of {net} does not wait for its launch; {AS_CHOSEN}")
            }
            (Some((_, name)), _) => {
                format!("transition {name:?} of {net} has no firing reserved; {acts_on}")
            }
            (None, Some(firing)) => match refused.next_try_at {
                Some(at) => format!(
                    "firing {firing} of {net} is between tries, its next try due at {}; it \
                     launches then, not on request",
                    crate::time::iso8601(at)
                ),
                None => format!("firing {firing} of {net} is not reserved; {acts_on}"),
            },
            (None, None) => format!("nothing is reserved in {net}; {acts_on}"),
        }
    }

    /// The text of a choice that could not be made, each transition named
    /// by its name alone and, made in an inner net, that net as the wire
    /// does ([`petritype::SelectionFailed::message_naming`]).
    pub(super) fn selection_text(&self, failed: &SelectionFailed) -> String {
        let net = match failed.nested_id() {
            Some(id) => match self.template_of(id) {
                Some(template) => WireNet::Inner {
                    template,
                    nested_id: id,
                },
                None => WireNet::NotLoaded { template: None },
            }
            .to_string(),
            // The loaded net's own choice names no net.
            None if failed.path.is_empty() => String::new(),
            None => return NetError::SelectionFailed(failed.clone()).message_naming(None, None),
        };
        self.read_out(&failed.message_naming(&net))
    }
}

/// The net `mention` is of, as the wire names it: the loaded net, `loaded`
/// by its id and its name; an inner net the runner keeps a record of in
/// `inner`, one the firing that failed held or took; or else a net that is
/// not loaded, built by a template when the core's name for it is not its
/// id's.
pub(super) fn wire_of(
    mention: NetMention<'_>,
    loaded: (NetId, &'static str),
    inner: &HashMap<NetId, Inner>,
) -> WireNet {
    let Some(id) = mention.id else {
        return match mention.name {
            Some(core) => WireNet::not_loaded(core, None),
            None => WireNet::NotLoaded { template: None },
        };
    };
    if id == loaded.0 {
        return WireNet::Loaded(loaded.1);
    }
    let own = format!("{id:?}");
    let core = mention.name.unwrap_or(&own);
    match inner.get(&id) {
        Some(record) => WireNet::Inner {
            template: record
                .template
                .clone()
                .or_else(|| (core != own).then(|| core.to_owned())),
            nested_id: id,
        },
        None => WireNet::not_loaded(core, Some(id)),
    }
}

/// The reason that `reason` says first: that of a key of the library's follows another
/// one.
fn said_first(reason: &NotEnabledReason) -> &NotEnabledReason {
    match reason {
        NotEnabledReason::FailureInside { reason, .. }
        | NotEnabledReason::NoCompletionCriteria { reason, .. } => said_first(reason),
        reason => reason,
    }
}

/// The nets the words of `error`, a refusal of the core's to a request made
/// of `asked`, a net of the tree `outer` heads, name by the core's name for
/// each, in the order they name them, each with the words just before it:
/// those of a way down from `asked` ([`way_nets`]), to the firing that holds
/// or reads a token, to a firing reserved or in flight, to a transition that
/// found no thread or executor, or to each abandoned function the refusal
/// names; those of the way down from `outer` to a transition due; the
/// net around `asked` whose transition holds it still; and the carried net
/// with too little room for a reach, or with the work inside a token that is
/// waited for. None for a refusal whose words name no net.
pub(super) fn said_nets<'a>(
    outer: &'a Net,
    asked: &'a Net,
    error: &NetError,
) -> Vec<(&'static str, &'a Net)> {
    match error {
        NetError::CarrierBusy { path, .. }
        | NetError::TokensBeingRead { path, .. }
        | NetError::InFlight { path, .. } => way_nets(asked, path),
        // A function in a net around, whose way is empty, names no net.
        NetError::FunctionStillRunning(refused) => std::iter::once(refused)
            .chain(&refused.also)
            .flat_map(|each| way_nets(asked, &each.path))
            .collect(),
        // A carried net with too little room for a reach, by its id.
        NetError::NotEnabled { reason, .. } => match said_first(reason) {
            NotEnabledReason::NoRoomInCarriedNet { net, .. } => {
                find(asked, |inner| inner.id() == *net)
                    .map(|(_, inner)| vec![("of ", inner)])
                    .unwrap_or_default()
            }
            NotEnabledReason::WorkInside { work, .. } => super::waiting::work_nets(asked, work),
            _ => Vec::new(),
        },
        NetError::BeingRead { path, .. } => way_nets(asked, path),
        NetError::SubnetInUse(waits) => {
            way_nets(asked, waits.holder.path.as_deref().unwrap_or_default())
        }
        NetError::ThreadUnavailable(refused) => way_nets(asked, &refused.path),
        NetError::NoSpawner(refused) => way_nets(asked, &refused.path),
        NetError::WaitWouldBlock(refused) => way_nets(asked, &refused.path),
        NetError::NetHeld(held) => {
            let around = if held.net == outer.id() {
                Some(outer)
            } else {
                find(outer, |net| net.id() == held.net).map(|(_, net)| net)
            };
            around.map(|net| vec![("of ", net)]).unwrap_or_default()
        }
        _ => Vec::new(),
    }
}

/// The nets the core's words for a way down `path` from `asked` name, as
/// they name them: the net it leads to, ` in net "Worker"`, and, for a way
/// of more than one step, the net its first step leads to, `, a net inside
/// net "Middle"`. None for an empty way, and for one that leads to no net.
fn way_nets<'a>(asked: &'a Net, path: &[PathStep]) -> Vec<(&'static str, &'a Net)> {
    let nets = along(asked, path);
    if nets.len() != path.len() {
        return Vec::new();
    }
    named_on_a_way(&nets)
}

/// The nets the core's words for a way that leads through `nets` name.
fn named_on_a_way<'a>(nets: &[&'a Net]) -> Vec<(&'static str, &'a Net)> {
    match nets {
        [] => Vec::new(),
        [only] => vec![("in ", *only)],
        [first, .., last] => vec![("in ", *last), ("inside ", *first)],
    }
}

/// `items` as a list in a sentence: `a`, `a and b`, `a, b and c`.
fn listed(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// A firing that holds a subnet still at a port: `held` the core's refusal, a
/// [`NetError::SubnetHeld`], and whether the net asked about is `inside` that
/// subnet and not the subnet itself.
pub(super) struct HeldAtPort {
    pub(super) held: NetError,
    pub(super) inside: bool,
}

impl HeldAtPort {
    /// The reason it gives, naming the subnet place and the firing.
    pub(super) fn words(&self) -> String {
        super::refused::held_subnet(&self.held, self.inside)
    }
}

/// `held_by_firing` for `act` into `net`, a subnet that a firing of the net
/// around holds still, or a net `inside` it, `held` the core's refusal, a
/// [`NetError::SubnetHeld`], which says of which place it is, whose firing
/// holds it and what that firing is.
pub(super) fn port_held(act: &str, net: &WireNet, held: &NetError, inside: bool) -> RpcError {
    // What an abandoned function keeps says itself when the change can be made.
    if let Some(words) = held.kept_subnet_words() {
        return RpcError::new(
            ErrorCode::HeldByFiring,
            format!("{act} into {net} is refused: {words}"),
        );
    }
    RpcError::new(
        ErrorCode::HeldByFiring,
        format!(
            "{act} into {net} is refused: {}; the change can be made once that firing has ended",
            super::refused::held_subnet(held, inside)
        ),
    )
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use petritype::{Lent, Net, NetBuilder, ReadArc, TakeArc};
    use serde_json::{Value, json};

    use crate::protocol::Request;
    use crate::registry::{LoadError, NetEntry, Params};

    use super::super::{Input, Outgoing, Owner};

    /// How long the test waits for a transition function before it gives
    /// up.
    const PATIENCE: Duration = Duration::from_secs(20);

    /// `Tower` holds a bare net with the port `In`; `Watch` reads it, its
    /// transition function telling `started` it has started, then waiting
    /// until `go` hears.
    fn tower(
        started: &mpsc::Sender<()>,
        go: &Arc<Mutex<mpsc::Receiver<()>>>,
    ) -> Result<Net, LoadError> {
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("In");
        b.serializable(inbox);
        b.port(inbox);
        let bay = b.build()?;
        let mut b = NetBuilder::new();
        let tower = b.place_nested::<Net>("Tower");
        b.seed(tower, [bay]);
        let go = Arc::clone(go);
        let started = started.clone();
        b.transition(
            "Watch",
            (ReadArc::new(tower).named("bay"),),
            (),
            move |_: &Net| {
                let _ = started.send(());
                let _ = go.lock().unwrap().recv_timeout(PATIENCE);
            },
        );
        b.exposed();
        Ok(b.build()?)
    }

    fn ask(owner: &mut Owner, id: &str, method: &str, params: Value) -> Value {
        let request = Request {
            id: id.to_owned(),
            method: method.to_owned(),
            params,
        };
        let lines: Vec<Value> = owner
            .handle(Input::Request(request))
            .into_iter()
            .filter_map(|out| match out {
                Outgoing::Line(line) => Some(serde_json::from_str(&line).unwrap()),
                Outgoing::Exit => None,
            })
            .collect();
        lines.last().expect("an answer").clone()
    }

    /// A function the engine abandoned keeps the token its firing read, and
    /// with it the net the token carries: a change into that net is refused
    /// naming the function, to be made once it has returned, and is made
    /// once it has.
    #[test]
    fn a_net_an_abandoned_function_holds_is_refused_until_it_returns() {
        let (go, heard) = mpsc::channel::<()>();
        let heard = Arc::new(Mutex::new(heard));
        let (started, starts) = mpsc::channel::<()>();
        let entry = NetEntry::new("tower", move |_: &Params| tower(&started, &heard));
        let mut owner = Owner::new(vec![entry], Default::default(), Duration::from_secs(30));
        let (returned, wake) = mpsc::channel::<()>();
        owner.wake_on_return(move || {
            let _ = returned.send(());
        });
        ask(
            &mut owner,
            "1",
            "load",
            json!({"net": "tower", "threads": 2}),
        );
        let state = ask(&mut owner, "2", "get_state", json!({}));
        let bay =
            state["result"]["marking"]["places"]["Tower"]["tokens"][0]["nets"][0]["nested_id"]
                .as_str()
                .expect("a nested id")
                .to_owned();
        ask(&mut owner, "3", "fire", json!({"transition": "Watch"}));
        // Cancelled once its transition function has started, so that its
        // function runs on, abandoned.
        starts.recv_timeout(PATIENCE).expect("the function starts");
        let loaded = owner.loaded.as_mut().expect("loaded");
        loaded.net.cancel_in_flight();
        assert_eq!(loaded.net.abandoned().len(), 1, "its function runs on");

        let inject = json!({"place": "In", "token": 4, "nested_id": bay});
        assert_eq!(
            ask(&mut owner, "4", "inject", inject.clone())["error"],
            json!({"code": "held_by_firing", "message": format!(
                "an inject into the net with nested_id {bay} is refused: the abandoned function \
                 of firing 1 of \"Watch\" holds it; the change can be made once that function \
                 has returned"
            )})
        );

        go.send(()).unwrap();
        wake.recv_timeout(PATIENCE).expect("the function returns");
        owner.handle(Input::Returned);
        assert_eq!(
            ask(&mut owner, "5", "inject", inject)["result"]["status"],
            "injected"
        );
    }

    /// `Tower` holds a net with the subnet `Bay`, whose port `In` its `Peek`
    /// reads, waiting for its launch; `Watch` reads the net the token
    /// carries, its transition function telling `started` it has started,
    /// then waiting until `go` hears.
    fn harbour(
        started: &mpsc::Sender<()>,
        go: &Arc<Mutex<mpsc::Receiver<()>>>,
    ) -> Result<Net, LoadError> {
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("In");
        b.port(inbox);
        b.seed(inbox, [1]);
        let bay = b.build()?;
        let mut b = NetBuilder::new();
        let bay = b.subnet_place("Bay", bay);
        let inbox = b.port_of::<u32>(bay, "In");
        b.transition("Peek", (ReadArc::new(inbox).named("n"),), (), |_: &u32| ())
            .waits_for_launch();
        let harbour = b.build()?;
        let mut b = NetBuilder::new();
        let tower = b.place_nested::<Net>("Tower");
        b.seed(tower, [harbour]);
        let (go, started) = (Arc::clone(go), started.clone());
        b.transition(
            "Watch",
            (ReadArc::new(tower).named("net"),),
            (),
            move |_: &Net| {
                let _ = started.send(());
                let _ = go.lock().unwrap().recv_timeout(PATIENCE);
            },
        );
        let mut net = b.build()?;
        // So that the first turn is the harbour's.
        net.had_its_turn();
        Ok(net)
    }

    /// A subnet held at its port, in a net that an abandoned function keeps:
    /// a launch there names the function first, then the firing at the port,
    /// and says that the one must return and the other end.
    #[test]
    fn a_subnet_held_at_a_port_in_a_net_an_abandoned_function_keeps_names_both() {
        let (go, heard) = mpsc::channel::<()>();
        let heard = Arc::new(Mutex::new(heard));
        let (started, starts) = mpsc::channel::<()>();
        let entry = NetEntry::new("harbour", move |_: &Params| harbour(&started, &heard));
        let mut owner = Owner::new(vec![entry], Default::default(), Duration::from_secs(30));
        let load = json!({"net": "harbour", "threads": 2});
        ask(&mut owner, "1", "load", load);
        // The deep step reserves `Peek`, in the net inside.
        ask(&mut owner, "2", "fire", json!({}));
        let harbour = nested_id(&ask(&mut owner, "3", "get_state", json!({})), "Tower");
        let state = ask(&mut owner, "4", "get_state", json!({"nested_id": harbour}));
        let bay = &state["result"]["marking"]["places"]["Bay"]["subnet"]["nested_id"];
        let bay = bay.as_str().expect("a nested id").to_owned();
        ask(&mut owner, "5", "fire", json!({"transition": "Watch"}));
        starts.recv_timeout(PATIENCE).expect("the function starts");
        let loaded = owner.loaded.as_mut().expect("loaded");
        loaded.net.cancel_in_flight();
        assert_eq!(loaded.net.abandoned().len(), 1, "its function runs on");

        let launch = json!({"transition": "Any", "nested_id": bay});
        assert_eq!(
            ask(&mut owner, "6", "launch", launch)["error"],
            json!({"code": "held_by_firing", "message": format!(
                "a launch into the net with nested_id {bay} is refused: the abandoned function \
                 of firing 1 of \"Watch\" holds it; also, the subnet of place \"Bay\" is held \
                 still while firing 1 of transition \"Peek\", which has an arc on one of its \
                 ports, is reserved; the change can be made once each firing that holds it has \
                 ended and each abandoned function has returned"
            )})
        );
        go.send(()).unwrap();
    }

    /// `Tower` holds a keeper's net, whose `Rooms` holds a net whose `Watch`
    /// takes the token of `Lamp`, its transition function telling `started`
    /// it has started, then waiting until `go` hears.
    fn lighthouse(
        started: &mpsc::Sender<()>,
        go: &Arc<Mutex<mpsc::Receiver<()>>>,
    ) -> Result<Net, LoadError> {
        let mut b = NetBuilder::new();
        let lamp = b.place::<u32>("Lamp");
        b.seed(lamp, [1]);
        let go = Arc::clone(go);
        let started = started.clone();
        b.transition(
            "Watch",
            (TakeArc::new(lamp).named("lamp"),),
            (),
            move |_: Lent<u32>| {
                let _ = started.send(());
                let _ = go.lock().unwrap().recv_timeout(PATIENCE);
            },
        );
        let room = b.build()?;
        let mut b = NetBuilder::new();
        let rooms = b.place_nested::<Net>("Rooms");
        b.seed(rooms, [room]);
        let keeper = b.build()?;
        let mut b = NetBuilder::new();
        let tower = b.place_nested::<Net>("Tower");
        b.seed(tower, [keeper]);
        Ok(b.build()?)
    }

    /// The nested id of the net of the first token of `place` in the state
    /// an answer gives.
    fn nested_id(answer: &Value, place: &str) -> String {
        answer["result"]["marking"]["places"][place]["tokens"][0]["nets"][0]["nested_id"]
            .as_str()
            .expect("a nested id")
            .to_owned()
    }

    /// A run refused for a function abandoned in a net inside names that
    /// net, and the net its way down enters first, by nested id, as a
    /// request addresses them.
    #[test]
    fn a_run_refused_for_a_function_abandoned_inside_names_its_nets() {
        let (go, heard) = mpsc::channel::<()>();
        let heard = Arc::new(Mutex::new(heard));
        let (started, starts) = mpsc::channel::<()>();
        let entry = NetEntry::new("lighthouse", move |_: &Params| lighthouse(&started, &heard));
        let mut owner = Owner::new(vec![entry], Default::default(), Duration::from_secs(30));
        let (returned, wake) = mpsc::channel::<()>();
        owner.wake_on_return(move || {
            let _ = returned.send(());
        });
        ask(
            &mut owner,
            "1",
            "load",
            json!({"net": "lighthouse", "threads": 2}),
        );
        let keeper = nested_id(&ask(&mut owner, "2", "get_state", json!({})), "Tower");
        let room = nested_id(
            &ask(&mut owner, "3", "get_state", json!({"nested_id": keeper})),
            "Rooms",
        );
        // Launched by the program inside, then cancelled once its function
        // has started, so that the function runs on, abandoned.
        let loaded = owner.loaded.as_mut().expect("loaded");
        let tower = loaded.net.place_named("Tower").expect("Tower");
        let (token, _) = loaded.net.tokens(tower).next().expect("a keeper");
        loaded
            .net
            .nested_scope(tower, token, |nets| {
                let keeper = &mut *nets[0].1;
                let rooms = keeper.place_named("Rooms").expect("Rooms");
                let (token, _) = keeper.tokens(rooms).next().expect("a room");
                keeper
                    .nested_scope(rooms, token, |nets| {
                        let room = &mut *nets[0].1;
                        let watch = room.transition_named("Watch").expect("Watch");
                        room.fire(watch).expect("Watch fires").expect("named");
                        starts.recv_timeout(PATIENCE).expect("the function starts");
                        room.cancel_in_flight();
                    })
                    .expect("the room's net");
            })
            .expect("the keeper's net");
        assert!(loaded.net.function_ending_runs().is_some(), "abandoned");

        assert_eq!(
            ask(&mut owner, "4", "start", json!({}))["error"],
            json!({"code": "function_still_running", "message": format!(
                "the function of firing 1 of transition \"Watch\" \
                 in the net with nested_id {room}, a net inside the net with nested_id {keeper}, \
                 which token 0 at place \"Tower\" carries, has not returned, and neither its net, the nets around it nor the nets inside them launch anything until it returns: it was abandoned \
                 when its firing was cancelled"
            )})
        );

        go.send(()).unwrap();
        wake.recv_timeout(PATIENCE).expect("the function returns");
        owner.handle(Input::Returned);
    }
}
