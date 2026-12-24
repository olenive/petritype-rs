//! Encapsulated nets on the wire (PROTOCOL.md §3, §5.1, §6.4, §12; DESIGN
//! §6.9), `Owner` driven directly with a fixed clock: `inject` answers
//! `encapsulated_net` at a place of an encapsulated net that is not one of
//! its ports, at the top level and by path, and lands at a port and in a net
//! declared exposed, whose topology says `exposed: true`; inside an
//! encapsulated net it answers `encapsulated_net` at any place of the nets
//! inside, by path and by nested id alike, and a transition function's
//! write at a port its arc does not name fails its firing; its message
//! names each net as the wire does; and the `post-office` conformance net,
//! firing by firing, as the nineteenth shared recorded fixture goes.

use std::time::Duration;

use std::time::SystemTime;

use petritype::{
    Clock, Guard, Lent, ManualTime, Net, NetBuilder, NetError, Params, PassOn, Stepping, TakeArc,
    Templates,
};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, LoadError, NetEntry, Outgoing, Owner};
use serde_json::{Value, json};

#[path = "common/gate.rs"]
#[allow(dead_code)]
mod gate;

use gate::{Gate, Wakes, settle};

#[path = "../examples/parcel_runner/nets.rs"]
#[allow(dead_code)]
mod nets;

// ----- the harness -------------------------------------------------------------

/// An owner over some nets: ids `"1"`, `"2"`, ... in order, and each
/// request followed while a firing is in flight, each transition function's
/// return fed as the owner's wake tells it.
struct H {
    owner: Owner,
    wakes: Wakes,
    next: u64,
}

impl H {
    fn loaded(nets: Vec<NetEntry>, net: &str) -> H {
        let mut owner = Owner::new(nets, Default::default(), Duration::from_secs(30));
        let wakes = Wakes::of(&mut owner);
        let mut h = H {
            owner,
            wakes,
            next: 0,
        };
        let lines = h.send("load", json!({"net": net, "threads": 4}));
        assert_eq!(
            lines.last().unwrap()["result"]["status"],
            "loaded",
            "{lines:#?}"
        );
        h
    }

    fn feed(&mut self, input: Input) -> Vec<Value> {
        self.lines_of(input, true)
    }

    /// [`feed`](H::feed), following no function: a test that holds one at
    /// its gate hears its return itself.
    fn feed_only(&mut self, input: Input) -> Vec<Value> {
        self.lines_of(input, false)
    }

    /// [`send`](H::send), following no function.
    fn send_only(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.next += 1;
        self.feed_only(Input::Request(Request {
            id: self.next.to_string(),
            method: method.into(),
            params,
        }))
    }

    fn lines_of(&mut self, input: Input, follow: bool) -> Vec<Value> {
        settle(&mut self.owner, &self.wakes, input, follow)
            .into_iter()
            .filter_map(|outgoing| match outgoing {
                Outgoing::Line(line) => Some(serde_json::from_str(&line).unwrap()),
                Outgoing::Exit => None,
            })
            .collect()
    }

    fn send(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.next += 1;
        self.feed(Input::Request(Request {
            id: self.next.to_string(),
            method: method.into(),
            params,
        }))
    }

    fn result(&mut self, method: &str, params: Value) -> Value {
        let lines = self.send(method, params);
        let last = lines.last().cloned().expect("a response");
        assert!(last.get("result").is_some(), "{method}: {lines:#?}");
        last["result"].clone()
    }

    /// The error a request was answered with, and the lines before it.
    fn error(&mut self, method: &str, params: Value) -> (Value, Vec<Value>) {
        let mut lines = self.send(method, params);
        let last = lines.pop().expect("a response");
        assert!(last.get("error").is_some(), "{method}: {last:#?}");
        (last["error"].clone(), lines)
    }
}

/// The names of the tokens of `place` in a state's marking.
fn labels(state: &Value, place: &str) -> Vec<String> {
    state["marking"]["places"][place]["tokens"]
        .as_array()
        .unwrap_or_else(|| panic!("{place} in {state:#}"))
        .iter()
        .map(|token| token["label"].as_str().expect("a label").to_owned())
        .collect()
}

// ----- the top level -----------------------------------------------------------

/// An encapsulated net at the top level: `Inbox`, its port, and `Ledger`; and a
/// subnet place `Level`, an encapsulated level whose `Lobby` is its port.
fn desk(_: &petritype_runner::Params) -> Result<Net, LoadError> {
    let mut level = NetBuilder::new();
    let lobby = level.place::<String>("Lobby");
    level.serializable(lobby);
    level.port(lobby);
    let level = level.build()?;
    let mut b = NetBuilder::new();
    let inbox = b.place::<String>("Inbox");
    let ledger = b.place::<String>("Ledger");
    b.serializable(inbox);
    b.serializable(ledger);
    b.port(inbox);
    let level = b.subnet_place("Level", level);
    let lobby = b.port_of::<String>(level, "Lobby");
    b.transition(
        "File",
        (TakeArc::new(inbox).named("inbox"),),
        (ledger.named("ledger").passing_on("inbox"),),
        |letter: Lent<String>| (letter.pass_on(),),
    )
    .guard(Guard::function("never", ("inbox",), |_: &String| false));
    let _ = lobby;
    Ok(b.build()?)
}

