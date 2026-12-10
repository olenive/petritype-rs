//! The nets the core's text names by id, named as the wire names them: the
//! text of a failed firing, which the core writes with the names this
//! runner gives it
//! ([`Net::drain_events_naming`](petritype::Net::drain_events_naming)), and
//! a choice that could not be made; and the refusal of a change to a net a
//! firing holds, which the runner words itself.

use std::collections::HashMap;

use petritype::{Event, Holder, Net, NetId, NetMention, SelectionFailed};

use crate::errors::WireNet;
use crate::protocol::ErrorCode;

use super::address::{Found, descend, find, walk_all_held};
use super::{Inner, Loaded, RpcError};

impl Loaded {
    /// Every event the loaded net has logged, drained, the text of each
    /// failure in this runner's words: each net it names as the wire names
    /// it, and each place and transition by its name alone. Read before the
    /// records of the nets it names are pruned.
    pub(super) fn drain_named(&mut self) -> Vec<Event> {
        let (loaded, name, inner) = (self.net.id(), self.name, &self.inner);
        self.net.drain_events_naming(|mention| {
            let (first, again) = wire_of(mention, (loaded, name), inner).phrases();
            if mention.again { again } else { first }
        })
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

    /// One firing that holds a net, as a refusal names it, and whether it is
    /// in flight, or else its function, abandoned, still runs: `firing 3 of
    /// "Drive"`, `the abandoned function of firing 3 of "Drive"`, and either
    /// followed by its net when it is not the loaded net.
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

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use petritype::{Net, NetBuilder, ReadArc, SystemTime};
    use serde_json::{Value, json};

    use crate::protocol::Request;
    use crate::registry::{LoadError, NetEntry, Params};

    use super::super::{Input, Outgoing, Owner};

    /// How long the test waits for a body before it gives up.
    const PATIENCE: Duration = Duration::from_secs(20);

    /// `Tower` holds a bare net with the port `In`; `Watch` reads it, its
    /// body waiting until `go` hears.
    fn tower(go: &Arc<Mutex<mpsc::Receiver<()>>>) -> Result<Net, LoadError> {
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("In");
        b.serializable(inbox);
        b.port(inbox);
        let bay = b.build()?;
        let mut b = NetBuilder::new();
        let tower = b.place_nested::<Net>("Tower");
        b.seed(tower, [bay]);
        let go = Arc::clone(go);
        b.transition(
            "Watch",
            (ReadArc::new(tower).named("bay"),),
            (),
            move |_: &Net| {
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
            .handle(Input::Request(request), SystemTime::UNIX_EPOCH)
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
        let entry = NetEntry::new("tower", move |_: &Params| tower(&heard));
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
        owner.handle(Input::Returned, SystemTime::UNIX_EPOCH);
        assert_eq!(
            ask(&mut owner, "5", "inject", inject)["result"]["status"],
            "injected"
        );
    }
}
