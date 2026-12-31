//! How the runner's words name a net inside where the library's name it by
//! its template alone or by its id, `net "NetId(9)"`: what a net waits for
//! (PROTOCOL.md §5 `waiting`), and the refusals that name the nets of a way
//! down, a net held still, or a net a factory built. A net inside is named
//! as a request addresses it (PROTOCOL.md §3): by its template and nested
//! id, `net "Ship" (nested_id 9)`, or by its nested id alone, `the net with
//! nested_id 9`; the loaded net by the name `load` gave it; and a net that
//! is not loaded by its template, `net "Ship" (not loaded)`, or as `a net
//! that is not loaded`.
//!
//! `Owner` driven directly on a clock that stands still. A firing inside
//! stays in flight between requests as a try the clock brought due, its
//! function held at a gate. Nothing sleeps or polls.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use petritype::control::Control;
use petritype::{
    BuildError, Command, Lent, Net, NetBuilder, Params, ReadArc, TakeArc, Templates, Timing,
};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, LoadError, NetEntry, Outgoing, Owner};
use serde_json::{Value, json};

use crate::gate;

use gate::{Gate, Wakes, settle};

/// The start of the clock, which stands still.
const START: &str = "2030-01-01T00:00:00.000Z";

/// What a first try declines with.
#[derive(Debug)]
struct Declined;

impl std::fmt::Display for Declined {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("declined")
    }
}

impl std::error::Error for Declined {}

// ----- the nets ---------------------------------------------------------------

/// What `build` builds, by the template `template`, which names the net,
/// where one is given, and else bare.
fn from(
    template: Option<&'static str>,
    build: impl Fn() -> Result<Net, BuildError> + Send + Sync + 'static,
) -> Result<Net, LoadError> {
    let Some(template) = template else {
        return Ok(build()?);
    };
    let mut templates = Templates::new();
    templates.register(template, move |_: &Params| build());
    Ok(templates
        .build(template, &Params::new())
        .expect("the template builds"))
}

/// A transition function that declines its first call and waits at `gate`
/// in every other, so that its second try, which the clock brings due,
/// stays in flight.
fn second_waits(gate: &Gate) -> impl Fn() -> Result<(), Declined> + Send + Sync + 'static {
    let called = AtomicBool::new(false);
    let gate = gate.clone();
    move || {
        if called.swap(true, Ordering::SeqCst) {
            gate.pass();
            Ok(())
        } else {
            Err(Declined)
        }
    }
}

/// A net whose `Inspect` takes the token of `Hold` in two tries twenty
/// seconds apart, declining the first and waiting at `gate` in the second;
/// and, where `rest`, `Rest`, inline, which waits for its launch.
fn hold(gate: &Gate, rest: bool) -> Result<Net, BuildError> {
    let mut b = NetBuilder::new();
    let hold = b.place::<u32>("Hold");
    b.seed(hold, [1]);
    let call = second_waits(gate);
    b.transition(
        "Inspect",
        (TakeArc::new(hold).named("hold"),),
        (),
        move |_: Lent<u32>| call(),
    )
    .tries(2)
    .wait_between_tries(Timing::after(Duration::from_secs(20)));
    if rest {
        let bunk = b.place::<u32>("Bunk");
        b.seed(bunk, [1]);
        b.transition(
            "Rest",
            (TakeArc::new(bunk).named("bunk"),),
            (),
            |_: Lent<u32>| {},
        )
        .inline()
        .waits_for_launch();
    }
    b.build()
}

/// A net whose place `place` has a token that carries `inner`.
fn carrying(place: &str, inner: Net) -> Result<Net, BuildError> {
    let mut b = NetBuilder::new();
    let place = b.place_nested::<Net>(place);
    b.seed(place, [inner]);
    let mut net = b.build()?;
    net.had_its_turn();
    Ok(net)
}

/// `Yard`, whose token carries `ship`, and `Unload`, which would take it.
fn yard(ship: Net) -> Result<Net, BuildError> {
    let mut b = NetBuilder::new();
    let yard = b.place_nested::<Net>("Yard");
    b.seed(yard, [ship]);
    b.transition(
        "Unload",
        (TakeArc::new(yard).named("ship"),),
        (),
        |_: Lent<Net>| {},
    )
    .inline();
    let mut net = b.build()?;
    net.had_its_turn();
    Ok(net)
}