/// The same desk, declared exposed.
fn exposed_desk(params: &petritype_runner::Params) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let inbox = b.place::<String>("Inbox");
    let ledger = b.place::<String>("Ledger");
    b.serializable(inbox);
    b.serializable(ledger);
    b.port(inbox);
    b.exposed();
    let _ = params;
    Ok(b.build()?)
}

fn desks() -> Vec<NetEntry> {
    vec![
        NetEntry::new("desk", desk),
        NetEntry::new("exposed-desk", exposed_desk),
    ]
}

#[test]
fn an_inject_at_the_top_level_lands_at_a_port_and_is_encapsulated_net_anywhere_else() {
    let mut h = H::loaded(desks(), "desk");
    let landed = h.result("inject", json!({"place": "Inbox", "token": "Dear Ada"}));
    assert_eq!(landed["status"], "injected");

    let before = h.result("get_state", json!({}))["marking_stamp"].clone();
    let (error, lines) = h.error("inject", json!({"place": "Ledger", "token": "IOU"}));
    assert_eq!(error["code"], "encapsulated_net");
    let message = error["message"].as_str().expect("a message");
    assert!(
        message.contains("\"Ledger\"") && message.contains("declare the net exposed"),
        "{message}"
    );
    assert!(lines.is_empty(), "nothing was told: {lines:#?}");

    // A window of an encapsulated net is a place of that net, and never its port.
    let (error, _) = h.error(
        "inject",
        json!({"place": "Level", "port": "Lobby", "token": "Bram"}),
    );
    assert_eq!(error["code"], "encapsulated_net");

    let state = h.result("get_state", json!({}));
    assert_eq!(state["marking_stamp"], before, "nothing changed");
    assert_eq!(labels(&state, "Ledger"), Vec::<String>::new());
    assert!(
        state["topology"].get("exposed").is_none(),
        "an encapsulated net writes no exposed"
    );
    assert_eq!(
        state["topology"]["places"][0]["port"], true,
        "Inbox, its port, where a write from outside lands"
    );
}

#[test]
fn an_inject_into_a_net_declared_exposed_lands_anywhere_and_its_topology_says_so() {
    let mut h = H::loaded(desks(), "exposed-desk");
    let landed = h.result("inject", json!({"place": "Ledger", "token": "IOU"}));
    assert_eq!(landed["status"], "injected");
    let state = h.result("get_state", json!({}));
    assert_eq!(state["topology"]["exposed"], true);
    assert_eq!(labels(&state, "Ledger"), ["\"IOU\""]);
}

#[test]
fn an_inject_by_path_into_a_subnet_is_held_to_its_ports() {
    // The world of `levels` declared exposed, so that the subnet's own rule
    // is what holds the inject; each level is encapsulated.
    let levels = vec![NetEntry::new("exposed-levels", nets::exposed_levels)];
    let mut h = H::loaded(levels, "exposed-levels");
    let level = json!([{"place": "Level 1"}]);
    let landed = h.result(
        "inject",
        json!({"place": "Lobby", "path": level, "token": {"name": "Bram", "xp": 0, "fought": false}}),
    );
    assert_eq!(landed["status"], "injected");
    let (error, _) = h.error(
        "inject",
        json!({"place": "Arena", "path": level, "token": {"name": "Cato", "xp": 0, "fought": false}}),
    );
    assert_eq!(error["code"], "encapsulated_net");
    let inside = h.result("get_state", json!({ "path": level }));
    assert!(inside["topology"].get("exposed").is_none());
    assert_eq!(inside["marking"]["places"]["Arena"]["count"], 0);
}

// ----- an encapsulated net shields the nets inside it ----------------------------

/// The template `Post`: `Inbox`, its port, and `Ledger`, both of strings
/// and serializable, and no transitions.
fn post_templates() -> Templates {
    let mut templates = Templates::new();
    templates.register("Post", |_: &Params| {
        let mut b = NetBuilder::new();
        let inbox = b.place::<String>("Inbox");
        let ledger = b.place::<String>("Ledger");
        b.serializable(inbox);
        b.serializable(ledger);
        b.port(inbox);
        b.build()
    });
    templates
}

/// A sorting office: `Sacks`, a place of nets (passive), holding a `Post`,
/// and the subnet place `Branch`, holding another. Declared exposed when
/// `exposed` is.
fn sorting_office(exposed: bool) -> Result<Net, LoadError> {
    let templates = post_templates();
    let build = || {
        templates
            .build("Post", &petritype::Params::new())
            .map_err(|error| LoadError::Other(error.to_string()))
    };
    let mut b = NetBuilder::new();
    b.templates(&templates);
    let sacks = b.place_nested::<Net>("Sacks");
    b.serializable(sacks);
    b.stepping(sacks, Stepping::Passive);
    b.seed(sacks, [build()?]);
    b.subnet_place("Branch", build()?);
    if exposed {
        b.exposed();
    }
    Ok(b.build()?)
}

fn offices() -> Vec<NetEntry> {
    vec![
        NetEntry::new("sorting-office", |_| sorting_office(false)),
        NetEntry::new("exposed-sorting-office", |_| sorting_office(true)),
    ]
}

