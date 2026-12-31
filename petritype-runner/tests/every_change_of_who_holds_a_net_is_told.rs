//! Random changes of a town of buses, each `held` line compared with who holds each net as an
//! observer of the served net finds it at each event (PROTOCOL.md §7.1, §12.3).
//!
//! The lines of a change are written once the whole change has been made. By then a net may
//! have been taken again, passed on into another net or taken for good. The net may be served
//! while firings of it are under way.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex};
use std::time::{Duration, UNIX_EPOCH};

use petritype::control::Value as ControlValue;
use petritype::{
    Clock, Does, Event, FiringId, InputToken, Lent, Net, NetBuilder, NetId, PathStep, PlaceId,
    PlaceRef, Reach, ReadArc, RoomReserved, TakeArc, Timing,
};
use petritype_runner::Host;
use proptest::prelude::*;
use serde_json::{Value, json};

use crate::config;

const MINUTE: Duration = Duration::from_secs(60);

// ----- the town --------------------------------------------------------------------

fn exposed() -> NetBuilder {
    let mut b = NetBuilder::new();
    b.exposed();
    b
}

fn bus() -> Net {
    let mut b = exposed();
    b.place::<u32>("Seats");
    b.build().expect("a bus")
}

/// Its `Deck` has room for two buses, one of which `Embark` keeps while it is reserved.
fn ferry() -> Net {
    let mut b = exposed();
    let quay = b.place_nested::<Net>("Quay");
    b.seed(quay, [bus()]);
    let deck = b.place_nested::<Net>("Deck");
    b.port(deck);
    b.capacity(deck, 2);
    b.transition(
        "Embark",
        (TakeArc::new(quay).named("bus"),),
        (deck.named("bus").passing_on("bus"),),
        |bus: Lent<Net>| (bus.pass_on(),),
    )
    .inline()
    .waits_for_launch();
    b.build().expect("a ferry")
}

/// Gives `b` a transition of each kind that holds the bus in `from`, its name ended by `end`:
/// it reads the bus, or takes it and passes it on `within` its net or `across` a port. Each is
/// inline. `Watch` and `Haul` wait for their launch, and each try of `Peer` and `Tug` fails.
fn holds(
    b: &mut NetBuilder,
    end: &str,
    from: PlaceRef<Net>,
    within: PlaceRef<Net>,
    across: Option<PlaceRef<Net>>,
) {
    let named = |name: &str| format!("{name}{end}");
    let takes = || (TakeArc::new(from).named("bus"),);
    let reads = || (ReadArc::new(from).named("bus"),);
    let puts = |to: PlaceRef<Net>| (to.named("bus").passing_on("bus"),);
    let fails = || Err::<(), _>(std::io::Error::other("a flat tyre"));
    b.transition(named("Look"), reads(), (), |_: &Net| ())
        .inline();
    b.transition(named("Watch"), reads(), (), |_: &Net| ())
        .inline()
        .waits_for_launch()
        .auto_concurrency(2);
    b.transition(named("Peer"), reads(), (), move |_: &Net| fails())
        .inline()
        .tries(2)
        .wait_between_tries(Timing::after(MINUTE));
    b.transition(named("Scrap"), takes(), (), |_: Lent<Net>| ())
        .inline();
    b.transition(named("Tug"), takes(), (), move |_: Lent<Net>| fails())
        .inline()
        .tries(2)
        .wait_between_tries(Timing::after(MINUTE));
    b.transition(named("Drive"), takes(), puts(within), |bus: Lent<Net>| {
        (bus.pass_on(),)
    })
    .inline();
    b.transition(named("Haul"), takes(), puts(within), |bus: Lent<Net>| {
        (bus.pass_on(),)
    })
    .inline()
    .waits_for_launch();
    if let Some(across) = across {
        b.transition(named("Cross"), takes(), puts(across), |bus: Lent<Net>| {
            (bus.pass_on(),)
        })
        .inline();
    }
}

fn garage() -> Net {
    let mut b = exposed();
    let bay = b.place_nested::<Net>("Bay");
    b.port(bay);
    let ramp = b.place_nested::<Net>("Ramp");
    b.port(ramp);
    b.seed(bay, [bus()]);
    holds(&mut b, " Inside", bay, ramp, None);
    b.build().expect("a garage")
}