/// `Quay`, a subnet place whose net's port `Dock` has a token that carries
/// `ship`, and `Unload`, which would take it through the port.
fn quay(ship: Net) -> Result<Net, BuildError> {
    let mut quay = NetBuilder::new();
    let dock = quay.place_nested::<Net>("Dock");
    quay.port(dock);
    quay.seed(dock, [ship]);
    let mut b = NetBuilder::new();
    let seat = b.subnet_place("Quay", quay.build()?);
    let window = b.port_of::<Net>(seat, "Dock");
    b.transition(
        "Unload",
        (TakeArc::new(window).named("ship"),),
        (),
        |_: Lent<Net>| {},
    )
    .inline();
    let mut net = b.build()?;
    net.had_its_turn();
    Ok(net)
}

/// A subnet's net: its port `Inbox` holds a letter that its `Peek` reads in
/// two tries twenty seconds apart, declining the first and waiting at
/// `gate` in the second.
fn desk(gate: &Gate) -> Result<Net, BuildError> {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    b.port(inbox);
    b.seed(inbox, [1]);
    let call = second_waits(gate);
    b.transition(
        "Peek",
        (ReadArc::new(inbox).named("letter"),),
        (),
        move |_: &u32| call(),
    )
    .tries(2)
    .wait_between_tries(Timing::after(Duration::from_secs(20)));
    b.build()
}

/// `Desk`, a subnet place holding `desk`; `Grab`, which would take the
/// letter at its port `Inbox`; and `clear`, a control that removes it.
fn office(desk: Net) -> Result<Net, BuildError> {
    let mut b = NetBuilder::new();
    let seat = b.subnet_place("Desk", desk);
    let window = b.port_of::<u32>(seat, "Inbox");
    b.transition(
        "Grab",
        (TakeArc::new(window).named("letter"),),
        (),
        |_: Lent<u32>| {},
    )
    .inline();
    b.control(Control::button("clear", "Clear", move |_, net: &Net| {
        let (letter, _) = net
            .tokens(window.id())
            .next()
            .ok_or_else(|| "no letter".to_owned())?;
        Ok(Some(Command::remove(window, letter)))
    }));
    let mut net = b.build()?;
    net.had_its_turn();
    Ok(net)
}

/// A subnet's net: `Desk`, a subnet place holding `desk`, and `Grab`,
/// which would take the letter at its port `Inbox`.
fn floor_with(desk: Net) -> Result<Net, BuildError> {
    let mut b = NetBuilder::new();
    let seat = b.subnet_place("Desk", desk);
    let window = b.port_of::<u32>(seat, "Inbox");
    b.transition(
        "Grab",
        (TakeArc::new(window).named("letter"),),
        (),
        |_: Lent<u32>| {},
    )
    .inline();
    let mut net = b.build()?;
    net.had_its_turn();
    Ok(net)
}

/// A subnet's net: `Desk`, a driven subnet place whose net's port `Inbox`
/// holds a letter its `File` would take, and `Glance`, which reads the
/// letter through the port and waits for its launch.
fn floor() -> Result<Net, BuildError> {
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
    let seat = b.subnet_place("Desk", desk.build()?);
    b.autonomous(seat, false);
    let window = b.port_of::<u32>(seat, "Inbox");
    b.transition(
        "Glance",
        (ReadArc::new(window).named("letter"),),
        (),
        |_: &u32| {},
    )
    .inline()
    .waits_for_launch();
    let mut net = b.build()?;
    net.had_its_turn();
    Ok(net)
}

/// `Floor`, a subnet place holding `floor`.
fn building(floor: Net) -> Result<Net, BuildError> {
    let mut b = NetBuilder::new();
    b.subnet_place("Floor", floor);
    let mut net = b.build()?;
    net.had_its_turn();
    Ok(net)
}

/// A net whose `Ring` is timed ten seconds on.
fn ring() -> Result<Net, BuildError> {
    let mut b = NetBuilder::new();
    let bell = b.place::<u32>("Bell");
    b.seed(bell, [1]);
    b.transition(
        "Ring",
        (TakeArc::new(bell).named("bell"),),
        (),
        |_: Lent<u32>| {},
    )
    .inline()
    .timing(Timing::after(Duration::from_secs(10)));
    b.build()
}