#[test]
fn an_inject_by_path_and_by_nested_id_lands_inside_an_exposed_net_only() {
    // Into the post in a sack and the post in the subnet place, each
    // addressed both ways: inside the encapsulated office each answers
    // `encapsulated_net`, naming the office, and nothing is added; inside the
    // exposed one each lands.
    for exposed in [false, true] {
        let name = if exposed {
            "exposed-sorting-office"
        } else {
            "sorting-office"
        };
        let mut h = H::loaded(offices(), name);
        let places = h.result("get_state", json!({}))["marking"]["places"].clone();
        let carried = places["Sacks"]["tokens"][0]["nets"][0].clone();
        let subnet = places["Branch"]["subnet"].clone();
        for net in [carried, subnet] {
            for address in [
                json!({"path": net["path"]}),
                json!({"nested_id": net["nested_id"]}),
            ] {
                let mut params = json!({"place": "Inbox", "token": "Letter"});
                params
                    .as_object_mut()
                    .unwrap()
                    .extend(address.as_object().unwrap().clone());
                if exposed {
                    let landed = h.result("inject", params);
                    assert_eq!(landed["status"], "injected", "{address}");
                } else {
                    let (error, lines) = h.error("inject", params);
                    assert_eq!(error["code"], "encapsulated_net", "{address}");
                    let message = error["message"].as_str().expect("a message");
                    let inside = format!(
                        "of net \"Post\" (nested_id {}): the net is inside net \
                         \"sorting-office\", which is encapsulated",
                        net["nested_id"].as_str().expect("a nested id")
                    );
                    assert!(message.contains(&inside), "{message}");
                    assert!(lines.is_empty(), "nothing was told: {lines:#?}");
                }
            }
            // The place and the token are answered first, inside an encapsulated
            // net as anywhere.
            let (error, _) = h.error(
                "inject",
                json!({"place": "Nowhere", "token": "Letter", "path": net["path"]}),
            );
            assert_eq!(error["code"], "unknown_place");
            let (error, _) = h.error(
                "inject",
                json!({"place": "Inbox", "token": 7, "path": net["path"]}),
            );
            assert_eq!(error["code"], "invalid_token");
            let inside = h.result("get_state", json!({"nested_id": net["nested_id"]}));
            assert_eq!(
                inside["marking"]["places"]["Inbox"]["count"],
                if exposed { 2 } else { 0 }
            );
        }
    }
}

/// A unit: `Orders In` and `Shots Out`, both serializable ports.
fn unit_templates() -> Templates {
    let mut templates = Templates::new();
    templates.register("Unit", |_: &Params| {
        let mut b = NetBuilder::new();
        let orders_in = b.place::<String>("Orders In");
        let shots_out = b.place::<String>("Shots Out");
        b.serializable(orders_in);
        b.serializable(shots_out);
        b.port(orders_in);
        b.port(shots_out);
        b.build()
    });
    templates
}

/// `use`: `Orders` holding `"Hold"`, and `Field` holding a unit; `Use`
/// takes the order and the unit, through an arc that names `Orders In`,
/// and the transition function puts the order into `Shots Out`, which its arc does not
/// name, and passes the unit on. Declared exposed when `exposed` is.
fn field(exposed: bool) -> Result<Net, LoadError> {
    let templates = unit_templates();
    let unit = templates
        .build("Unit", &petritype::Params::new())
        .map_err(|error| LoadError::Other(error.to_string()))?;
    let mut b = NetBuilder::new();
    b.templates(&templates);
    let orders = b.place::<String>("Orders");
    let field = b.place_nested::<Net>("Field");
    b.serializable(orders);
    b.serializable(field);
    b.seed(orders, ["Hold".to_owned()]);
    b.seed(field, [unit]);
    b.stepping(field, Stepping::Passive);
    if exposed {
        b.exposed();
    }
    b.transition(
        "Use",
        (
            TakeArc::new(orders).named("orders"),
            TakeArc::new(field).reaching(["Orders In"]).named("field"),
        ),
        (field.named("field").passing_on("field"),),
        |order: Lent<String>, unit: Lent<Net>| -> Result<(PassOn<Net>,), NetError> {
            let shots = unit.place_ref::<String>("Shots Out").expect("a unit");
            unit.net().put(shots, (*order).clone())?;
            Ok((unit.pass_on(),))
        },
    );
    Ok(b.build()?)
}

#[test]
fn the_runner_fails_the_write_and_injects_at_the_same_port_inside_an_exposed_net_only() {
    for exposed in [false, true] {
        let entries = vec![NetEntry::new("use", move |_| field(exposed))];
        let mut h = H::loaded(entries, "use");
        let lines = h.send("fire", json!({"wait": true}));
        let failed = lines
            .iter()
            .find(|line| line["method"] == "failed")
            .unwrap_or_else(|| panic!("a failed firing: {lines:#?}"));
        let error = failed["params"]["error"].as_str().expect("an error");
        assert!(
            error.contains("\"Shots Out\"") && error.contains(".reaching([\"Shots Out\"])"),
            "{error}"
        );
        let state = h.result("get_state", json!({}));
        let held = state["marking"]["places"]["Field"]["tokens"][0]["nets"][0].clone();
        let params = json!({"place": "Shots Out", "path": held["path"], "token": "Shot"});
        if exposed {
            assert_eq!(h.result("inject", params)["status"], "injected");
        } else {
            let (error, _) = h.error("inject", params);
            assert_eq!(error["code"], "encapsulated_net");
            assert!(
                error["message"]
                    .as_str()
                    .is_some_and(|message| message.contains("is inside net")),
                "{error}"
            );
        }
        let inside = h.result("get_state", json!({"path": held["path"]}));
        assert_eq!(
            inside["marking"]["places"]["Shots Out"]["count"],
            if exposed { 1 } else { 0 }
        );
    }
}

