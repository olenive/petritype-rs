//! What a net waits for, as the wire carries it (PROTOCOL.md §5 `waiting`):
//! the library's answer, [`petritype::Waiting`], its paths from the loaded
//! net down, each with the nested id of the net it leads to, instants as
//! the wire writes them and token ids as strings. Where the library cannot
//! name a holder, a firing of the net around a subnet that holds one of
//! its port's tokens, the runner names it from that net.

use petritype::{Net, PlaceId};

use crate::protocol::{self, PathStep, WaitingDue, WaitingHolderState, WaitingKind, WaitingUse};
use crate::time::iso8601;
use crate::translate;

/// For a subnet, the net around it and the place that net has for each of
/// the subnet's ports, as `(port, window)` pairs.
pub(super) type Around<'a> = Option<(&'a Net, &'a [(PlaceId, PlaceId)])>;

/// `found`, what the net `asked` waits for, as the wire carries it,
/// `prefix` the path from the loaded net to `asked`, empty for the loaded
/// net itself, and `around` the net around `asked` where it is a subnet.
pub(super) fn wire(
    asked: &Net,
    prefix: &[PathStep],
    around: Around<'_>,
    found: &petritype::Waiting,
) -> protocol::Waiting {
    let way = |steps: &[petritype::PathStep]| way(asked, prefix, steps);
    let (path, nested_id) = way(found.path());
    let mut said = protocol::Waiting {
        kind: WaitingKind::Launch,
        words: found.words().to_owned(),
        firing: None,
        transition: None,
        path,
        nested_id,
        at: None,
        due: None,
        switched_off: None,
        clock: None,
        token: None,
        token_use: None,
        holder: None,
    };
    match found {
        petritype::Waiting::Launch(launch) => {
            said.firing = Some(launch.firing.get());
            said.transition = Some(launch.name.clone());
            said.clock = launch.clock.as_ref().map(|clock| {
                Box::new(wire(
                    asked,
                    prefix,
                    around,
                    &petritype::Waiting::Clock(clock.clone()),
                ))
            });
        }
        petritype::Waiting::Clock(clock) => {
            said.kind = WaitingKind::Clock;
            said.firing = clock.due.firing().map(|firing| firing.get());
            said.transition = Some(clock.name.clone());
            said.at = Some(iso8601(clock.at));
            said.due = Some(match clock.due {
                petritype::DueKind::Recheck => WaitingDue::Recheck,
                petritype::DueKind::Deadline(_) => WaitingDue::Deadline,
                petritype::DueKind::Try(_) => WaitingDue::Try,
                _ => WaitingDue::Fire,
            });
            said.switched_off = Some(clock.switched_off);
        }
        petritype::Waiting::Switch(switch) => {
            said.kind = WaitingKind::Switch;
            said.firing = Some(switch.firing.get());
            said.transition = Some(switch.name.clone());
        }
        petritype::Waiting::FreeToken(free) => {
            said.kind = WaitingKind::FreeToken;
            said.transition = Some(free.name.clone());
            said.token = Some(token(&free.token));
            said.token_use = Some(match free.token_use {
                petritype::TokenUse::Read => WaitingUse::Read,
                petritype::TokenUse::Handed => WaitingUse::Handed,
                petritype::TokenUse::AtPlace => WaitingUse::AtPlace,
                _ => WaitingUse::Take,
            });
            said.holder = match &free.holder {
                Some(holder) => Some(self::holder(holder, &way)),
                None => around.and_then(|around| around_holder(around, prefix, &free.token)),
            };
        }
        petritype::Waiting::NoBinding(unbound) => {
            said.kind = WaitingKind::NoBinding;
            said.transition = Some(unbound.name.clone());
        }
        petritype::Waiting::Held(held) => {
            said.kind = WaitingKind::Held;
            said.token = Some(token(&held.token));
            said.holder = Some(holder(&held.holder, &way));
        }
        _ => {}
    }
    said
}

/// A path from the loaded net and the nested id of the net it leads to,
/// neither for the loaded net.
type Address = (Option<Vec<PathStep>>, Option<String>);

/// A token, by its place, a port's by its pair, and its id as a string.
fn token(token: &petritype::WaitingToken) -> protocol::WaitingToken {
    let (place, port) = match &token.subnet {
        Some(subnet) => (subnet.clone(), Some(token.name.clone())),
        None => (token.name.clone(), None),
    };
    protocol::WaitingToken {
        place,
        port,
        id: token.id.to_string(),
    }
}