/// A yard whose ship, built by `template` where one is given, has a firing
/// of its `Inspect`, which waits for its launch, reserved as the factory
/// hands the net back.
fn reserved_yard(template: Option<&'static str>) -> Result<Net, LoadError> {
    let ship = from(template, || {
        let mut b = NetBuilder::new();
        let hold = b.place::<u32>("Hold");
        b.seed(hold, [1]);
        b.transition(
            "Inspect",
            (TakeArc::new(hold).named("hold"),),
            (),
            |_: Lent<u32>| {},
        )
        .inline()
        .waits_for_launch();
        b.build()
    })?;
    let mut net = yard(ship)?;
    let place = net.place_named("Yard").expect("Yard");
    let (token, _) = net.tokens(place).next().expect("a ship");
    net.nested_scope(place, token, |nets| {
        let ship = &mut *nets[0].1;
        let inspect = ship.transition_named("Inspect").expect("Inspect");
        ship.fire(inspect).expect("Inspect fires").expect("named")
    })
    .expect("the ship's net");
    Ok(net)
}

/// A keeper's net: `Rooms`, whose token carries a room, built by `template`
/// where one is given, whose `Watch` takes the lamp in two tries twenty
/// seconds apart, declining the first and waiting at `gate` in the second,
/// thirty seconds by the net's clock its deadline; and `Rest`, inline,
/// which waits for its launch.
fn keeper(gate: &Gate, template: Option<&'static str>) -> Result<Net, LoadError> {
    let held = gate.clone();
    let room = from(template, move || {
        let call = second_waits(&held);
        let mut b = NetBuilder::new();
        let lamp = b.place::<u32>("Lamp");
        b.seed(lamp, [1]);
        b.transition(
            "Watch",
            (TakeArc::new(lamp).named("lamp"),),
            (),
            move |_: Lent<u32>| call(),
        )
        .tries(2)
        .wait_between_tries(Timing::after(Duration::from_secs(20)))
        .net_time_deadline(Timing::after(Duration::from_secs(30)));
        b.build()
    })?;
    let mut b = NetBuilder::new();
    let rooms = b.place_nested::<Net>("Rooms");
    b.seed(rooms, [room]);
    let bunk = b.place::<u32>("Bunk");
    b.seed(bunk, [1]);
    b.transition(
        "Rest",
        (TakeArc::new(bunk).named("bunk"),),
        (),
        |_: Lent<u32>| {},
    )
    .inline()
    .waits_for_launch();
    let mut net = b.build()?;
    net.had_its_turn();
    Ok(net)
}