// ----- how a refusal names a net -----------------------------------------------

/// The message of a refusal at `place`, not a port of the encapsulated net
/// `net`, named as the wire names it.
fn not_a_port(place: &str, net: &str) -> String {
    format!(
        "cannot add tokens to {place:?} from outside {net}, which is encapsulated: from outside it, \
         tokens are written only at its ports, and {place:?} is not one. Mark the place as a \
         port, start the net with the token in its definition, or declare the net exposed"
    )
}

/// Why a write into `net` is refused for `around`, an encapsulated net
/// around it, after another reason.
fn also_inside(net: &str, around: &str) -> String {
    format!(
        "{net} is inside {around}, which is encapsulated, so from outside {around} nothing inside \
         it is written. Put the token at a port of {around} and let one of its transitions carry \
         it in, or declare {around} exposed."
    )
}

/// The message of a refusal at `place` of `net`, which is inside the
/// encapsulated net `around`.
fn inside(place: &str, net: &str, around: &str) -> String {
    format!(
        "cannot add tokens to {place:?} of {net}: the net is inside {around}, which is encapsulated, \
         so from outside {around} nothing inside it is written. Put the token at a port of \
         {around} and let one of its transitions carry it in, or declare {around} exposed"
    )
}

/// How the wire names the inner net `net`, an entry of a token's `nets`
/// or a subnet place's `subnet`.
fn wire_name(net: &Value) -> String {
    let id = net["nested_id"].as_str().expect("a nested id");
    match net["template"].as_str() {
        Some(template) => format!("net {template:?} (nested_id {id})"),
        None => format!("the net with nested_id {id}"),
    }
}

/// The message of the `encapsulated_net` an `inject` with `params` is answered
/// with; nothing is told before it.
fn refused(h: &mut H, params: Value) -> String {
    let (error, lines) = h.error("inject", params);
    assert_eq!(error["code"], "encapsulated_net", "{error}");
    assert!(lines.is_empty(), "nothing was told: {lines:#?}");
    error["message"].as_str().expect("a message").to_owned()
}

/// An encapsulated post that no template built: `Inbox`, its port, and `Ledger`.
fn bare_post() -> Result<Net, petritype::BuildError> {
    let mut b = NetBuilder::new();
    let inbox = b.place::<String>("Inbox");
    let ledger = b.place::<String>("Ledger");
    b.serializable(inbox);
    b.serializable(ledger);
    b.port(inbox);
    b.build()
}

/// A shed: `Sacks`, a passive place of nets, holding a `Post`, a bare post
/// and a post built by a template named like the core's id of a net,
/// `NetId(0)`; and the subnet place `Branch`, holding a bare post.
/// Declared exposed when `exposed` is.
fn shed(exposed: bool) -> Result<Net, LoadError> {
    let mut templates = post_templates();
    templates.register("NetId(0)", |_: &Params| bare_post());
    let build = |name: &str| {
        templates
            .build(name, &petritype::Params::new())
            .map_err(|error| LoadError::Other(error.to_string()))
    };
    let mut b = NetBuilder::new();
    let sacks = b.place_nested::<Net>("Sacks");
    b.stepping(sacks, Stepping::Passive);
    b.seed(sacks, [build("Post")?, bare_post()?, build("NetId(0)")?]);
    b.subnet_place("Branch", bare_post()?);
    if exposed {
        b.exposed();
    }
    Ok(b.build()?)
}

/// A ship: `Cabins`, a passive place of nets holding a bare post. Encapsulated
/// unless `exposed`.
fn ship(exposed: bool) -> Result<Net, petritype::BuildError> {
    let mut b = NetBuilder::new();
    let cabins = b.place_nested::<Net>("Cabins");
    b.stepping(cabins, Stepping::Passive);
    b.seed(cabins, [bare_post()?]);
    if exposed {
        b.exposed();
    }
    b.build()
}

/// A wharf: `Ships`, a passive place of nets holding an encapsulated ship built
/// by the template `Ship`, an encapsulated bare ship and an exposed bare one.
/// Declared exposed when `exposed` is.
fn wharf(exposed: bool) -> Result<Net, LoadError> {
    let mut templates = Templates::new();
    templates.register("Ship", |_: &Params| ship(false));
    let built = templates
        .build("Ship", &petritype::Params::new())
        .map_err(|error| LoadError::Other(error.to_string()))?;
    let mut b = NetBuilder::new();
    let ships = b.place_nested::<Net>("Ships");
    b.stepping(ships, Stepping::Passive);
    b.seed(ships, [built, ship(false)?, ship(true)?]);
    if exposed {
        b.exposed();
    }
    Ok(b.build()?)
}

fn sheds_and_wharves() -> Vec<NetEntry> {
    vec![
        NetEntry::new("shed", |_| shed(false)),
        NetEntry::new("exposed-shed", |_| shed(true)),
        NetEntry::new("wharf", |_| wharf(false)),
        NetEntry::new("exposed-wharf", |_| wharf(true)),
    ]
}

/// The inner nets a state lists at `place`: each token's first net, or a
/// subnet place's subnet.
fn inner_nets(state: &Value, place: &str) -> Vec<Value> {
    let entry = &state["marking"]["places"][place];
    match entry.get("subnet") {
        Some(subnet) => vec![subnet.clone()],
        None => entry["tokens"]
            .as_array()
            .expect("tokens")
            .iter()
            .map(|token| token["nets"][0].clone())
            .collect(),
    }
}