/// The firing that holds a token, its path by `way`.
fn holder(
    holder: &petritype::WaitingHolder,
    way: &dyn Fn(&[petritype::PathStep]) -> Address,
) -> protocol::WaitingHolder {
    let (path, nested_id) = way(&holder.path);
    protocol::WaitingHolder {
        firing: Some(holder.firing.get()),
        transition: holder.name.clone(),
        path,
        nested_id,
        state: match holder.state {
            petritype::HolderState::Keeps => WaitingHolderState::Keeps,
            petritype::HolderState::InFlight => WaitingHolderState::InFlight,
            petritype::HolderState::Reserved => WaitingHolderState::Reserved,
            _ => WaitingHolderState::Reads,
        },
    }
}

/// The firing of the net around a subnet, `around` with its windows, that
/// holds `token`, at one of the subnet's ports, which the library asked of
/// the subnet cannot see: the first [`Net::token_held_by`] names there,
/// the oldest launched, as the Python library names it. It reads the token
/// while its firing is reserved, in flight or between tries, and else its
/// abandoned function keeps it. Its path is the subnet's, `prefix`, less
/// its last step, with the nested id of the net around; neither for the
/// loaded net.
fn around_holder(
    (net, windows): (&Net, &[(PlaceId, PlaceId)]),
    prefix: &[PathStep],
    token: &petritype::WaitingToken,
) -> Option<protocol::WaitingHolder> {
    let &(_, window) = windows.iter().find(|&&(port, _)| port == token.place)?;
    let holder = net
        .token_held_by(window, token.id)
        .into_iter()
        .find(|holder| holder.net == net.id())?;
    let reads = holder.reserved
        || holder.between_tries
        || net
            .firings_in_flight()
            .iter()
            .any(|each| each.firing == holder.firing);
    let transition = net
        .transitions()
        .find(|(id, _)| *id == holder.transition)
        .map_or_else(
            || holder.transition.to_string(),
            |(_, info)| info.name.to_owned(),
        );
    let (path, nested_id) = match prefix.split_last() {
        Some((_, above)) if !above.is_empty() => (Some(above.to_vec()), Some(net.id().to_string())),
        _ => (None, None),
    };
    Some(protocol::WaitingHolder {
        firing: Some(holder.firing.get()),
        transition,
        path,
        nested_id,
        state: if reads {
            WaitingHolderState::Reads
        } else {
            WaitingHolderState::Keeps
        },
    })
}

/// The path from the loaded net to the net `steps` lead to from `asked`,
/// `prefix` the path to `asked`, with that net's nested id; neither for the
/// loaded net. A step through a token a firing took is followed where the
/// place keeps it. Where a step leads to no net, as no live marking would,
/// the path stops there and has no nested id.
fn way(asked: &Net, prefix: &[PathStep], steps: &[petritype::PathStep]) -> Address {
    let mut path = prefix.to_vec();
    let mut at = Some(asked);
    for step in steps {
        let Some(net) = at else {
            break;
        };
        let name = place_name(net, step.place());
        at = match step {
            petritype::PathStep::Token {
                place,
                token,
                net: named,
                ..
            } => {
                path.push(translate::step(&name, *token, named));
                net.nested(*place, *token)
                    .or_else(|| net.taken_token(*place, *token)?.nested())
                    .and_then(|nets| {
                        nets.into_iter()
                            .find(|(name, _)| name == named)
                            .map(|(_, inner)| inner)
                    })
            }
            petritype::PathStep::Subnet { place } => {
                path.push(translate::subnet_step(&name));
                net.subnet(*place)
            }
            _ => None,
        };
    }
    if path.is_empty() {
        return (None, None);
    }
    (Some(path), at.map(|net| net.id().to_string()))
}