fn town() -> Net {
    let mut b = exposed();
    let depot = b.place_nested::<Net>("Depot");
    b.port(depot);
    b.seed(depot, [bus()]);
    let road = b.place_nested::<Net>("Road");
    let garage = b.subnet_place("Garage", garage());
    let bay = b.port_of::<Net>(garage, "Bay");
    let ramp = b.port_of::<Net>(garage, "Ramp");
    holds(&mut b, "", depot, road, Some(bay));
    holds(&mut b, " Bay", bay, ramp, Some(depot));
    let pier = b.place_nested::<Net>("Pier");
    b.seed(pier, [ferry()]);
    for (name, waits) in [("Board", false), ("Book", true)] {
        let mut boards = b.transition(
            name,
            (
                TakeArc::new(depot).named("bus"),
                TakeArc::new(pier)
                    .reaching([Reach::new("Deck").passing_on("bus")])
                    .named("ferry"),
            ),
            (pier.named("ferry").passing_on("ferry"),),
            |bus: Lent<Net>,
             ferry: Lent<Net>|
             -> Result<(petritype::PassOn<Net>,), petritype::NetError> {
                let deck = ferry.place_ref::<Net>("Deck").expect("a deck");
                ferry.net().put_lent(deck, bus)?;
                Ok((ferry.pass_on(),))
            },
        );
        boards.inline();
        if waits {
            boards.waits_for_launch();
        }
    }
    b.build().expect("a town")
}

/// The net that is served: `Tow` moves the town from `Field` to `Yard`, `Back` moves it back,
/// `Sink` takes it for good, and `Found` makes another.
fn country() -> Net {
    let mut b = exposed();
    b.clock(Clock::simulated(UNIX_EPOCH));
    let field = b.place_nested::<Net>("Field");
    let yard = b.place_nested::<Net>("Yard");
    b.seed(field, [town()]);
    for (name, from, to) in [("Tow", field, yard), ("Back", yard, field)] {
        b.transition(
            name,
            (TakeArc::new(from).named("town"),),
            (to.named("town").passing_on("town"),),
            |town: Lent<Net>| (town.pass_on(),),
        )
        .inline();
    }
    let takes = (TakeArc::new(yard).named("town"),);
    b.transition("Sink", takes, (), |_: Lent<Net>| ()).inline();
    b.transition("Found", (), (field.named("town"),), || (town(),))
        .inline();
    b.build().expect("a country")
}

// ----- the changes -----------------------------------------------------------------

