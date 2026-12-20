//! The nets the core's text names by id, named as the wire names them: the
//! text of a failed firing, which the core writes with the names this
//! runner gives it
//! ([`Net::drain_events_naming`](petritype::Net::drain_events_naming)), and
//! a choice that could not be made; and the refusals of a change to a net a
//! firing holds and of a launch of nothing reserved, which the runner words
//! itself.

use std::collections::HashMap;

use petritype::{Event, Holder, Net, NetId, NetMention, NotReserved, SelectionFailed};

use crate::errors::WireNet;
use crate::protocol::ErrorCode;

use super::address::{Found, Level, descend, find, walk_all_held};
use super::placed::{self, Placed};
use super::{Inner, Loaded, RpcError};

/// How the firings of a transition that does not wait for its launch
/// launch, said after a refusal for naming one.
const AS_CHOSEN: &str = "its firings launch as they are chosen";

impl Loaded {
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
    /// names, when a firing holds that net, as
    /// [`Net::net_held_by`](petritype::Net::net_held_by) says (PROTOCOL.md
    /// §12.3): `held_by_firing`, naming each firing that holds it, in that
    /// order, by its id and its transition, and saying the change can be
    /// made once each has landed, or, for an abandoned function, returned.
    /// `None` when nothing holds it. The library has no call that reaches
    /// such a net, so the words are the runner's.
    pub(super) fn held_refusal(&self, act: &str, found: &Found) -> Option<RpcError> {
        let holders = self.net.net_held_by(found.nested_id);
        if holders.is_empty() {
            return None;
        }
        let net = WireNet::Inner {
            template: descend(&self.net, &found.levels)
                .and_then(Net::template)
                .map(str::to_owned),
            nested_id: found.nested_id,
        };
        let named: Vec<(String, bool)> = holders
            .iter()
            .map(|holder| self.holder_words(holder))
            .collect();
        let flying = named.iter().filter(|(_, flying)| *flying).count();
        let returning = named.len() - flying;
        let when = match (flying, returning) {
            (1, 0) => "that firing has landed",
            (_, 0) => "those firings have landed",
            (0, 1) => "that function has returned",
            (0, _) => "those functions have returned",
            _ => "each firing in flight has landed and each abandoned function has returned",
        };
        let verb = if named.len() == 1 { "holds" } else { "hold" };
        let holders: Vec<String> = named.into_iter().map(|(words, _)| words).collect();
        Some(RpcError::new(
            ErrorCode::HeldByFiring,
            format!(
                "{act} into {net} is refused: {} {verb} it; the change can be made once {when}",
                listed(&holders)
            ),
        ))
    }

    /// The refusal of `act`, a request that would change the net `found`
    /// names, when that net is a subnet a firing of the net around it holds
    /// at its ports, or a net inside such a subnet (PROTOCOL.md §12.3):
    /// `held_by_firing`, naming the subnet place, the transition whose
    /// firing holds it, reserved or in flight. `None` when no subnet on the
    /// way is so held.
    pub(super) fn port_held_refusal(&self, act: &str, found: &Found) -> Option<RpcError> {
        let net = WireNet::Inner {
            template: descend(&self.net, &found.levels)
                .and_then(Net::template)
                .map(str::to_owned),
            nested_id: found.nested_id,
        };
        found.levels.iter().enumerate().find_map(|(at, level)| {
            let Level::Subnet { place } = *level else {
                return None;
            };
            let around = descend(&self.net, &found.levels[..at])?;
            let inside = at + 1 < found.levels.len();
            around
                .subnet_held_by(place)
                .map(|transition| port_held(act, &net, around, place, transition, inside))
        })
    }

    /// The refusal of `act`, a write into the net `levels` leads to that
    /// the core refused as
    /// [`NetError::SubnetHeld`](petritype::NetError::SubnetHeld): a write at
    /// a port of the subnet of the place `held` names, held still by the
    /// transition it names, its firing reserved or not (PROTOCOL.md §12.3),
    /// `held_by_firing`.
    pub(super) fn port_write_refusal(
        &self,
        act: &str,
        levels: &[Level],
        held: (&str, &str, bool),
    ) -> RpcError {
        let net = match descend(&self.net, levels) {
            Some(at) if !levels.is_empty() => WireNet::Inner {
                template: at.template().map(str::to_owned),
                nested_id: at.id(),
            },
            _ => WireNet::Loaded(self.name),
        };
        port_held_words(act, &net, held, false)
    }

    /// One firing that holds a net, as a refusal names it, and whether it is
    /// reserved or in flight, or else its function, abandoned, has not
    /// returned:
    /// `firing 3 of "Drive"`, `the abandoned function of firing 3 of
    /// "Drive"`, and either followed by its net when it is not the loaded
    /// net.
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
            None => return failed.to_string(),
        };
        failed.message_naming(&net)
    }
}

/// The net `mention` is of, as the wire names it: the loaded net, `loaded`
/// by its id and its name; an inner net the runner keeps a record of in
/// `inner`, one the firing that failed held or took; or else a net that is
/// not loaded, built by a template when the core's name for it is not its
/// id's.
fn wire_of(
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

/// `items` as a list in a sentence: `a`, `a and b`, `a, b and c`.
fn listed(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// `held_by_firing` for `act` into `net`, a subnet of the place `place` of
/// `around`, or a net `inside` it, held still by `transition` of `around`,
/// which has an arc on one of the subnet's ports.
fn port_held(
    act: &str,
    net: &WireNet,
    around: &Net,
    place: petritype::PlaceId,
    transition: petritype::TransitionId,
    inside: bool,
) -> RpcError {
    let place = around
        .places()
        .find(|(id, _)| *id == place)
        .map_or_else(|| place.to_string(), |(_, info)| info.name.to_owned());
    let name = around
        .transitions()
        .find(|(id, _)| *id == transition)
        .map_or_else(|| transition.to_string(), |(_, info)| info.name.to_owned());
    port_held_words(
        act,
        net,
        (&place, &name, !around.is_in_flight(transition)),
        inside,
    )
}

/// The words of [`port_held`]: `act` into `net` refused, the subnet of
/// `place`, or the net it is `inside`, held still by the transition `name`.
fn port_held_words(
    act: &str,
    net: &WireNet,
    (place, name, reserved): (&str, &str, bool),
    inside: bool,
) -> RpcError {
    let state = if reserved {
        "has a firing reserved"
    } else {
        "is in flight"
    };
    let inside = if inside { ", which it is inside," } else { "" };
    RpcError::new(
        ErrorCode::HeldByFiring,
        format!(
            "{act} into {net} is refused: the subnet of place {place:?}{inside} is held still \
             while {name:?}, which has an arc on one of its ports, {state}; the change can be \
             made once that firing has ended"
        ),
    )
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use petritype::{Net, NetBuilder, ReadArc};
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
}