#[test]
fn a_refusal_names_the_loaded_net_by_the_name_load_gave_it() {
    let mut h = H::loaded(desks(), "desk");
    let message = refused(&mut h, json!({"place": "Ledger", "token": "IOU"}));
    assert_eq!(message, not_a_port("Ledger", "net \"desk\""));
    let message = refused(
        &mut h,
        json!({"place": "Level", "port": "Lobby", "token": "Bram"}),
    );
    assert_eq!(message, not_a_port("Lobby", "net \"desk\""), "a window");
}

#[test]
fn a_refusal_names_an_inner_net_by_its_template_and_nested_id_or_by_its_nested_id_alone() {
    let mut h = H::loaded(sheds_and_wharves(), "exposed-shed");
    let state = h.result("get_state", json!({}));
    let mut nets = inner_nets(&state, "Sacks");
    nets.extend(inner_nets(&state, "Branch"));
    let ids: Vec<&str> = nets
        .iter()
        .map(|net| net["nested_id"].as_str().expect("a nested id"))
        .collect();
    let names = [
        format!("net \"Post\" (nested_id {})", ids[0]),
        format!("the net with nested_id {}", ids[1]),
        format!("net \"NetId(0)\" (nested_id {})", ids[2]),
        format!("the net with nested_id {}", ids[3]),
    ];
    // A template, none, a template named like an id, and a bare subnet.
    for (net, name) in nets.iter().zip(&names) {
        assert_eq!(&wire_name(net), name);
        for address in [
            json!({"nested_id": net["nested_id"]}),
            json!({"path": net["path"]}),
        ] {
            let mut params = json!({"place": "Ledger", "token": "IOU"});
            params
                .as_object_mut()
                .unwrap()
                .extend(address.as_object().unwrap().clone());
            assert_eq!(
                refused(&mut h, params),
                not_a_port("Ledger", name),
                "{address}"
            );
        }
    }
}

#[test]
fn a_refusal_inside_an_encapsulated_net_names_the_net_written_to_and_the_loaded_net_around_it() {
    let mut h = H::loaded(sheds_and_wharves(), "shed");
    let state = h.result("get_state", json!({}));
    let mut nets = inner_nets(&state, "Sacks");
    nets.extend(inner_nets(&state, "Branch"));
    assert_eq!(nets.len(), 4);
    for net in &nets {
        let at =
            |place: &str| json!({"place": place, "token": "IOU", "nested_id": net["nested_id"]});
        assert_eq!(
            refused(&mut h, at("Inbox")),
            inside("Inbox", &wire_name(net), "net \"shed\"")
        );
        // A place that is not a port: the net's own rule speaks first.
        assert_eq!(
            refused(&mut h, at("Ledger")),
            format!(
                "{}; also, {}",
                not_a_port("Ledger", &wire_name(net)),
                also_inside(&wire_name(net), "net \"shed\"")
            )
        );
    }
}

#[test]
fn a_refusal_inside_an_encapsulated_net_names_the_nearest_encapsulated_net_around() {
    for name in ["wharf", "exposed-wharf"] {
        let mut h = H::loaded(sheds_and_wharves(), name);
        let state = h.result("get_state", json!({}));
        let ships = inner_nets(&state, "Ships");
        assert_eq!(ships.len(), 3);
        for (at, ship) in ships.iter().enumerate() {
            let aboard = h.result("get_state", json!({"nested_id": ship["nested_id"]}));
            let cabin = inner_nets(&aboard, "Cabins").remove(0);
            let params =
                json!({"place": "Inbox", "token": "Note", "nested_id": cabin["nested_id"]});
            // The first two ships are encapsulated; the third is exposed, so the
            // wharf around it decides.
            // Each encapsulated net around is a reason, the nearest first.
            let wharf = "net \"wharf\"".to_owned();
            let (around, further) = match (at, name) {
                (0 | 1, "wharf") => (wire_name(ship), Some(wharf)),
                (0 | 1, _) => (wire_name(ship), None),
                (_, "wharf") => (wharf, None),
                _ => {
                    assert_eq!(h.result("inject", params)["status"], "injected");
                    continue;
                }
            };
            assert_eq!(
                refused(&mut h, params),
                further.map_or_else(
                    || inside("Inbox", &wire_name(&cabin), &around),
                    |further| format!(
                        "{}; also, {}",
                        inside("Inbox", &wire_name(&cabin), &around),
                        also_inside(&wire_name(&cabin), &further)
                    )
                ),
                "{name}, ship {at}"
            );
        }
    }
}

// ----- post-office ---------------------------------------------------------------