/// The name of `place` in `net`.
fn place_name(net: &Net, place: PlaceId) -> String {
    net.places()
        .find(|(id, _)| *id == place)
        .map_or_else(|| place.to_string(), |(_, info)| info.name.to_owned())
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{self, Sender};
    use std::sync::{Arc, Mutex};

    use petritype::{ExternalState, Guard, Lent, Net, NetBuilder, PlaceId, ReadArc, TakeArc};
    use serde_json::{Value, json};

    use super::wire;
    use crate::protocol::PathStep;

    /// What the loaded net `net` waits for, on the wire.
    fn said(net: &Net) -> Value {
        let found = net.waiting().expect("the net waits");
        serde_json::to_value(wire(net, &[], None, &found)).unwrap()
    }

    /// A transition function that waits until the test sends, and the
    /// sender that lets it go.
    fn held() -> (Sender<()>, impl Fn() + Send + Sync + 'static) {
        let (go, wait) = mpsc::channel::<()>();
        let wait = Mutex::new(wait);
        (go, move || {
            let _ = wait.lock().unwrap().recv();
        })
    }

    /// A ship of the net's `Yard`, whose `Inspect` reads its hold and is in
    /// flight, and `Unload`, which would take it or, where `reads`, read it.
    fn harbour(reads: bool) -> (Net, Sender<()>) {
        let (go, wait) = held();
        let mut ship = NetBuilder::new();
        let hold = ship.place::<u32>("Hold");
        ship.seed(hold, [1]);
        let inspect = ship
            .transition(
                "Inspect",
                (ReadArc::new(hold).named("hold"),),
                (),
                move |_: &u32| wait(),
            )
            .id();
        let mut b = NetBuilder::new();
        let yard = b.place_nested::<Net>("Yard");
        b.seed(yard, [ship.build().unwrap()]);
        if reads {
            b.transition(
                "Count",
                (ReadArc::new(yard).named("ship"),),
                (),
                |_: &Net| {},
            );
        } else {
            b.transition(
                "Unload",
                (TakeArc::new(yard).named("ship"),),
                (),
                |_: Lent<Net>| {},
            );
        }
        let mut net = b.build().unwrap();
        let carrier = net.tokens(yard.id()).next().unwrap().0;
        net.nested_scope(yard.id(), carrier, |nets| {
            nets[0].1.fire(inspect).unwrap().expect("named");
        })
        .unwrap();
        (net, go)
    }

    /// A holder in flight in the net a token carries is told by its path
    /// from the loaded net and that net's nested id; a token read is told
    /// so.
    #[test]
    fn a_holder_inside_is_told_by_its_path_and_nested_id() {
        for reads in [false, true] {
            let (net, go) = harbour(reads);
            let yard = net.place_named("Yard").unwrap();
            let carrier = net.tokens(yard).next().unwrap().0;
            let ship = net.nested(yard, carrier).unwrap()[0].1.id();
            let waiting = said(&net);
            assert_eq!(waiting["kind"], "free_token");
            assert_eq!(waiting["use"], if reads { "read" } else { "take" });
            assert_eq!(
                waiting["token"],
                json!({"place": "Yard", "id": carrier.to_string()})
            );
            assert_eq!(
                waiting["holder"],
                json!({
                    "firing": 1,
                    "transition": "Inspect",
                    "path": [{"place": "Yard", "token": carrier.to_string(), "net": ""}],
                    "nested_id": ship.to_string(),
                    "state": "in_flight",
                })
            );
            go.send(()).unwrap();
        }
    }

    /// A token at a port of a subnet place, read in the subnet, is told by
    /// the port's pair, and its holder by the subnet's path and nested id.
    #[test]
    fn a_token_at_a_port_is_told_by_its_pair() {
        let (go, wait) = held();
        let mut desk = NetBuilder::new();
        let inbox = desk.place::<u32>("Inbox");
        desk.port(inbox);
        desk.seed(inbox, [1]);
        let peek = desk
            .transition(
                "Peek",
                (ReadArc::new(inbox).named("inbox"),),
                (),
                move |_: &u32| wait(),
            )
            .id();
        let mut b = NetBuilder::new();
        let desk = b.subnet_place("Desk", desk.build().unwrap());
        let window = b.port_of::<u32>(desk, "Inbox");
        b.transition(
            "Grab",
            (TakeArc::new(window).named("letter"),),
            (),
            |_: Lent<u32>| {},
        );
        let mut net = b.build().unwrap();
        net.subnet_scope(desk.id(), |desk| desk.fire(peek).unwrap().expect("named"))
            .unwrap();
        let letter = net.tokens(window.id()).next().unwrap().0;
        let subnet = net.subnet(desk.id()).unwrap().id();
        let waiting = said(&net);
        assert_eq!(
            waiting["token"],
            json!({"place": "Desk", "port": "Inbox", "id": letter.to_string()})
        );
        assert_eq!(
            waiting["holder"],
            json!({
                "firing": 1,
                "transition": "Peek",
                "path": [{"place": "Desk"}],
                "nested_id": subnet.to_string(),
                "state": "reads",
            })
        );
        go.send(()).unwrap();
    }

    /// `Desk`, a subnet whose port `Inbox` holds a letter its `File` would
    /// take, beside `Glance`, which reads the letter through the port and
    /// runs `glance`; the place the net has for the port.
    fn office(glance: impl Fn() + Send + Sync + 'static) -> (NetBuilder, PlaceId, PlaceId) {
        let mut desk = NetBuilder::new();
        let inbox = desk.place::<u32>("Inbox");
        desk.port(inbox);
        desk.seed(inbox, [1]);
        desk.transition(
            "File",
            (TakeArc::new(inbox).named("letter"),),
            (),
            |_: Lent<u32>| {},
        )
        .inline();
        let mut b = NetBuilder::new();
        let desk = b.subnet_place("Desk", desk.build().unwrap());
        let window = b.port_of::<u32>(desk, "Inbox");
        b.transition(
            "Glance",
            (ReadArc::new(window).named("letter"),),
            (),
            move |_: &u32| glance(),
        );
        (b, desk.id(), window.id())
    }

    /// What the subnet at `seat` of `around` waits for, on the wire, its
    /// path `prefix`, the holder named from `around`.
    fn said_inside(around: &Net, seat: PlaceId, window: PlaceId, prefix: &[PathStep]) -> Value {
        let desk = around.subnet(seat).unwrap();
        let windows = [(desk.place_named("Inbox").unwrap(), window)];
        let found = desk.waiting().expect("File waits for the letter");
        serde_json::to_value(wire(desk, prefix, Some((around, &windows)), &found)).unwrap()
    }

    /// A holder in a net around a subnet, itself a net inside, is told by
    /// the subnet's path less its last step and that net's nested id.
    #[test]
    fn a_holder_in_the_net_around_a_subnet_is_told_by_that_net_s_path() {
        let (go, wait) = held();
        let (floor, seat, window) = office(wait);
        let floor = floor.build().unwrap();
        let glance = floor.transition_named("Glance").unwrap();
        let mut b = NetBuilder::new();
        let level = b.subnet_place("Floor", floor);
        let mut net = b.build().unwrap();
        net.subnet_scope(level.id(), |floor| {
            floor.fire(glance).unwrap().expect("named")
        })
        .unwrap();
        let floor = net.subnet(level.id()).unwrap();
        let prefix = [
            PathStep::Subnet {
                place: "Floor".to_owned(),
            },
            PathStep::Subnet {
                place: "Desk".to_owned(),
            },
        ];
        let waiting = said_inside(floor, seat, window, &prefix);
        assert_eq!(
            waiting["holder"],
            json!({
                "firing": 1,
                "transition": "Glance",
                "path": [{"place": "Floor"}],
                "nested_id": floor.id().to_string(),
                "state": "reads",
            })
        );
        go.send(()).unwrap();
    }

    /// A function of the net around, abandoned as its firing was cancelled,
    /// that keeps the port's token is told as keeping it.
    #[test]
    fn a_function_abandoned_in_the_net_around_is_told_as_keeping_the_token() {
        let (go, wait) = held();
        let (started, arrived) = mpsc::channel::<()>();
        let started = Mutex::new(started);
        let (b, seat, window) = office(move || {
            let _ = started.lock().unwrap().send(());
            wait();
        });
        let mut net = b.build().unwrap();
        let glance = net.transition_named("Glance").unwrap();
        net.fire(glance).unwrap().expect("named");
        arrived.recv().unwrap();
        net.cancel_in_flight();
        let prefix = [PathStep::Subnet {
            place: "Desk".to_owned(),
        }];
        assert_eq!(
            said_inside(&net, seat, window, &prefix)["holder"],
            json!({"firing": 1, "transition": "Glance", "state": "keeps"})
        );
        go.send(()).unwrap();
    }

    /// What a net inside waits for, asked of that net, runs its path from
    /// the loaded net: the path to the net asked, then the library's.
    #[test]
    fn a_path_runs_from_the_loaded_net() {
        let mut inner = NetBuilder::new();
        let sky = inner.place::<u32>("Sky");
        inner.seed(sky, [1]);
        inner
            .transition(
                "Look",
                (TakeArc::new(sky).named("sky"),),
                (),
                |_: Lent<u32>| {},
            )
            .inline()
            .guard(Guard::function("clear", ("sky",), |_: &u32| false))
            .reads_external_state(
                ExternalState::new().recheck_every(std::time::Duration::from_secs(5)),
            );
        let mut slow = NetBuilder::new();
        let tills = slow.place_nested::<Net>("Tills");
        slow.seed(tills, [inner.build().unwrap()]);
        let q = slow.place::<u32>("Q");
        slow.seed(q, [1]);
        slow.transition("Slow", (TakeArc::new(q).named("q"),), (), |_: Lent<u32>| {})
            .inline()
            .timing(petritype::Timing::after(std::time::Duration::from_secs(20)));
        let mut b = NetBuilder::new();
        b.clock(petritype::Clock::simulated(
            std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_893_456_000),
        ));
        let desk = b.subnet_place("Desk", slow.build().unwrap());
        let net = b.build().unwrap();
        let subnet = net.subnet(desk.id()).unwrap();
        let till = subnet.tokens(tills.id()).next().unwrap().0;
        let look = subnet.nested(tills.id(), till).unwrap()[0].1.id();
        let found = subnet.waiting().expect("Look is asked again");
        let prefix = [PathStep::Subnet {
            place: "Desk".to_owned(),
        }];
        let waiting = serde_json::to_value(wire(subnet, &prefix, None, &found)).unwrap();
        assert_eq!(waiting["due"], "recheck");
        assert_eq!(
            waiting["path"],
            json!([{"place": "Desk"}, {"place": "Tills", "token": till.to_string(), "net": ""}])
        );
        assert_eq!(waiting["nested_id"], look.to_string());

        // A net inside that waits itself: its path is the one to it.
        let mut slow = NetBuilder::new();
        let q = slow.place::<u32>("Q");
        slow.seed(q, [1]);
        slow.transition("Slow", (TakeArc::new(q).named("q"),), (), |_: Lent<u32>| {})
            .inline()
            .timing(petritype::Timing::after(std::time::Duration::from_secs(20)));
        let mut b = NetBuilder::new();
        let desk = b.subnet_place("Desk", slow.build().unwrap());
        let net = b.build().unwrap();
        let subnet = net.subnet(desk.id()).unwrap();
        let found = subnet.waiting().expect("Slow is due later");
        let own = serde_json::to_value(wire(subnet, &prefix, None, &found)).unwrap();
        assert_eq!(own["path"], json!([{"place": "Desk"}]));
        assert_eq!(own["nested_id"], subnet.id().to_string());
    }

    /// A function abandoned that keeps a token is told as its holder's
    /// state; a search that finds no binding as its kind.
    #[test]
    fn keeps_and_no_binding_are_told_by_their_names() {
        let (go, wait) = held();
        let (started, arrived) = mpsc::channel::<()>();
        let started = Mutex::new(started);
        let mut b = NetBuilder::new();
        let light = b.place::<u32>("Light");
        b.seed(light, [1]);
        let look = b
            .transition(
                "Look",
                (ReadArc::new(light).named("light"),),
                (),
                move |_: &u32| {
                    let _ = started.lock().unwrap().send(());
                    wait();
                },
            )
            .id();
        b.transition(
            "Change",
            (TakeArc::new(light).named("light"),),
            (),
            |_: Lent<u32>| {},
        );
        let mut net = b.build().unwrap();
        net.fire(look).unwrap().expect("named");
        arrived.recv().unwrap();
        net.cancel_in_flight();
        net.switch_off(look).unwrap();
        assert_eq!(said(&net)["holder"]["state"], "keeps");
        go.send(()).unwrap();

        let asked = Arc::new(Mutex::new(false));
        let mut b = NetBuilder::new();
        let posts = b.place::<u32>("Posts");
        b.seed(posts, [1]);
        b.transition(
            "Grab",
            (TakeArc::new(posts).named("post"),),
            (),
            |_: Lent<u32>| {},
        )
        .guard(Guard::function("door", ("post",), move |_: &u32| {
            let mut asked = asked.lock().unwrap();
            *asked = !*asked;
            !*asked
        }))
        .reads_external_state(ExternalState::new());
        let net = b.build().unwrap();
        let waiting = said(&net);
        assert_eq!(
            (waiting["kind"].clone(), waiting["transition"].clone()),
            (json!("no_binding"), json!("Grab"))
        );
    }
}