/// Something a program does in one change, beside others. What cannot be done is refused, and
/// changes nothing.
#[derive(Debug, Clone, Copy)]
enum Act {
    InTheCountry(&'static str),
    InTheTown(&'static str),
    InTheGarage(&'static str),
    InTheFerry(&'static str),
    /// Launches the first firing reserved in the town, its garage or its ferry.
    Launch,
    /// Cancels the first.
    Cancel,
    /// Has the clock pass a minute, so that each firing between tries launches its next.
    Minute,
    PutInDepot,
    PutInBay,
    /// Puts another town in `Field`.
    PutATown,
}

fn acts() -> impl Strategy<Value = Act> {
    let in_the_country = vec!["Tow", "Back", "Tow", "Back", "Sink", "Found"];
    let in_the_town = vec![
        "Look",
        "Watch",
        "Peer",
        "Scrap",
        "Tug",
        "Drive",
        "Haul",
        "Cross",
        "Look Bay",
        "Watch Bay",
        "Peer Bay",
        "Scrap Bay",
        "Tug Bay",
        "Drive Bay",
        "Haul Bay",
        "Cross Bay",
        "Board",
        "Book",
    ];
    let in_the_garage = vec![
        "Look Inside",
        "Watch Inside",
        "Peer Inside",
        "Scrap Inside",
        "Tug Inside",
        "Drive Inside",
        "Haul Inside",
    ];
    prop_oneof![
        1 => prop::sample::select(in_the_country).prop_map(Act::InTheCountry),
        6 => prop::sample::select(in_the_town).prop_map(Act::InTheTown),
        3 => prop::sample::select(in_the_garage).prop_map(Act::InTheGarage),
        1 => Just(Act::InTheFerry("Embark")),
        2 => Just(Act::Launch),
        1 => Just(Act::Cancel),
        1 => Just(Act::Minute),
        2 => Just(Act::PutInDepot),
        2 => Just(Act::PutInBay),
        2 => Just(Act::PutATown),
    ]
}

/// Has `f` do something in the net of the first token of the first of `places` that has one.
fn within<R>(net: &mut Net, places: &[&str], f: impl FnOnce(&mut Net) -> R) -> Option<R> {
    let (place, token) = places.iter().find_map(|name| {
        let place = net.place_named(name)?;
        Some((place, net.tokens(place).next()?.0))
    })?;
    net.nested_scope(place, token, |nets| f(nets[0].1)).ok()
}

fn in_the_garage<R>(town: &mut Net, f: impl FnOnce(&mut Net) -> R) -> Option<R> {
    let garage = town.place_named("Garage").expect("a garage");
    town.subnet_scope(garage, f).ok()
}

fn fires(net: &mut Net, name: &str) {
    let transition = net.transition_named(name).expect("a transition");
    let _ = net.fire(transition);
}

fn puts_a_bus(net: &mut Net, place: &str) {
    let place = net.place_ref::<Net>(place).expect("a place of buses");
    net.put(place, bus());
}

/// Ends the first firing reserved in `net`, by its launch or by a cancel.
fn ends_the_first(net: &mut Net, launches: bool) -> bool {
    let reserved = net.firings_reserved().first().map(|each| each.firing);
    let Some(firing) = reserved else {
        return false;
    };
    if launches {
        net.launch(firing, ControlValue::None).is_ok()
    } else {
        net.cancel(firing).is_ok()
    }
}

fn does(country: &mut Net, act: Act) {
    let ends = |town: &mut Net, launches| {
        ends_the_first(town, launches)
            || in_the_garage(town, |garage| ends_the_first(garage, launches)) == Some(true)
            || within(town, &["Pier"], |ferry| ends_the_first(ferry, launches)) == Some(true)
    };
    let mut in_town = |f: &mut dyn FnMut(&mut Net)| {
        within(country, &["Field", "Yard"], f);
    };
    match act {
        Act::InTheTown(name) => in_town(&mut |town| fires(town, name)),
        Act::InTheGarage(name) => in_town(&mut |town| {
            in_the_garage(town, |garage| fires(garage, name));
        }),
        Act::InTheFerry(name) => in_town(&mut |town| {
            within(town, &["Pier"], |ferry| fires(ferry, name));
        }),
        Act::Launch => in_town(&mut |town| {
            ends(town, true);
        }),
        Act::Cancel => in_town(&mut |town| {
            ends(town, false);
        }),
        Act::PutInDepot => in_town(&mut |town| puts_a_bus(town, "Depot")),
        Act::PutInBay => in_town(&mut |town| {
            in_the_garage(town, |garage| puts_a_bus(garage, "Bay"));
        }),
        Act::PutATown => {
            let field = country.place_ref::<Net>("Field").expect("a field");
            country.put(field, town());
        }
        Act::InTheCountry(name) => fires(country, name),
        Act::Minute => {
            let _ = country.advance_by(MINUTE);
            let _ = country.catch_up_deep();
        }
    }
}

// ----- who holds each net, at each event -------------------------------------------

/// One change of who holds a net, or of the room that its holders keep in it: what a `held`
/// line should say, or what one says.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Change {
    /// The event that made it: its kind, its firing and the firing's net.
    after: String,
    net: String,
    at: String,
    /// Each firing that holds the net then.
    held_by: Vec<String>,
    /// What is coming to `Deck` then, where the room that a holder keeps there changed.
    coming: Option<u64>,
}

/// What the firings of one net hold: by the id of the net held, each firing with the room it
/// keeps there.
type Held = BTreeMap<u64, Vec<(String, u32)>>;

/// What an observer of the served net has found.
struct Found {
    served: NetId,
    /// The name of each place, by the kind of net that it is a place of.
    names: HashMap<(&'static str, PlaceId), String>,
    /// By the net whose firings hold them.
    holders: HashMap<NetId, Held>,
    changes: Vec<Change>,
}

/// The kind of net that is in the place `name` of a net.
fn kind_in(name: &str) -> &'static str {
    match name {
        "Field" | "Yard" => "town",
        "Garage" => "garage",
        "Pier" => "ferry",
        _ => "bus",
    }
}

impl Found {
    fn new(country: &Net) -> Found {
        let mut names = HashMap::new();
        for (kind, net) in [
            ("country", country),
            ("town", &town()),
            ("garage", &garage()),
            ("ferry", &ferry()),
        ] {
            let places = net.places();
            names.extend(places.map(|(place, info)| ((kind, place), info.name.to_owned())));
        }
        Found {
            served: country.id(),
            names,
            holders: HashMap::new(),
            changes: Vec::new(),
        }
    }

    fn says(&self, path: &[PathStep]) -> String {
        let mut kind = "country";
        let steps = path.iter().map(|step| {
            let name = &self.names[&(kind, step.place())];
            kind = kind_in(name);
            match step {
                PathStep::Token { token, .. } => format!("{name} {token}"),
                _ => name.clone(),
            }
        });
        steps.collect::<Vec<_>>().join("/")
    }

    /// Notes the changes that `event`, of `net` at the end of `way`, made.
    fn hears(&mut self, event: &Event, way: &[PathStep], net: &Net) {
        let (kind, firing) = match event {
            Event::Reserved { firing, .. } => ("reserved", firing),
            Event::Launched { firing, .. } => ("launched", firing),
            Event::Landed { firing, .. } => ("landed", firing),
            Event::Failed { firing, .. } => ("failed", firing),
            Event::TryFailed { firing, .. } => ("try_failed", firing),
            Event::TryLaunched { firing, .. } => ("try_launched", firing),
            _ => return,
        };
        let now = held_by_firings_of(net, self.served);
        let before = self.holders.insert(net.id(), now.clone());
        let before = before.unwrap_or_default();
        let each: BTreeSet<u64> = before.keys().chain(now.keys()).copied().collect();
        for id in each {
            if before.get(&id) == now.get(&id) {
                continue;
            }
            // Nothing is told of one that is gone with its token.
            let Some(found) = net.net_in_tree(NetId::new(id)) else {
                continue;
            };
            let room = |held: &Held| -> u32 {
                let each = held.get(&id).into_iter().flatten();
                each.map(|(_, room)| room).sum()
            };
            let deck = found.net.place_named("Deck");
            let coming = deck
                .filter(|_| room(&before) != room(&now))
                .map(|deck| u64::from(found.net.holding(deck).coming));
            let holders = self.holders.values().filter_map(|held| held.get(&id));
            let mut held_by: Vec<String> = holders
                .flatten()
                .map(|(holder, _)| holder.clone())
                .collect();
            held_by.sort();
            self.changes.push(Change {
                after: format!("{kind} {} of {}", firing.get(), net.id()),
                net: id.to_string(),
                at: self.says(&[way, &found.path].concat()),
                held_by,
                coming,
            });
        }
    }
}

/// What the firings of `net` alone hold now, `served` the net that is served.
fn held_by_firings_of(net: &Net, served: NetId) -> Held {
    let mut held = Held::new();
    let of = match net.id() {
        id if id == served => String::new(),
        id => format!(" of {id}"),
    };
    let mut notes = |(firing, transition): (FiringId, petritype::TransitionId),
                     tokens: &[InputToken],
                     room: &[RoomReserved],
                     how: &str| {
        let named = net.transitions().find(|(id, _)| *id == transition);
        let name = named.expect("a transition").1.name;
        for token in tokens {
            let nets = match token.does {
                Does::Read => net.nested(token.place, token.id),
                _ => net
                    .taken_token(token.place, token.id)
                    .and_then(|taken| taken.nested()),
            };
            for (_, carried) in nets.into_iter().flatten() {
                let room = room.iter().filter(|each| each.net == Some(carried.id()));
                let holder = format!("{name} {}{of}{how}", firing.get());
                held.entry(carried.id().get())
                    .or_default()
                    .push((holder, room.map(|each| each.room).sum()));
            }
        }
    };
    for each in net.firings_reserved() {
        let of = (each.firing, each.transition);
        notes(of, &each.tokens, &each.room_reserved, " reserved");
    }
    for each in net.firings_in_flight() {
        let of = (each.firing, each.transition);
        notes(of, &each.tokens, &each.room_reserved, "");
    }
    for each in net.firings_between_tries() {
        let of = (each.firing, each.transition);
        notes(of, &each.tokens, &each.room_reserved, " between tries");
    }
    held
}

// ----- what the lines say ----------------------------------------------------------

/// What the `held` lines among `lines` say.
fn told(lines: &[Value], served: NetId) -> Vec<Change> {
    let mut after = String::new();
    let mut changes = Vec::new();
    for line in lines {
        let (event, net) = match line["params"]["nested_id"].as_str() {
            Some(id) if line["method"] == "nested" => (&line["params"]["event"], id.to_owned()),
            _ => (line, served.to_string()),
        };
        let (method, params) = (event["method"].as_str().unwrap(), &event["params"]);
        if method != "held" {
            after = format!("{method} {} of {net}", params["firing"]);
            continue;
        }
        let steps = line["params"]["path"].as_array().unwrap().iter();
        let steps = steps.map(|step| match step["token"].as_str() {
            Some(token) => format!("{} {token}", step["place"].as_str().unwrap()),
            None => step["place"].as_str().unwrap().to_owned(),
        });
        let at = steps.collect::<Vec<_>>().join("/");
        let holders = params["held_by"].as_array().unwrap().iter();
        let mut held_by: Vec<String> = holders
            .map(|by| {
                let of = by["nested_id"].as_str();
                let of = of.map_or_else(String::new, |id| format!(" of {id}"));
                let how = match (&by["reserved"], &by["between_tries"]) {
                    (Value::Bool(true), _) => " reserved",
                    (_, Value::Bool(true)) => " between tries",
                    _ => "",
                };
                let name = by["transition"].as_str().unwrap();
                format!("{name} {}{of}{how}", by["firing"])
            })
            .collect();
        held_by.sort();
        changes.push(Change {
            after: after.clone(),
            net,
            at,
            held_by,
            coming: params["places"][0]["coming"].as_u64(),
        });
    }
    changes
}

/// Each name that `said`, a line, a state or a log entry, gives as a number: of a place, a
/// port, a transition or an arc. None is one here.
fn names_that_are_numbers(said: &Value) -> Vec<String> {
    match said {
        Value::Object(fields) => {
            let each = fields.iter().flat_map(|(key, value)| {
                let names = ["place", "port", "transition", "arc"].contains(&key.as_str());
                let number = value.as_str().filter(|name| name.parse::<u64>().is_ok());
                match number.filter(|_| names) {
                    Some(name) => vec![format!("{key} {name}")],
                    None => names_that_are_numbers(value),
                }
            });
            each.collect()
        }
        Value::Array(items) => items.iter().flat_map(names_that_are_numbers).collect(),
        _ => Vec::new(),
    }
}

/// The changes in their order, those of one event in the order of their nets.
fn ordered(changes: Vec<Change>) -> Vec<Change> {
    let mut each: Vec<Vec<Change>> = Vec::new();
    for change in changes {
        match each.last_mut() {
            Some(last) if last[0].after == change.after => last.push(change),
            _ => each.push(vec![change]),
        }
    }
    for of_one_event in &mut each {
        of_one_event.sort();
    }
    each.concat()
}

fn parsed(lines: Vec<String>) -> Vec<Value> {
    let lines = lines.iter();
    lines
        .map(|line| serde_json::from_str(line).expect("JSON"))
        .collect()
}

/// Each net in `net`, at any depth, by its path from `way` and its id.
fn nets_in(net: &Net, way: &[Value], found: &mut Vec<(Value, String)>) {
    for (place, info) in net.places().filter(|(_, info)| info.port_of.is_none()) {
        let mut goes = |step: Value, inner: &Net| {
            let way = [way, &[step]].concat();
            found.push((json!(way), inner.id().to_string()));
            nets_in(inner, &way, found);
        };
        if let Some(subnet) = net.subnet(place) {
            goes(json!({"place": info.name}), subnet);
        } else if info.nested {
            for (token, _) in net.tokens(place) {
                let step = json!({"place": info.name, "token": token.to_string(), "net": ""});
                goes(step, net.nested(place, token).expect("a net")[0].1);
            }
        }
    }
}

/// What the state of each net in a place says: by the way to the net, its stamp, who holds it
/// and its id.
fn states(host: &mut Host) -> BTreeMap<String, (u64, Value, String)> {
    let mut nets = vec![(json!([]), String::new())];
    nets_in(host.net(), &[], &mut nets);
    let mut says = BTreeMap::new();
    for (way, id) in nets {
        let ask = json!({"id": "1", "method": "get_state", "params": {"path": way}});
        let state = parsed(host.request(&ask.to_string()))[0]["result"].clone();
        let stamp = state["marking_stamp"].as_u64();
        let stamp = stamp.unwrap_or_else(|| panic!("a state of {way}: {state}"));
        let held_by = state.get("held_by").cloned().unwrap_or(json!([]));
        says.insert(way.to_string(), (stamp, held_by, id));
    }
    says
}

/// The program does what `before` says and then serves the net. It makes `changes` in it as a
/// viewer listens, and in one like it that nobody listens to. Each `held` line says what the
/// observer found at the event before the line, and none is missing. The state of each net
/// agrees with the last line about it, and each stamp is what it is where nobody listens.
fn told_as_it_was(before: &[Act], changes: &[Vec<Act>]) -> Result<(), TestCaseError> {
    let mut net = country();
    net.check_kept_answers(true);
    let found = Arc::new(Mutex::new(Found::new(&net)));
    let hears = Arc::clone(&found);
    net.observe(move |event, way, net| hears.lock().unwrap().hears(event, way, net));
    let served = net.id();
    let [mut heard, mut unheard] = [net, country()].map(|mut net| {
        before.iter().for_each(|&act| does(&mut net, act));
        Host::new("country", net)
    });
    unheard.set_listening(false);
    found.lock().unwrap().changes.clear();
    // Who holds each net, by its state as it was served and then by the last line about it.
    let as_served = states(&mut heard).into_values();
    let mut known: HashMap<String, Value> =
        as_served.map(|(_, held_by, id)| (id, held_by)).collect();
    for change in changes {
        let all = |net: &mut Net| change.iter().for_each(|&act| does(net, act));
        let lines = parsed(heard.change(all).1);
        for line in &lines {
            let numbers = names_that_are_numbers(line);
            prop_assert!(numbers.is_empty(), "{:?} in {}", numbers, line);
        }
        prop_assert_eq!(unheard.change(all).1, Vec::<String>::new());
        let expected = ordered(std::mem::take(&mut found.lock().unwrap().changes));
        let told = ordered(told(&lines, served));
        prop_assert_eq!(told, expected, "told, and as it was at each event");
        for line in &lines {
            let params = &line["params"];
            if params["event"]["method"] == "held" {
                let id = params["nested_id"].as_str().unwrap().to_owned();
                known.insert(id, params["event"]["params"]["held_by"].clone());
            }
        }
        let (says, unheard) = (states(&mut heard), states(&mut unheard));
        for (way, (stamp, held_by, id)) in &says {
            let last = known.get(id).cloned().unwrap_or(json!([]));
            prop_assert_eq!(&last, held_by, "who holds the net at {}", way);
            let there = unheard.get(way).map(|(stamp, ..)| *stamp);
            prop_assert_eq!(there, Some(*stamp), "the stamp of the net at {}", way);
        }
    }
    Ok(())
}

proptest! {
    #![proptest_config(config(48))]

    #[test]
    fn every_change_of_who_holds_a_net_is_told_as_it_was_at_its_event(
        before in prop::collection::vec(acts(), 0..7),
        changes in prop::collection::vec(prop::collection::vec(acts(), 1..7), 1..5),
    ) {
        told_as_it_was(&before, &changes)?;
    }
}

/// What the `held` lines say as a program makes all of `story` in one change: the kind of each
/// net, where it is, who holds it, and what is coming to its `Deck` where that is told.
fn told_in_one_change(story: &[Act]) -> Vec<String> {
    let net = country();
    let served = net.id();
    let mut host = Host::new("country", net);
    let (_, lines) = host.change(|net| story.iter().for_each(|&act| does(net, act)));
    let changes = told(&parsed(lines), served).into_iter();
    changes
        .map(|change| {
            let at = change.at.split('/').next_back().expect("a step");
            let kind = kind_in(at.split(' ').next().expect("a place"));
            // Each holder by its transition and its firing, without the id of its net.
            let held_by = change.held_by.iter().map(|by| match by.split_once(" of ") {
                Some((firing, rest)) => {
                    let how = rest.split_once(' ').map_or("", |(_, how)| how);
                    format!("{firing} {how}").trim_end().to_owned()
                }
                None => by.clone(),
            });
            let held_by: Vec<String> = held_by.collect();
            let coming = change.coming.map(|coming| format!(", coming {coming}"));
            let coming = coming.unwrap_or_default();
            format!("{kind} at {}: {held_by:?}{coming}", change.at)
        })
        .collect()
}

/// Each story is one change, of which a later part hides an earlier one from whoever looks at
/// the net only once the change has been made.
#[test]
fn a_change_of_who_holds_a_net_is_told_though_the_net_has_moved_on_or_is_gone() {
    use Act::{Cancel, InTheCountry, InTheFerry, InTheTown, Launch, PutInDepot};
    let stories: [(&str, &[Act], &[&str]); 10] = [
        (
            "read, and then taken for good",
            &[InTheTown("Look"), InTheTown("Scrap")],
            &[
                r#"bus at Field 0/Depot 0: ["Look 1"]"#,
                "bus at Field 0/Depot 0: []",
                r#"bus at Field 0/Depot 0: ["Scrap 2"]"#,
            ],
        ),
        (
            "put in, and passed on across a port",
            &[InTheTown("Scrap"), PutInDepot, InTheTown("Cross")],
            &[
                r#"bus at Field 0/Depot 0: ["Scrap 1"]"#,
                r#"bus at Field 0/Depot 2: ["Cross 2"]"#,
                "bus at Field 0/Garage/Bay 1: []",
            ],
        ),
        (
            "put in, and taken for good",
            &[InTheTown("Scrap"), PutInDepot, InTheTown("Scrap")],
            &[
                r#"bus at Field 0/Depot 0: ["Scrap 1"]"#,
                r#"bus at Field 0/Depot 2: ["Scrap 2"]"#,
            ],
        ),
        (
            "passed on across a port, and taken for good there",
            &[
                InTheTown("Scrap Bay"),
                InTheTown("Cross"),
                InTheTown("Scrap Bay"),
            ],
            &[
                r#"bus at Field 0/Garage/Bay 0: ["Scrap Bay 1"]"#,
                r#"bus at Field 0/Depot 0: ["Cross 2"]"#,
                "bus at Field 0/Garage/Bay 1: []",
                r#"bus at Field 0/Garage/Bay 1: ["Scrap Bay 3"]"#,
            ],
        ),
        (
            "passed on across a port, and passed on there",
            &[
                InTheTown("Scrap Bay"),
                InTheTown("Cross"),
                InTheTown("Drive Bay"),
            ],
            &[
                r#"bus at Field 0/Garage/Bay 0: ["Scrap Bay 1"]"#,
                r#"bus at Field 0/Depot 0: ["Cross 2"]"#,
                "bus at Field 0/Garage/Bay 1: []",
                r#"bus at Field 0/Garage/Bay 1: ["Drive Bay 3"]"#,
                "bus at Field 0/Garage/Ramp 1: []",
            ],
        ),
        (
            "read, and the net around it moved",
            &[InTheTown("Look"), InTheCountry("Tow")],
            &[
                r#"bus at Field 0/Depot 0: ["Look 1"]"#,
                "bus at Field 0/Depot 0: []",
                r#"town at Field 0: ["Tow 1"]"#,
                "town at Yard 0: []",
            ],
        ),
        (
            "read, and the net around it taken for good",
            &[InTheCountry("Tow"), InTheTown("Look"), InTheCountry("Sink")],
            &[
                r#"town at Field 0: ["Tow 1"]"#,
                "town at Yard 0: []",
                r#"bus at Yard 0/Depot 0: ["Look 1"]"#,
                "bus at Yard 0/Depot 0: []",
                r#"town at Yard 0: ["Sink 2"]"#,
            ],
        ),
        (
            "passed on into a net that a token carries, and all of it moved",
            &[InTheTown("Board"), InTheCountry("Tow")],
            &[
                r#"bus at Field 0/Depot 0: ["Board 1"]"#,
                r#"ferry at Field 0/Pier 1: ["Board 1"], coming 1"#,
                "bus at Field 0/Pier 1/Deck 1: []",
                "ferry at Field 0/Pier 1: [], coming 0",
                r#"town at Field 0: ["Tow 1"]"#,
                "town at Yard 0: []",
            ],
        ),
        (
            "room reserved beside the room of the net's own firing, which has landed since",
            &[InTheFerry("Embark"), InTheTown("Book"), Cancel, Launch],
            &[
                r#"bus at Field 0/Pier 1/Quay 0: ["Embark 1 reserved"]"#,
                r#"bus at Field 0/Depot 0: ["Book 1 reserved"]"#,
                r#"ferry at Field 0/Pier 1: ["Book 1 reserved"], coming 2"#,
                "bus at Field 0/Depot 0: []",
                "ferry at Field 0/Pier 1: [], coming 1",
                r#"bus at Field 0/Pier 1/Quay 0: ["Embark 1"]"#,
                "bus at Field 0/Pier 1/Deck 0: []",
            ],
        ),
        (
            "reserved, launched and landed, and taken for good",
            &[InTheTown("Watch"), Launch, InTheTown("Scrap")],
            &[
                r#"bus at Field 0/Depot 0: ["Watch 1 reserved"]"#,
                r#"bus at Field 0/Depot 0: ["Watch 1"]"#,
                "bus at Field 0/Depot 0: []",
                r#"bus at Field 0/Depot 0: ["Scrap 2"]"#,
            ],
        ),
    ];
    let mut wrong = Vec::new();
    for (what, story, expected) in stories {
        let told = told_in_one_change(story);
        if told != expected {
            wrong.push(format!("{what}: {told:#?}\nand not {expected:#?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// `said` as another program that made the same changes would be told it: each net by when it
/// is first named, among `nets`, and no text of a token, which quotes ids, and no time.
fn alike(said: &Value, nets: &mut Vec<Value>) -> Value {
    match said {
        Value::Object(fields) => {
            let told = |key: &str| !["label", "duration_ms"].contains(&key);
            let fields = fields.iter().filter(|(key, _)| told(key.as_str()));
            let fields = fields.map(|(key, value)| {
                if key != "nested_id" {
                    return (key.clone(), alike(value, nets));
                }
                let at = nets.iter().position(|net| net == value);
                let at = at.unwrap_or_else(|| {
                    nets.push(value.clone());
                    nets.len() - 1
                });
                (key.clone(), json!(at))
            });
            Value::Object(fields.collect())
        }
        Value::Array(items) => items.iter().map(|item| alike(item, nets)).collect(),
        other => other.clone(),
    }
}

/// How a town comes into `Field`, which has none, or one that it takes the place of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Comes {
    PutIn,
    MadeByAFiring,
    InPlaceOfAnother,
    /// It was there before, and the program took it out.
    BackAgain,
}

/// What a program does to the net served.
type Acts = Box<dyn FnMut(&mut Net)>;

/// A host of the country whose first town is gone, and what brings another in, as `comes` says.
fn before_a_town(comes: Comes, heard: bool) -> (Host, Acts) {
    let field = |net: &Net| net.place_ref::<Net>("Field").expect("a field");
    let mut host = Host::new("country", country());
    host.set_listening(heard);
    for name in ["Tow", "Sink"] {
        host.change(|net| does(net, Act::InTheCountry(name)));
    }
    if matches!(comes, Comes::InPlaceOfAnother | Comes::BackAgain) {
        host.change(|net| does(net, Act::PutATown));
    }
    let brings: Acts = match comes {
        Comes::PutIn => Box::new(|net| does(net, Act::PutATown)),
        Comes::MadeByAFiring => Box::new(|net| does(net, Act::InTheCountry("Found"))),
        Comes::InPlaceOfAnother => Box::new(move |net| {
            let place = field(net);
            let (was, _) = net.tokens(place.id()).next().expect("a town");
            net.replace(place, was, town()).expect("at rest");
        }),
        Comes::BackAgain => {
            let (mut out, _) = host.change(|net| net.take(field(net), 1));
            Box::new(move |net| {
                net.put(field(net), out.pop().expect("once"));
            })
        }
    };
    (host, brings)
}

/// A town that comes in, is used and is taken for good, all in one change, is in no place once
/// its lines are written. Each line, and the log, names its places and transitions all the same,
/// and so do those of a net in it that is used alone, which are told by a way through the town.
/// They are the lines told where each act is a change of its own, but for the `enabled`s.
#[test]
fn a_net_put_in_used_and_taken_for_good_in_one_change_keeps_its_names() {
    use Act::{InTheCountry, InTheGarage, InTheTown, Launch};
    let stories: [(&str, &[Act]); 4] = [
        ("Look", &[InTheTown("Look")]),
        ("Haul Bay", &[InTheTown("Haul Bay"), Launch]),
        ("Look Inside", &[InTheGarage("Look Inside")]),
        ("Drive Inside", &[InTheGarage("Drive Inside")]),
    ];
    let ways = [
        Comes::PutIn,
        Comes::MadeByAFiring,
        Comes::InPlaceOfAnother,
        Comes::BackAgain,
    ];
    let told = |lines: Vec<String>| {
        let mut lines = parsed(lines);
        lines.retain(|line| {
            let event = &line["params"]["event"]["method"];
            line["method"] != "enabled" && event != "enabled"
        });
        alike(&json!(lines), &mut Vec::new())
    };
    let mut wrong = Vec::new();
    for ((name, uses), comes) in stories.iter().flat_map(|each| ways.map(|way| (each, way))) {
        let then = [uses, &[InTheCountry("Tow"), InTheCountry("Sink")][..]].concat();
        for heard in [true, false] {
            let case = format!("{name}, {comes:?}, heard: {heard}");
            let (mut host, mut brings) = before_a_town(comes, heard);
            let (towns, lines) = host.change(|net| {
                brings(net);
                then.iter().for_each(|&act| does(net, act));
                ["Field", "Yard"].map(|place| net.count(net.place_named(place).unwrap()))
            });
            assert_eq!(towns, [0, 0], "{case}: the town is gone");
            let (mut apart, mut brings) = before_a_town(comes, heard);
            let mut each = apart.change(|net| brings(net)).1;
            for &act in &then {
                each.extend(apart.change(|net| does(net, act)).1);
            }
            if told(lines.clone()) != told(each) {
                wrong.push(format!("{case}: not the lines of changes apart"));
            }
            let ask = json!({"id": "1", "method": "get_log", "params": {}});
            let log = parsed(host.request(&ask.to_string()));
            for (what, said) in [("the lines", parsed(lines)), ("the log", log)] {
                let named = json!(said).to_string().contains(&format!("{name:?}"));
                let numbers = names_that_are_numbers(&json!(said));
                if named != (heard || what == "the log") || !numbers.is_empty() {
                    wrong.push(format!("{case}, {what}: {numbers:?}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Of two firings that took hold at one instant, the one of the net around the port comes first,
/// in the line as in the state, whichever was first.
#[test]
fn a_line_lists_the_holders_on_both_sides_of_a_port_as_the_state_does() {
    let (inside, around) = (
        Act::InTheGarage("Watch Inside"),
        Act::InTheTown("Watch Bay"),
    );
    for acts in [[inside, around], [around, inside]] {
        told_as_it_was(&[], &[acts.to_vec()]).unwrap();
        told_as_it_was(&[], &acts.map(|act| vec![act])).unwrap();
        told_as_it_was(&acts, &[vec![Act::Launch], vec![Act::Launch]]).unwrap();
    }
}