#[test]
fn the_post_office_delivers_at_a_port_refuses_an_inject_into_its_ledger_and_a_forgery() {
    let mut h = H::loaded(nets::post_office_registry(), "post-office");
    let state = h.result("get_state", json!({}));
    assert_eq!(
        state["topology"]["exposed"], true,
        "declared exposed, so that each post is judged by its own rule"
    );
    let tokens = state["marking"]["places"]["Posts"]["tokens"]
        .as_array()
        .expect("two posts")
        .clone();
    let path = |post: &Value| json!([{"place": "Posts", "token": post["id"], "net": ""}]);
    let (post, exposed_post) = (path(&tokens[0]), path(&tokens[1]));

    let first = h.result("get_state", json!({ "path": post }));
    assert_eq!(first["template"], "Post");
    assert_eq!(first["topology"]["places"][0]["port"], true, "Inbox");
    assert!(
        first["topology"]["places"][1].get("port").is_none(),
        "Ledger"
    );
    assert!(first["topology"].get("exposed").is_none(), "encapsulated");
    let second = h.result("get_state", json!({ "path": exposed_post }));
    assert_eq!(second["template"], "Exposed Post");
    assert_eq!(second["topology"]["exposed"], true);

    // Deliver: the letter lands in the post's inbox, its port.
    let delivered = &h.result("fire", json!({"wait": true}))["firings"][0];
    assert_eq!(delivered["transition"], "Deliver");
    assert_eq!(delivered["status"], "landed", "{delivered:#}");

    // Inject by path: at the encapsulated post's inbox, then its ledger, then
    // the exposed post's ledger.
    let landed = h.result(
        "inject",
        json!({"place": "Inbox", "path": post, "token": "Note"}),
    );
    assert_eq!(landed["status"], "injected");
    let (error, lines) = h.error(
        "inject",
        json!({"place": "Ledger", "path": post, "token": "Note"}),
    );
    assert_eq!(error["code"], "encapsulated_net");
    assert!(lines.is_empty(), "nothing was told: {lines:#?}");
    let landed = h.result(
        "inject",
        json!({"place": "Ledger", "path": exposed_post, "token": "Note"}),
    );
    assert_eq!(landed["status"], "injected");
    let first = h.result("get_state", json!({ "path": post }));
    assert_eq!(labels(&first, "Inbox"), ["\"Dear Ada\"", "\"Note\""]);
    assert_eq!(labels(&first, "Ledger"), Vec::<String>::new());

    // Forge: a firing launched, then failed at the encapsulated post's
    // ledger, which puts back what it took: the forgery, and the post that
    // carries a net, each where it was. The launch takes the one forgery,
    // which empties the enabled set, and the failure puts it back, which
    // fills it again: each change is told. The post's own stream is told
    // it is held from the launch, and let go at the failure.
    let before = h.result("get_state", json!({}));
    let forgeries = labels(&before, "Forgeries");
    assert_eq!(forgeries.len(), 1, "{before:#}");
    let forgery = before["marking"]["places"]["Forgeries"]["tokens"][0]["id"].clone();
    let post_net = h.result("get_state", json!({ "path": post }));
    let lines = h.send("fire", json!({"wait": true}));
    let methods: Vec<&str> = lines
        .iter()
        .filter_map(|line| line["method"].as_str())
        .collect();
    assert_eq!(
        methods,
        [
            "launched", "nested", "enabled", "failed", "nested", "enabled"
        ],
        "{lines:#?}"
    );
    for (at, held_by, stamp) in [
        (1, json!([{"firing": 2, "transition": "Forge"}]), 1),
        (4, json!([]), 2),
    ] {
        let wrapper = &lines[at]["params"];
        assert_eq!(
            wrapper["path"], post,
            "where the post was taken from, and is put back"
        );
        assert_eq!(wrapper["nested_id"], post_net["nested_id"]);
        assert_eq!(
            wrapper["event"],
            json!({"method": "held", "params": {
                "held_by": held_by,
                "marking_stamp": post_net["marking_stamp"].as_u64().unwrap() + stamp,
                "running": false, "running_stamp": 0}})
        );
    }
    // The rest as before the post's own lines, the answer last.
    let lines: Vec<Value> = [0, 2, 3, 5, lines.len() - 1]
        .iter()
        .map(|&at| lines[at].clone())
        .collect();
    let launched = &lines[0]["params"];
    assert_eq!(
        (&launched["firing"], &launched["transition"]),
        (&json!(2), &json!("Forge")),
        "the net's second firing, after Deliver"
    );
    assert_eq!(
        launched["tokens"],
        json!([{"arc": "forgery", "place": "Forgeries", "id": forgery, "does": "take"},
               {"arc": "post", "place": "Posts", "id": tokens[0]["id"], "does": "take"}])
    );
    assert_eq!(
        (
            &lines[1]["params"]["transitions"],
            &lines[1]["params"]["threads"]
        ),
        (
            &json!({"Forge": {"enabling_degree": 0, "waiting_for_free_token": false,
                              "firable": false, "waiting_for_thread": false}}),
            &json!({"limit": 4, "in_use": [[1, 1]]})
        ),
        "its one firing is in flight, its function on a thread"
    );
    let failed = &lines[2]["params"];
    assert_eq!(failed["firing"], 2);
    assert_eq!(failed["transition"], "Forge");
    assert_eq!(
        failed["kind"], "transition_function",
        "a function that broke the rule on encapsulated nets failed itself, found when it returned"
    );
    assert_eq!(
        failed["put_back"],
        json!([{"arc": "forgery", "place": "Forgeries", "id": forgery},
               {"arc": "post", "place": "Posts", "id": tokens[0]["id"]}])
    );
    assert!(failed.get("restored").is_none());
    assert_eq!(
        (
            &lines[3]["params"]["transitions"],
            &lines[3]["params"]["threads"]
        ),
        (
            &json!({"Forge": {"enabling_degree": 1, "waiting_for_free_token": false,
                              "firable": true, "waiting_for_thread": false}}),
            &json!({"limit": 4, "in_use": []})
        ),
        "enabled again, its tokens back and its thread free"
    );
    let answer = &lines.last().expect("the answer")["result"]["firings"];
    assert_eq!(
        (
            &answer[0]["firing"],
            &answer[0]["status"],
            &answer[0]["kind"]
        ),
        (&json!(2), &json!("failed"), &json!("transition_function")),
        "{answer:#}"
    );

    let state = h.result("get_state", json!({}));
    assert_eq!(labels(&state, "Forgeries"), forgeries);
    assert_eq!(
        state["marking"]["places"]["Forgeries"]["tokens"],
        before["marking"]["places"]["Forgeries"]["tokens"],
        "the forgery is back, with its id"
    );
    let ids = |state: &Value| -> Vec<Value> {
        state["marking"]["places"]["Posts"]["tokens"]
            .as_array()
            .expect("the posts")
            .iter()
            .map(|post| post["id"].clone())
            .collect()
    };
    assert_eq!(
        ids(&state),
        [tokens[0]["id"].clone(), tokens[1]["id"].clone()],
        "both posts, in their order"
    );
    assert_eq!(state["transitions"]["Forge"]["enabled"], true);
    let first = h.result("get_state", json!({ "path": post }));
    assert_eq!(labels(&first, "Inbox"), ["\"Dear Ada\"", "\"Note\""]);
    assert_eq!(
        labels(&first, "Ledger"),
        Vec::<String>::new(),
        "the post's net as it was: a failed firing's writes do not land"
    );
}