/// Where the yard of a net held still is, and so the net around its ship:
/// the loaded net, or a net inside, carried at `Berths`, built by the
/// template given or bare.
#[derive(Debug, Clone, Copy)]
enum Around {
    Loaded,
    Inside(Option<&'static str>),
}

/// The nets the tests load, each in its named and its bare forms, every
/// function that waits waiting at `gate`.
fn entries(gate: &Gate) -> Vec<NetEntry> {
    let mut entries = Vec::new();
    for (name, (ship, deeper)) in [
        ("yard", (None, None)),
        ("yard-ship", (Some("Ship"), None)),
        ("yard-crate", (None, Some(None))),
        ("yard-ship-crate", (Some("Ship"), Some(Some("Crate")))),
        ("quay-crate", (None, Some(None))),
        ("quay-ship-crate", (Some("Ship"), Some(Some("Crate")))),
    ] {
        let held = gate.clone();
        entries.push(NetEntry::new(name, move |_: &Params| {
            let ship = match deeper {
                None => {
                    let held = held.clone();
                    from(ship, move || hold(&held, false))?
                }
                Some(crate_template) => {
                    let held = held.clone();
                    let crate_net = from(crate_template, move || hold(&held, false))?;
                    let crate_net = Mutex::new(Some(crate_net));
                    from(ship, move || {
                        carrying("Crates", crate_net.lock().unwrap().take().expect("once"))
                    })?
                }
            };
            Ok(if name.starts_with("quay") {
                quay(ship)?
            } else {
                yard(ship)?
            })
        }));
    }
    for (name, around, ship) in [
        ("held", Around::Loaded, None),
        (
            "held-harbour",
            Around::Inside(Some("Harbour")),
            Some("Ship"),
        ),
        ("held-bare", Around::Inside(None), None),
    ] {
        let held = gate.clone();
        entries.push(NetEntry::new(name, move |_: &Params| {
            let held = held.clone();
            let ship = from(ship, move || hold(&held, true))?;
            let ship = Mutex::new(Some(ship));
            let build = move || yard(ship.lock().unwrap().take().expect("once"));
            Ok(match around {
                Around::Loaded => build()?,
                Around::Inside(template) => carrying("Berths", from(template, build)?)?,
            })
        }));
    }
    for (name, template) in [("office", None), ("office-desk", Some("Desk"))] {
        let held = gate.clone();
        entries.push(NetEntry::new(name, move |_: &Params| {
            let held = held.clone();
            Ok(office(from(template, move || desk(&held))?)?)
        }));
    }
    for (name, template) in [("floors", None), ("floors-desk", Some("Desk"))] {
        let held = gate.clone();
        entries.push(NetEntry::new(name, move |_: &Params| {
            let held = held.clone();
            let floor = floor_with(from(template, move || desk(&held))?)?;
            Ok(building(floor)?)
        }));
    }
    for (name, template) in [("building", None), ("building-floor", Some("Floor"))] {
        entries.push(NetEntry::new(name, move |_: &Params| {
            Ok(building(from(template, floor)?)?)
        }));
    }
    for (name, (till, deeper)) in [
        ("tills", (None, None)),
        ("tills-till", (Some("Till"), None)),
        ("tills-mall", (None, Some(None))),
        ("tills-mall-till", (Some("Till"), Some(Some("Mall")))),
    ] {
        entries.push(NetEntry::new(name, move |_: &Params| {
            let till = from(till, ring)?;
            let till = match deeper {
                None => till,
                Some(mall) => {
                    let till = Mutex::new(Some(till));
                    from(mall, move || {
                        carrying("Shops", till.lock().unwrap().take().expect("once"))
                    })?
                }
            };
            Ok(carrying("Tills", till)?)
        }));
    }
    for (name, template) in [("lighthouse", None), ("lighthouse-room", Some("Room"))] {
        let held = gate.clone();
        entries.push(NetEntry::new(name, move |_: &Params| {
            Ok(carrying("Tower", keeper(&held, template)?)?)
        }));
    }
    for (name, template) in [("reserved", None), ("reserved-ship", Some("Ship"))] {
        entries.push(NetEntry::new(name, move |_: &Params| {
            reserved_yard(template)
        }));
    }
    entries
}

// ----- the harness -------------------------------------------------------------

/// An owner over [`entries`], ids `"1"`, `"2"`, ... in order, every tick
/// asked for given, and each return of a transition function heard by the
/// test itself.
struct H {
    owner: Owner,
    wakes: Wakes,
    next: u64,
}

impl H {
    fn new(gate: &Gate) -> H {
        let mut owner = Owner::new(entries(gate), Default::default(), Duration::from_secs(30));
        let wakes = Wakes::of(&mut owner);
        H {
            owner,
            wakes,
            next: 0,
        }
    }

    /// `net` loaded on a clock that stands still at [`START`].
    fn loaded(gate: &Gate, net: &str) -> H {
        let mut h = H::new(gate);
        h.result(
            "load",
            json!({"net": net, "threads": 4,
                   "clock": {"kind": "simulated", "start": START}}),
        );
        h
    }

    fn raw(&mut self, input: Input) -> Vec<Value> {
        settle(&mut self.owner, &self.wakes, input, false)
            .into_iter()
            .filter_map(|outgoing| match outgoing {
                Outgoing::Line(line) => Some(serde_json::from_str(&line).unwrap()),
                Outgoing::Exit => None,
            })
            .collect()
    }

    fn send(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.next += 1;
        self.raw(Input::Request(Request {
            id: self.next.to_string(),
            method: method.into(),
            params,
        }))
    }

    fn result(&mut self, method: &str, params: Value) -> Value {
        let lines = self.send(method, params);
        let last = lines.last().unwrap();
        assert!(last.get("result").is_some(), "{method}: {lines:#?}");
        last["result"].clone()
    }

    /// The error an answer to `method` with `params` gives: its code and
    /// its message.
    fn refused(&mut self, method: &str, params: Value) -> (String, String) {
        let lines = self.send(method, params);
        let error = &lines.last().unwrap()["error"];
        assert!(error.is_object(), "{method}: {lines:#?}");
        (
            error["code"].as_str().unwrap().to_owned(),
            error["message"].as_str().unwrap().to_owned(),
        )
    }