// ----- a refused write told on a try and on an abandoned function's return ----

/// `Use`'s real-time limit in [`late_field`], on a clock moved by hand.
const LATE_LIMIT: Duration = Duration::from_millis(10);

/// `use` as [`field`], encapsulated, `Use` keeping the refusal of its write
/// into `Shots Out` and passing it on once it has passed `gate`, of `tries`
/// tries, the next at once, with a real-time limit on `hand`.
fn late_field(gate: &Gate, hand: &ManualTime, tries: u32) -> Result<Net, LoadError> {
    let templates = unit_templates();
    let unit = templates
        .build("Unit", &petritype::Params::new())
        .map_err(|error| LoadError::Other(error.to_string()))?;
    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(hand.clone()));
    b.templates(&templates);
    let orders = b.place::<String>("Orders");
    let field = b.place_nested::<Net>("Field");
    b.serializable(orders);
    b.serializable(field);
    b.seed(orders, ["Hold".to_owned()]);
    b.seed(field, [unit]);
    b.stepping(field, Stepping::Passive);
    let gate = gate.clone();
    let mut used = b.transition(
        "Use",
        (
            TakeArc::new(orders).named("orders"),
            TakeArc::new(field).reaching(["Orders In"]).named("field"),
        ),
        (field.named("field").passing_on("field"),),
        move |order: Lent<String>, unit: Lent<Net>| -> Result<(PassOn<Net>,), NetError> {
            let shots = unit.place_ref::<String>("Shots Out").expect("a unit");
            let refused = unit.net().put(shots, (*order).clone());
            gate.pass();
            refused?;
            Ok((unit.pass_on(),))
        },
    );
    used.real_time_limit(LATE_LIMIT);
    if tries > 1 {
        used.tries(tries)
            .wait_between_tries(petritype::Timing::after(Duration::ZERO));
    }
    Ok(b.build()?)
}

/// How the wire names the unit in `Field` of the loaded net.
fn unit_named(h: &mut H) -> String {
    let state = h.result("get_state", json!({}));
    wire_name(&state["marking"]["places"]["Field"]["tokens"][0]["nets"][0])
}

/// A try that fails with a refused write is told `try_failed` with the net
/// named as the wire names it, as the firing's `failed` is.
#[test]
fn a_try_s_refused_write_names_its_net_as_the_wire_does() {
    let (gate, hand) = (Gate::new(), ManualTime::new(SystemTime::UNIX_EPOCH));
    gate.open();
    let entries = vec![NetEntry::new("use", move |_| late_field(&gate, &hand, 2))];
    let mut h = H::loaded(entries, "use");
    let unit = unit_named(&mut h);
    let lines = h.send("fire", json!({"wait": true}));
    let error = |method: &str| {
        lines
            .iter()
            .find(|line| line["method"] == method)
            .unwrap_or_else(|| panic!("a {method}: {lines:#?}"))["params"]["error"]
            .clone()
    };
    let failed = error("failed");
    assert!(
        failed.as_str().is_some_and(|error| error.contains(&unit)),
        "{failed}"
    );
    assert_eq!(error("try_failed"), failed, "each try met the same refusal");
}