    /// An unnamed `fire`: one deep step, which comes to the first try of a
    /// transition function inside, which declines it on a thread within
    /// the request.
    fn first_try_declined(&mut self) {
        self.result("fire", json!({}));
        self.wakes.take(1);
    }

    /// The clock moved on to the second try of the function that declined
    /// its first, which the next tick launches, and which waits at the
    /// gate.
    fn second_try_launched(&mut self) {
        self.result("advance", json!({}));
        let woken = self.raw(Input::Tick);
        assert!(
            woken.iter().any(|line| line["method"] == "nested"
                && line["params"]["event"]["method"] == "try_launched"),
            "{woken:#?}"
        );
    }

    /// [`first_try_declined`](H::first_try_declined), then
    /// [`second_try_launched`](H::second_try_launched).
    fn second_try_in_flight(&mut self) {
        self.first_try_declined();
        self.second_try_launched();
    }

    /// Lets the function held at `gate` go and lands its firing.
    fn let_go(&mut self, gate: &Gate) {
        self.wakes.all_taken();
        gate.open();
        self.wakes.take(1);
        self.raw(Input::Returned);
    }
}

/// The inner net in a `get_state` answer: the first net of the first token
/// of `place`, or a subnet place's subnet, with its nested id, after
/// checking that its template is `template`.
fn nested_id(state: &Value, place: &str, template: Option<&str>) -> String {
    let entry = &state["marking"]["places"][place];
    let net = match entry.get("subnet") {
        Some(subnet) => subnet,
        None => &entry["tokens"][0]["nets"][0],
    };
    assert_eq!(net["template"].as_str(), template, "{net:#}");
    net["nested_id"].as_str().expect("a nested id").to_owned()
}

/// A net inside, as the wire names it (PROTOCOL.md §3): by its template and
/// nested id, or by its nested id alone where no template built it.
fn named(template: Option<&str>, nested_id: &str) -> String {
    match template {
        Some(template) => format!("net {template:?} (nested_id {nested_id})"),
        None => format!("the net with nested_id {nested_id}"),
    }
}

// ----- the library's sentences, each net as given -----------------------------------

/// Who holds the ship `Unload` would take at `place`, and why it waits.
fn carrier_busy(net: &str, place: &str) -> String {
    format!(
        "a firing of transition \"Inspect\" is in flight in {net}, which a token it would take \
         at {place} carries, until it lands, and a token whose net, at any depth, has a firing \
         in flight is taken only by an arc that only passes its tokens on, of a transition that \
         has one try and does not wait for its launch. Fire it again once that firing has landed"
    )
}

/// Who holds the letter a transition would take, `firing` naming the
/// firing that reads it.
fn read_by(transition: &str, firing: &str) -> String {
    format!(
        "transition {transition:?} waits for a free token: {firing} reads a token it would take, \
         until it lands, and a firing that takes a token needs it alone, and one being read is \
         held, shared, until its firing lands. Fire it again once that firing has landed"
    )
}

// ----- what a net waits for -------------------------------------------------------

/// A transition that waits for a token whose net has a firing in flight
/// names that net, and the net that carries it where the firing is deeper:
/// by template and nested id, or by nested id alone; the token at a place
/// of its net or at a subnet's port.
#[test]
fn a_carrier_s_nets_are_named_by_template_and_nested_id_or_by_nested_id_alone() {
    for (net, ship, crate_template) in [
        ("yard", None, None),
        ("yard-ship", Some("Ship"), None),
        ("yard-crate", None, Some(None)),
        ("yard-ship-crate", Some("Ship"), Some(Some("Crate"))),
        ("quay-crate", None, Some(None)),
        ("quay-ship-crate", Some("Ship"), Some(Some("Crate"))),
    ] {
        let gate = Gate::new();
        let mut h = H::loaded(&gate, net);
        let mut state = h.result("get_state", json!({}));
        let at_quay = net.starts_with("quay");
        // The waiting names the place as its arc reaches it, the refusal by
        // its name.
        let (waits_at, refused_at) = if at_quay {
            let quay = nested_id(&state, "Quay", None);
            state = h.result("get_state", json!({"nested_id": quay}));
            ("port \"Dock\" of subnet place \"Quay\"", "place \"Dock\"")
        } else {
            ("place \"Yard\"", "place \"Yard\"")
        };
        let ship_id = nested_id(&state, if at_quay { "Dock" } else { "Yard" }, ship);
        let busy = match crate_template {
            None => named(ship, &ship_id),
            Some(template) => {
                let aboard = h.result("get_state", json!({"nested_id": ship_id}));
                let crate_id = nested_id(&aboard, "Crates", template);
                format!(
                    "{}, a net inside {}",
                    named(template, &crate_id),
                    named(ship, &ship_id)
                )
            }
        };
        h.second_try_in_flight();
        let waiting = &h.result("get_state", json!({}))["waiting"];
        assert_eq!(waiting["kind"], "free_token", "{net}: {waiting:#}");
        assert_eq!(
            waiting["words"],
            format!(
                "transition \"Unload\" waits for a free token: {}",
                carrier_busy(&busy, waits_at)
            ),
            "{net}"
        );
        // A named `fire` is refused in the same words.
        assert_eq!(
            h.refused("fire", json!({"transition": "Unload"})),
            (
                "carrier_busy".to_owned(),
                format!(
                    "firing \"Unload\" by name is refused: transition \"Unload\" waits for a \
                     free token: {}",
                    carrier_busy(&busy, refused_at)
                )
            ),
            "{net}"
        );
        h.let_go(&gate);
    }
}

/// A token at a port that a firing of the subnet reads is told with that
/// firing, named with its net, the subnet; a named `fire` that would take
/// it, and a control's removal of it, are refused naming the subnet.
#[test]
fn a_reader_across_a_port_is_named_with_its_net() {
    for (net, template) in [("office", None), ("office-desk", Some("Desk"))] {
        let gate = Gate::new();
        let mut h = H::loaded(&gate, net);
        let state = h.result("get_state", json!({}));
        let desk = named(template, &nested_id(&state, "Desk", template));
        h.second_try_in_flight();
        let waiting = &h.result("get_state", json!({}))["waiting"];
        assert_eq!(waiting["kind"], "free_token", "{net}: {waiting:#}");
        assert_eq!(
            waiting["words"],
            read_by(
                "Grab",
                &format!("firing 1 of transition \"Peek\" of {desk}")
            ),
            "{net}"
        );
        assert_eq!(
            h.refused("fire", json!({"transition": "Grab"})),
            (
                "tokens_being_read".to_owned(),
                format!(
                    "firing \"Grab\" by name is refused: transition \"Grab\" waits for a free \
                     token: firing 1 of transition \"Peek\" in {desk}, the subnet of place \
                     \"Desk\", reads a token it would take, until it lands, and a firing that \
                     takes a token needs it alone, and one being read is held, shared, until its \
                     firing lands. Fire it again once that firing has landed"
                )
            ),
            "{net}"
        );
        // The place by its name alone and the token by its number, as the
        // wire carries it.
        assert_eq!(
            h.refused("press", json!({"control": "clear"})),
            (
                "tokens_being_read".to_owned(),
                format!(
                    "cannot remove a token from place \"Inbox\": token 0 is being read by the \
                     firing of transition \"Peek\" in {desk}, the subnet of place \"Desk\", until \
                     its firing lands"
                )
            ),
            "{net}"
        );
        h.let_go(&gate);
    }
}

/// A subnet that a firing of the net around holds at its port is told with
/// that firing, named with its net: an inner net by template and nested id or
/// by nested id alone. The loaded net around is named by the
/// name `load` gave it (`the_wire_tells_what_a_net_waits_for.rs`).
#[test]
fn a_holder_in_the_net_around_a_subnet_is_named_with_its_net() {
    for (net, template) in [("building", None), ("building-floor", Some("Floor"))] {
        let gate = Gate::new();
        let mut h = H::loaded(&gate, net);
        let state = h.result("get_state", json!({}));
        let floor = named(template, &nested_id(&state, "Floor", template));
        let reserved = h.send("fire", json!({}));
        assert!(
            reserved.iter().any(|line| line["method"] == "nested"
                && line["params"]["event"]["method"] == "reserved"),
            "{net}: {reserved:#?}"
        );
        let desk = h.result(
            "get_state",
            json!({"path": [{"place": "Floor"}, {"place": "Desk"}]}),
        );
        assert_eq!(desk["waiting"]["kind"], "held", "{net}: {desk:#}");
        assert_eq!(
            desk["waiting"]["words"],
            format!(
                "the net has something enabled and is held by firing 1 of transition \"Glance\" \
                 of {floor}, until it lands or is cancelled"
            ),
            "{net}"
        );
    }
}

/// A token at a port two subnets down, at the window the floor has for its
/// desk's port, which a firing of the desk reads, is told with that firing
/// of the desk, named as a request addresses it, whether the state asked is
/// the loaded net's or the floor's: one border from the floor's `Grab`,
/// since a window is never a port.
#[test]
fn a_reader_across_a_port_two_subnets_down_is_named_with_its_own_subnet() {
    for (net, template) in [("floors", None), ("floors-desk", Some("Desk"))] {
        let gate = Gate::new();
        let mut h = H::loaded(&gate, net);
        let floor = nested_id(&h.result("get_state", json!({})), "Floor", None);
        let desk_id = nested_id(
            &h.result("get_state", json!({"nested_id": floor})),
            "Desk",
            template,
        );
        let desk = named(template, &desk_id);
        h.second_try_in_flight();
        let who = read_by(
            "Grab",
            &format!("firing 1 of transition \"Peek\" of {desk}"),
        );
        for (asked, words) in [
            (
                json!({}),
                format!("{who} (in the net of the subnet place \"Floor\")"),
            ),
            (json!({"nested_id": floor}), who.clone()),
        ] {
            let waiting = &h.result("get_state", asked.clone())["waiting"];
            assert_eq!(waiting["kind"], "free_token", "{net} {asked}: {waiting:#}");
            assert_eq!(
                (&waiting["path"], &waiting["nested_id"]),
                (&json!([{"place": "Floor"}]), &json!(floor)),
                "{net} {asked}"
            );
            assert_eq!(
                (
                    &waiting["holder"]["path"],
                    &waiting["holder"]["nested_id"],
                    &waiting["holder"]["transition"],
                    &waiting["holder"]["state"]
                ),
                (
                    &json!([{"place": "Floor"}, {"place": "Desk"}]),
                    &json!(desk_id),
                    &json!("Peek"),
                    &json!("reads")
                ),
                "{net} {asked}"
            );
            assert_eq!(waiting["words"], words, "{net} {asked}");
        }
        h.let_go(&gate);
    }
}

// ----- refusals -------------------------------------------------------------------

/// A launch in a net held still names the net of the transition that holds
/// it: the loaded net by the name `load` gave it, and a net inside by
/// template and nested id or by nested id alone.
#[test]
fn a_launch_in_a_net_held_still_names_the_net_around_it() {
    for (net, around) in [
        ("held", Around::Loaded),
        ("held-harbour", Around::Inside(Some("Harbour"))),
        ("held-bare", Around::Inside(None)),
    ] {
        let gate = Gate::new();
        let mut h = H::loaded(&gate, net);
        let state = h.result("get_state", json!({}));
        let (around, yard) = match around {
            Around::Loaded => ("net \"held\"".to_owned(), state),
            Around::Inside(template) => {
                let yard_id = nested_id(&state, "Berths", template);
                let yard = h.result("get_state", json!({"nested_id": yard_id}));
                (named(template, &yard_id), yard)
            }
        };
        let ship = yard["marking"]["places"]["Yard"]["tokens"][0]["nets"][0]["nested_id"].clone();
        // `Inspect` between tries, then `Rest` reserved, then `Inspect`'s
        // second try in flight; a choice then finds `Unload` firable and
        // waiting for the ship, and holds the ship's net still.
        h.first_try_declined();
        let reserved = h.send("fire", json!({}));
        assert!(
            reserved.iter().any(|line| line["method"] == "nested"
                && line["params"]["event"]["method"] == "reserved"),
            "{net}: {reserved:#?}"
        );
        h.second_try_launched();
        h.result("fire", json!({}));
        assert_eq!(
            h.refused("launch", json!({"nested_id": ship, "transition": "Rest"})),
            (
                "net_held".to_owned(),
                format!(
                    "launching \"Rest\" is refused: the net is held still, since transition \
                     \"Unload\" of {around} is firable and waits; it launches nothing until that \
                     transition has its turn in its net, is no longer firable or waits only for \
                     firings reserved or between tries"
                )
            ),
            "{net}"
        );
        h.let_go(&gate);
    }
}

/// An advance past a transition due in a net inside names that net, and
/// the net that carries it where the transition is deeper.
#[test]
fn an_advance_refused_names_the_net_a_transition_due_is_in() {
    for (net, till, mall) in [
        ("tills", None, None),
        ("tills-till", Some("Till"), None),
        ("tills-mall", None, Some(None)),
        ("tills-mall-till", Some("Till"), Some(Some("Mall"))),
    ] {
        let gate = Gate::new();
        let mut h = H::loaded(&gate, net);
        let state = h.result("get_state", json!({}));
        let where_ = match mall {
            None => named(till, &nested_id(&state, "Tills", till)),
            Some(template) => {
                let mall_id = nested_id(&state, "Tills", template);
                let shops = h.result("get_state", json!({"nested_id": mall_id}));
                format!(
                    "{}, a net inside {}",
                    named(till, &nested_id(&shops, "Shops", till)),
                    named(template, &mall_id)
                )
            }
        };
        assert_eq!(
            h.refused("advance", json!({"to": "2030-01-01T00:00:20.000Z"})),
            (
                "due_first".to_owned(),
                format!(
                    "the clock stands still, and transition \"Ring\" in {where_}, which token 0 \
                     at place \"Tills\" carries, is due to fire at 2030-01-01T00:00:10.000Z, \
                     before the instant asked: advance to that first, and it happens when its net \
                     next chooses"
                )
            ),
            "{net}"
        );
    }
}

/// A launch addressed to a net inside, refused while a function abandoned
/// in a net inside that one has not returned, names that function's net,
/// with the way to it, as a request addresses it: the function is inside
/// the net asked, not around it.
#[test]
fn a_launch_inside_refused_for_a_function_abandoned_deeper_names_its_net() {
    for (net, template) in [("lighthouse", None), ("lighthouse-room", Some("Room"))] {
        let gate = Gate::new();
        let mut h = H::loaded(&gate, net);
        let keeper = nested_id(&h.result("get_state", json!({})), "Tower", None);
        let rooms = h.result("get_state", json!({"nested_id": keeper}));
        let room = named(template, &nested_id(&rooms, "Rooms", template));
        // `Watch`'s second try in the room, its function held at the gate;
        // the clock moved on to its deadline fails it there, and its
        // function runs on, abandoned.
        h.second_try_in_flight();
        gate.arrivals(1);
        h.result("advance", json!({}));
        let woken = h.raw(Input::Tick);
        assert!(
            woken.iter().any(|line| line["method"] == "nested"
                && line["params"]["event"]["method"] == "failed"
                && line["params"]["event"]["params"]["abandoned"] == true),
            "{net}: {woken:#?}"
        );
        assert_eq!(
            h.refused("launch", json!({"nested_id": keeper, "transition": "Rest"})),
            (
                "function_still_running".to_owned(),
                format!(
                    "launching \"Rest\" is refused: the function of firing 1 of transition \"Watch\" in {room}, which token 0 at place \
                     \"Rooms\" carries, has not returned, and neither its net, the nets around it nor the nets inside them launch anything until it returns: it was abandoned when its firing passed \
                     its deadline"
                )
            ),
            "{net}"
        );
        h.let_go(&gate);
    }
}

/// A net a factory hands back with a firing reserved inside it is refused
/// its clock naming the net inside as a net that is not loaded.
#[test]
fn a_factory_s_net_with_a_firing_reserved_inside_is_named_as_not_loaded() {
    for (net, ship) in [
        ("reserved", "a net that is not loaded"),
        ("reserved-ship", "net \"Ship\" (not loaded)"),
    ] {
        let mut h = H::new(&Gate::new());
        assert_eq!(
            h.refused(
                "load",
                json!({"net": net, "threads": 4,
                       "clock": {"kind": "simulated", "start": START}})
            ),
            (
                "invalid_params".to_owned(),
                format!(
                    "a firing of the net is reserved, in flight or between tries (transition \"Inspect\" is \
                     reserved in {ship}, which token 0 at place \"Yard\" carries), and a clock is \
                     given only to a net at rest"
                )
            ),
            "{net}"
        );
    }
}