/// An abandoned function that passes on the write refused to it before it
/// was abandoned is told `function_returned` with that refusal, its net
/// named as the wire names it, as the firing's `failed` names it.
#[test]
fn an_abandoned_function_s_refusal_passed_on_names_its_net_as_the_wire_does() {
    let (gate, hand) = (Gate::new(), ManualTime::new(SystemTime::UNIX_EPOCH));
    let (held, moved) = (gate.clone(), hand.clone());
    let mut owner = Owner::new(
        vec![NetEntry::new("use", move |_| late_field(&held, &moved, 1))],
        Default::default(),
        Duration::from_secs(30),
    );
    let wakes = Wakes::of(&mut owner);
    let mut next = 0;
    let send = |owner: &mut Owner, input: Input| -> Vec<Value> {
        settle(owner, &wakes, input, false)
            .into_iter()
            .filter_map(|outgoing| match outgoing {
                Outgoing::Line(line) => Some(serde_json::from_str(&line).unwrap()),
                Outgoing::Exit => None,
            })
            .collect()
    };
    let mut request = |method: &str, params: Value| {
        next += 1;
        Input::Request(Request {
            id: next.to_string(),
            method: method.into(),
            params,
        })
    };
    send(
        &mut owner,
        request("load", json!({"net": "use", "threads": 4})),
    );
    let state = send(&mut owner, request("get_state", json!({})));
    let unit = wire_name(
        &state.last().unwrap()["result"]["marking"]["places"]["Field"]["tokens"][0]["nets"][0],
    );
    send(&mut owner, request("fire", json!({"transition": "Use"})));
    gate.arrivals(1);
    hand.move_on(LATE_LIMIT);
    let lines = send(&mut owner, Input::Tick);
    let failed = &lines
        .iter()
        .find(|line| line["method"] == "failed")
        .unwrap_or_else(|| panic!("a failed: {lines:#?}"))["params"];
    assert_eq!(failed["kind"], "timed_out");
    let refusal = failed["error"]
        .as_str()
        .and_then(|error| error.split_once("; then its transition function failed: "))
        .map(|(_, refusal)| refusal.to_owned())
        .unwrap_or_else(|| panic!("the refusal follows the limit: {failed}"));
    assert!(refusal.contains(&unit), "{refusal}");
    wakes.all_taken();
    gate.open();
    wakes.take(1);
    let lines = send(&mut owner, Input::Returned);
    let returned = &lines
        .iter()
        .find(|line| line["method"] == "function_returned")
        .unwrap_or_else(|| panic!("a function_returned: {lines:#?}"))["params"];
    assert_eq!(returned["error"], json!(refusal), "{returned}");
}

/// How `Park` tells of the write refused to it once abandoned: as it is,
/// quoted in an error of its own, or in the panic of an `unwrap`.
#[derive(Debug, Clone, Copy)]
enum Tells {
    Itself,
    Quoted,
    Unwrapped,
}

/// A write refused to a function once it was abandoned is told in its
/// `function_returned` with its net named as a request addresses it
/// (PROTOCOL.md §3, §7.1), however the function passes the refusal on: by
/// its nested id, and, once a `reset` has replaced it, as a net that is not
/// loaded. No id of the library's is spelt.
#[test]
fn a_write_refused_once_abandoned_names_its_net_as_the_wire_does() {
    for (tells, before, after) in [
        (Tells::Itself, "", ""),
        (Tells::Quoted, "no bay: ", " (it left)"),
        (
            Tells::Unwrapped,
            "panicked: called `Result::unwrap()` on an `Err` value: ",
            "",
        ),
    ] {
        for reset in [false, true] {
            let (gate, hand) = (Gate::new(), ManualTime::new(SystemTime::UNIX_EPOCH));
            let (held, moved) = (gate.clone(), hand.clone());
            let yard = move |_: &petritype_runner::Params| {
                let mut b = NetBuilder::new();
                let bays = b.place::<u32>("Bays");
                b.port(bays);
                let shed = b.build()?;
                let mut b = NetBuilder::new();
                b.clock(Clock::real().source(moved.clone()));
                let sheds = b.place_nested::<Net>("Sheds");
                b.seed(sheds, [shed]);
                let held = held.clone();
                b.transition(
                    "Park",
                    (TakeArc::new(sheds).reaching(["Bays"]).named("shed"),),
                    (sheds.named("out").passing_on("shed"),),
                    move |shed: Lent<Net>| -> Result<(PassOn<Net>,), std::io::Error> {
                        held.pass();
                        let bays = shed.net().place_ref::<u32>("Bays").expect("a port");
                        let written = shed.net().put(bays, 1);
                        match tells {
                            Tells::Itself => written.map_err(std::io::Error::other)?,
                            Tells::Quoted => written.map_err(|refused| {
                                std::io::Error::other(format!("no bay: {refused} (it left)"))
                            })?,
                            Tells::Unwrapped => written.unwrap(),
                        }
                        Ok((shed.pass_on(),))
                    },
                )
                .real_time_limit(LATE_LIMIT);
                Ok(b.build()?)
            };
            let mut h = H::loaded(vec![NetEntry::new("yard", yard)], "yard");
            let state = h.result("get_state", json!({}));
            let shed = wire_name(&state["marking"]["places"]["Sheds"]["tokens"][0]["nets"][0]);
            h.send_only("fire", json!({"transition": "Park"}));
            gate.arrivals(1);
            let (net, why) = if reset {
                h.send_only("reset", json!({}));
                ("a net that is not loaded", "was cancelled and abandoned")
            } else {
                hand.move_on(LATE_LIMIT);
                h.feed_only(Input::Tick);
                (shed.as_str(), "ran out of time and was abandoned")
            };
            h.wakes.all_taken();
            gate.open();
            h.wakes.take(1);
            let lines = h.feed_only(Input::Returned);
            let returned = lines
                .iter()
                .find(|line| line["method"] == "function_returned")
                .unwrap_or_else(|| panic!("a function_returned: {lines:#?}"));
            assert_eq!(
                returned["params"]["error"],
                json!(format!(
                    "{before}cannot put a token into \"Bays\" of {net} from a transition \
                     function: firing 1 of transition \"Park\" {why}, and a write by its \
                     transition function is refused, since what it writes was to land with its \
                     firing, which will not land{after}"
                )),
                "{tells:?}, reset {reset}"
            );
        }
    }
}
