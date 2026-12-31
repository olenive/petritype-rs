//! Subnet places and port places on the wire (PROTOCOL.md §12.7, DESIGN
//! §19.3.17), `Owner` and `Host` driven directly with a fixed clock: what the
//! shared transcript `09_subnet_places.json` cannot show, chiefly the rule on
//! stamps in each of its cases, keys and filters on a port, two depths, a
//! subnet inside a token's net and a token's net inside a port, the reads
//! that wait while a firing touches a port, and a hosted net's subnets.

use std::error::Error;
use std::time::Duration;

use petritype::control::Control;
use petritype::{Command, Filter, Launch, Lent, Net, NetBuilder, Outcome, TakeArc, Templates};
use petritype_runner::protocol::Request;
use petritype_runner::{Host, Input, LoadError, NetEntry, Outgoing, Owner, ParamSpec, Params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::gate;

use gate::{Gate, Wakes, settle};

use crate::nets;

use nets::levels_net::Hero;

// ----- the harness -------------------------------------------------------------

/// An owner over some nets: ids `"1"`, `"2"`, ... in order, and each
/// request followed while a firing is in flight, each transition function's
/// return fed as the owner's wake tells it, unless `follow` is off, for a
/// test that holds a function at a gate and hears its return itself
/// ([`H::let_go`]).
struct H {
    owner: Owner,
    wakes: Wakes,
    next: u64,
    follow: bool,
}

impl H {
    fn over(nets: Vec<NetEntry>) -> H {
        let mut owner = Owner::new(nets, Default::default(), Duration::from_secs(30));
        let wakes = Wakes::of(&mut owner);
        H {
            owner,
            wakes,
            next: 0,
            follow: true,
        }
    }

    fn loaded(nets: Vec<NetEntry>, net: &str, params: Value) -> H {
        let mut h = H::over(nets);
        let lines = h.send("load", json!({"net": net, "params": params, "threads": 4}));
        assert_eq!(
            lines.last().unwrap()["result"]["status"],
            "loaded",
            "{lines:#?}"
        );
        h
    }

    fn feed(&mut self, input: Input) -> Vec<Value> {
        settle(&mut self.owner, &self.wakes, input, self.follow)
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

    /// Opens `gate`, waits for the one transition function held there to
    /// return, and feeds its return: the lines of its landing.
    fn let_go(&mut self, gate: &Gate) -> Vec<Value> {
        self.wakes.all_taken();
        gate.open();
        self.wakes.take(1);
        self.feed(Input::Returned)
    }

    fn result(&mut self, method: &str, params: Value) -> Value {
        let lines = self.send(method, params);
        let last = lines.last().cloned().expect("a response");
        assert!(last.get("result").is_some(), "{method}: {lines:#?}");
        last["result"].clone()
    }

    fn error(&mut self, method: &str, params: Value) -> String {
        let lines = self.send(method, params);
        let last = lines.last().expect("a response");
        last["error"]["code"]
            .as_str()
            .unwrap_or_else(|| panic!("{method} {lines:#?}"))
            .to_owned()
    }

    fn nested_id(&mut self, path: &Value) -> String {
        let state = self.result("get_state", json!({ "path": path }));
        state["nested_id"]
            .as_str()
            .expect("an inner net")
            .to_owned()
    }

    fn stamp(&mut self, path: &Value) -> u64 {
        let state = self.result("get_state", json!({ "path": path }));
        state["marking_stamp"].as_u64().expect("a stamp")
    }
}

/// One transition's entry in an `enabled`: its enabling degree, and
/// whether it waits for a free token.
///
/// In a net with no priorities every enabled transition is firable, so an
/// entry is firable exactly when its degree is above 0 or it waits; and no
/// net here comes near its thread limit, so none waits for a thread.
fn degree(enabling_degree: u32, waiting_for_free_token: bool) -> Value {
    json!({"enabling_degree": enabling_degree, "waiting_for_free_token": waiting_for_free_token,
           "firable": enabling_degree > 0 || waiting_for_free_token,
           "waiting_for_thread": false})
}

/// The params of the loaded net's own notifications called `method`.
fn outer<'a>(lines: &'a [Value], method: &str) -> Vec<&'a Value> {
    lines
        .iter()
        .filter(|line| line["method"] == method)
        .map(|line| &line["params"])
        .collect()
}

/// `(wrapper, event)` params of each `nested` line, of one method.
fn inner<'a>(lines: &'a [Value], method: &str) -> Vec<(&'a Value, &'a Value)> {
    lines
        .iter()
        .filter(|line| line["method"] == "nested" && line["params"]["event"]["method"] == method)
        .map(|line| (&line["params"], &line["params"]["event"]["params"]))
        .collect()
}

/// Each line as `method`, `nested:method`, or `result` or `error`.
fn sequence(lines: &[Value]) -> Vec<String> {
    lines
        .iter()
        .map(|line| match line["method"].as_str() {
            Some("nested") => format!(
                "nested:{}",
                line["params"]["event"]["method"].as_str().unwrap()
            ),
            Some(method) => method.to_owned(),
            None if line.get("result").is_some() => "result".to_owned(),
            None => "error".to_owned(),
        })
        .collect()
}

fn l1() -> Value {
    json!([{"place": "Level 1"}])
}

/// Each transition of a `get_state` with a firing landed, by name, and how
/// many: what the state's transitions' `counts` say of landings.
fn landed_by_name(state: &Value) -> Value {
    let transitions = state["transitions"].as_object().expect("transitions");
    Value::Object(
        transitions
            .iter()
            .filter(|(_, t)| t["counts"]["landed"].as_u64().expect("a count") > 0)
            .map(|(name, t)| (name.clone(), t["counts"]["landed"].clone()))
            .collect(),
    )
}

fn l2() -> Value {
    json!([{"place": "Level 2"}])
}

fn hero(name: &str, fought: bool) -> Hero {
    Hero {
        name: name.to_owned(),
        xp: 0,
        fought,
    }
}

// ----- the nets ----------------------------------------------------------------

/// The conformance net `levels` (PROTOCOL.md §11), the same world declared
/// exposed, and the template it is built from loaded alone.
fn levels() -> Vec<NetEntry> {
    let mut entries = nets::levels_registry();
    entries.push(NetEntry::new("exposed-levels", nets::exposed_levels));
    entries.push(NetEntry::new("lone-level", |_: &Params| {
        nets::levels_net::templates()
            .build(nets::levels_net::LEVEL, &Params::new())
            .map_err(|error| LoadError::Other(error.to_string()))
    }));
    entries
}

fn loaded_levels() -> H {
    H::loaded(levels(), "levels", json!({}))
}

/// The world of `levels` declared exposed, so that a host may put a hero into
/// a level's port by the pair on the world: the conformance net is encapsulated,
/// and refuses that (`encapsulated_net`).
fn loaded_exposed_levels() -> H {
    H::loaded(levels(), "exposed-levels", json!({}))
}

/// `booked-level`: an exposed world whose `Enter` takes Bo from `Door` into
/// the `Lobby` port of `Level 1`, the template `Level`. With `reserved` it
/// waits for its launch; otherwise its transition function runs on a
/// thread, held at `gate`. Either way, while its firing is reserved or in
/// flight it holds the level still. The control `add` puts a hero into the
/// lobby by the pair, a press's write.
fn booked_level(reserved: bool, gate: Gate) -> impl Fn(&Params) -> Result<Net, LoadError> {
    move |_: &Params| {
        let mut b = NetBuilder::new();
        let door = b.place::<Hero>("Door");
        b.serializable(door);
        b.seed(door, [hero("Bo", false)]);
        let level = nets::levels_net::templates()
            .build(nets::levels_net::LEVEL, &Params::new())
            .map_err(|error| LoadError::Other(error.to_string()))?;
        let level_1 = b.subnet_place("Level 1", level);
        let lobby = b.port_of::<Hero>(level_1, "Lobby");
        let held = gate.clone();
        let mut enter = b.transition(
            "Enter",
            (TakeArc::new(door).named("hero"),),
            (lobby.named("lobby").passing_on("hero"),),
            move |hero: Lent<Hero>| {
                held.pass();
                (hero.pass_on(),)
            },
        );
        if reserved {
            enter.waits_for_launch().inline();
        }
        b.control(Control::inject("add", "Add", lobby, |_, _| {
            hero("Di", false)
        }));
        b.exposed();
        Ok(b.build()?)
    }
}

/// A knight, keyed by `name` and `role`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Knight {
    name: String,
    role: String,
}

fn knight(name: &str, role: &str) -> Knight {
    Knight {
        name: name.into(),
        role: role.into(),
    }
}

fn keyed(b: &mut NetBuilder, place: petritype::PlaceRef<Knight>) {
    b.serializable(place);
    b.key(place, "name", |k: &Knight| k.name.clone());
    b.key(place, "role", |k: &Knight| k.role.clone());
}

/// `keyed-world`: `Door` (Ada the knight, Bo the mage) `-Enter->` the
/// `Lobby` port of `Level`, whose ports are keyed; `Promote` takes the
/// front knight of the lobby and puts back a new token, a lord, the newest
/// in the lobby, each time it takes one of `Ticks`; from the world, the
/// control `crown` makes the front knight of the lobby a lord in place, a
/// caller's replace, and the control `clear` empties the lobby. The world
/// is declared exposed, so that a host may put a knight into a port of the
/// level by the pair.
fn keyed_world(_: &Params) -> Result<Net, LoadError> {
    let mut templates = Templates::new();
    templates.register("Keyed Level", |_: &Params| {
        let mut b = NetBuilder::new();
        let lobby = b.place::<Knight>("Lobby");
        let exit = b.place::<Knight>("Exit Hall");
        keyed(&mut b, lobby);
        keyed(&mut b, exit);
        b.port(lobby);
        b.port(exit);
        b.build()
    });
    let level = templates
        .build("Keyed Level", &Params::new())
        .map_err(|error| LoadError::Other(error.to_string()))?;
    let mut b = NetBuilder::new();
    b.exposed();
    let door = b.place::<Knight>("Door");
    keyed(&mut b, door);
    let ticks = b.place::<u32>("Ticks");
    let level = b.subnet_place("Level", level);
    let lobby = b.port_of::<Knight>(level, "Lobby");
    b.seed(door, [knight("Ada", "Knight"), knight("Bo", "Mage")]);
    b.seed(ticks, [1]);
    b.transition(
        "Enter",
        (TakeArc::new(door).named("door"),),
        (lobby.named("lobby").passing_on("door"),),
        |k: Lent<Knight>| (k.pass_on(),),
    );
    b.transition(
        "Promote",
        (
            TakeArc::new(ticks).named("ticks"),
            TakeArc::new(lobby).named("lobby"),
        ),
        (lobby.named("lobby"),),
        |_: Lent<u32>, k: Lent<Knight>| {
            (Knight {
                role: "Lord".into(),
                ..(*k).clone()
            },)
        },
    );
    b.control(Control::button(
        "crown",
        "Crown the front knight of the lobby",
        move |_, net| {
            let front = net.tokens(lobby.id()).next().map(|(token, _)| token);
            Ok(front.map(|token| {
                let lord = Knight {
                    role: "Lord".into(),
                    ..net
                        .token::<Knight>(lobby.id(), token)
                        .expect("a knight")
                        .clone()
                };
                Command::replace(lobby, token, lord)
            }))
        },
    ));
    b.control(Control::button("clear", "Clear the lobby", move |_, _| {
        Ok(Some(Command::set_tokens(lobby, Vec::<Knight>::new())))
    }));
    Ok(b.build()?)
}

/// `tower`: `Door` (Ada, Bo) `-Enter->` the `Lobby` port of `Floor`, whose
/// subnet has `Lobby` (a port), `Room` (a subnet place, autonomous only where
/// the load parameter `room` says true) and `Hall`; `Gather` takes from
/// the floor's lobby and from the room's port `Den` at once, into the hall,
/// and `Go In` from the lobby into the den. The room's `Sit` takes from its
/// den into its `Seat`.
fn tower(params: &Params) -> Result<Net, LoadError> {
    let autonomous = params.get("room").and_then(Value::as_bool);
    let mut templates = Templates::new();
    templates.register("Room", |_: &Params| {
        let mut b = NetBuilder::new();
        let den = b.place::<Hero>("Den");
        let seat = b.place::<Hero>("Seat");
        b.port(den);
        b.transition(
            "Sit",
            (TakeArc::new(den).named("den"),),
            (seat.named("seat").passing_on("den"),),
            |h: Lent<Hero>| (h.pass_on(),),
        );
        b.build()
    });
    let room = templates
        .build("Room", &Params::new())
        .map_err(|error| LoadError::Other(error.to_string()))?;
    let mut b = NetBuilder::new();
    let lobby = b.place::<Hero>("Lobby");
    let room = b.subnet_place("Room", room);
    let hall = b.place::<Hero>("Hall");
    let den = b.port_of::<Hero>(room, "Den");
    b.port(lobby);
    b.autonomous(room, autonomous.unwrap_or(false));
    b.transition(
        "Gather",
        (
            TakeArc::new(lobby).named("lobby"),
            TakeArc::new(den).named("den"),
        ),
        (hall.named("hall").passing_on("lobby"),),
        |h: Lent<Hero>, _: Lent<Hero>| (h.pass_on(),),
    );
    b.transition(
        "Go In",
        (TakeArc::new(lobby).named("lobby"),),
        (den.named("den").passing_on("lobby"),),
        |h: Lent<Hero>| (h.pass_on(),),
    );
    let floor = b.build()?;
    let mut b = NetBuilder::new();
    let door = b.place::<Hero>("Door");
    let floor = b.subnet_place("Floor", floor);
    let lobby = b.port_of::<Hero>(floor, "Lobby");
    b.seed(door, [hero("Ada", false), hero("Bo", false)]);
    b.transition(
        "Enter",
        (TakeArc::new(door).named("door"),),
        (lobby.named("lobby").passing_on("door"),),
        |h: Lent<Hero>| (h.pass_on(),),
    );
    Ok(b.build()?)
}

fn floor_path() -> Value {
    json!([{"place": "Floor"}])
}

fn room_path() -> Value {
    json!([{"place": "Floor"}, {"place": "Room"}])
}

/// `harbour`: a ship, a token's net built by the template `Ship`, whose
/// `Load` takes `"crate"` from its `Deck` into the `Bay` port of its `Hold`,
/// a subnet built by `Hold`, which `Stow`s it in its `Deep`; the world's
/// `Scrap` takes the ship for scrap once nothing more can happen in it.
fn harbour(_: &Params) -> Result<Net, LoadError> {
    let mut holds = Templates::new();
    holds.register("Hold", |_: &Params| {
        let mut b = NetBuilder::new();
        let bay = b.place::<String>("Bay");
        let deep = b.place::<String>("Deep");
        b.serializable(bay);
        b.serializable(deep);
        b.port(bay);
        b.transition(
            "Stow",
            (TakeArc::new(bay).named("bay"),),
            (deep.named("deep").passing_on("bay"),),
            |c: Lent<String>| (c.pass_on(),),
        );
        b.build()
    });
    let mut templates = holds.clone();
    templates.register(
        "Ship",
        move |_: &Params| -> Result<Net, Box<dyn Error + Send + Sync>> {
            let mut b = NetBuilder::new();
            b.templates(&holds);
            let deck = b.place::<String>("Deck");
            b.serializable(deck);
            let hold = b.subnet_place("Hold", holds.build("Hold", &Params::new())?);
            let bay = b.port_of::<String>(hold, "Bay");
            b.seed(deck, ["crate".to_owned()]);
            b.transition(
                "Load",
                (TakeArc::new(deck).named("deck"),),
                (bay.named("bay").passing_on("deck"),),
                |c: Lent<String>| (c.pass_on(),),
            );
            Ok(b.build()?)
        },
    );
    let ship = templates
        .build("Ship", &Params::new())
        .map_err(|error| LoadError::Other(error.to_string()))?;
    let mut b = NetBuilder::new();
    b.templates(&templates);
    let harbour = b.place_nested::<Net>("Harbour");
    let scrapyard = b.place::<String>("Scrapyard");
    b.serializable(harbour);
    b.seed(harbour, [ship]);
    b.transition(
        "Scrap",
        (TakeArc::new(harbour)
            .filter(Filter::equal("quiescent", true))
            .named("harbour"),),
        (scrapyard.named("scrapyard"),),
        |_: Lent<Net>| ("scrap".to_owned(),),
    );
    Ok(b.build()?)
}

/// `yard`: a worker, a bare net with `Todo [7] -Work-> Done`, waits in the
/// `Pool`, its nets driven, until `Hire` puts it on the `Bench` of the `Yard`, a port
/// whose tokens carry nets.
fn yard(_: &Params) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let todo = b.place::<u32>("Todo");
    let done = b.place::<u32>("Done");
    b.seed(todo, [7]);
    b.transition(
        "Work",
        (TakeArc::new(todo).named("todo"),),
        (done.named("done").passing_on("todo"),),
        |n: Lent<u32>| (n.pass_on(),),
    );
    let worker = b.build()?;
    let mut b = NetBuilder::new();
    let bench = b.place_nested::<Net>("Bench");
    b.port(bench);
    let inside = b.build()?;
    let mut b = NetBuilder::new();
    let pool = b.place_nested::<Net>("Pool");
    let yard = b.subnet_place("Yard", inside);
    let bench = b.port_of::<Net>(yard, "Bench");
    b.autonomous(pool, false);
    b.seed(pool, [worker]);
    b.transition(
        "Hire",
        (TakeArc::new(pool).named("pool"),),
        (bench.named("bench").passing_on("pool"),),
        |w: Lent<Net>| (w.pass_on(),),
    );
    Ok(b.build()?)
}

/// `unstamped`: a subnet built with no template, whose one place `In` is a
/// port.
fn unstamped(_: &Params) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let input = b.place::<u32>("In");
    b.port(input);
    let inside = b.build()?;
    let mut b = NetBuilder::new();
    b.subnet_place("Inside", inside);
    Ok(b.build()?)
}

#[derive(Debug)]
struct Refused;

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("refused")
    }
}

impl Error for Refused {}

/// `arcs`: a driven `Level` (the conformance template); `Refuse` takes a
/// hero from its lobby and fails, putting the hero back; `Look` reads the
/// lobby through a read arc; `Sweep` empties its exit hall through a reset arc. Each but `Refuse`
/// takes a tick of its own, so that it can fire with nothing to take from a port. The net is
/// declared exposed, so that a host may put a hero into the level's lobby by
/// the pair.
fn arcs(_: &Params) -> Result<Net, LoadError> {
    let level = nets::levels_net::templates()
        .build(nets::levels_net::LEVEL, &Params::new())
        .map_err(|error| LoadError::Other(error.to_string()))?;
    let mut b = NetBuilder::new();
    b.exposed();
    let level = b.subnet_place("Level", level);
    let looks = b.place::<u32>("Looks");
    let sweeps = b.place::<u32>("Sweeps");
    let done = b.place::<u32>("Done");
    let lobby = b.port_of::<Hero>(level, "Lobby");
    let exit = b.port_of::<Hero>(level, "Exit Hall");
    b.autonomous(level, false);
    b.seed(looks, [1]);
    b.seed(sweeps, [2]);
    b.transition(
        "Refuse",
        (TakeArc::new(lobby).named("lobby"),),
        (done.named("done"),),
        |_: Lent<Hero>| -> Result<(u32,), Refused> { Err(Refused) },
    );
    b.transition(
        "Look",
        (
            TakeArc::new(looks).named("looks"),
            petritype::ReadArc::new(lobby).named("lobby"),
        ),
        (done.named("done").passing_on("looks"),),
        |n: Lent<u32>, _: &Hero| (n.pass_on(),),
    );
    b.transition(
        "Sweep",
        (
            TakeArc::new(sweeps).named("sweeps"),
            petritype::ResetArc::new(exit).named("exit"),
        ),
        (done.named("done").passing_on("sweeps"),),
        |n: Lent<u32>, _: Vec<Lent<Hero>>| (n.pass_on(),),
    );
    Ok(b.build()?)
}

fn everything() -> Vec<NetEntry> {
    let mut entries = levels();
    entries.extend([
        NetEntry::new("keyed-world", keyed_world),
        NetEntry::new("tower", tower).param(ParamSpec::new("room", "String")),
        NetEntry::new("harbour", harbour),
        NetEntry::new("yard", yard),
        NetEntry::new("unstamped", unstamped),
        NetEntry::new("arcs", arcs),
    ]);
    entries
}

fn loaded(net: &str, params: Value) -> H {
    H::loaded(everything(), net, params)
}

// ----- loading and the records -------------------------------------------------

#[test]
fn a_net_with_subnet_places_loads_and_each_subnet_is_known_from_the_load() {
    let mut h = loaded_levels();
    let state = h.result("get_state", json!({}));
    let entry = &state["marking"]["places"]["Level 1"];
    let id = entry["subnet"]["nested_id"].clone();
    assert_eq!(
        entry,
        &json!({"subnet": {"nested_id": id, "path": l1(), "template": "Level",
                           "marking_stamp": 0, "count": 1},
                "ports": {"Lobby": {"count": 0, "tokens": []}, "Exit Hall": {"count": 0, "tokens": []},
                          "Gate": {"count": 1, "tokens": [{"id": "0", "label": "\"open\""}]}}})
    );
    // All of each but the real clock's reading, which moves by itself.
    let clockless = |mut state: Value| {
        state.as_object_mut().expect("a state").remove("clock");
        state
    };
    let by_id = clockless(h.result("get_state", json!({ "nested_id": id })));
    let by_path = clockless(h.result("get_state", json!({"path": l1()})));
    assert_eq!(by_id, by_path);
    assert_eq!(
        (
            &by_path["net"],
            &by_path["generation"],
            &by_path["template"],
            &by_path["path"]
        ),
        (&json!("Level 1"), &json!(1), &json!("Level"), &l1())
    );
    assert_ne!(
        by_path["nested_id"],
        state["marking"]["places"]["Level 2"]["subnet"]["nested_id"]
    );
}

#[test]
fn a_subnet_has_its_own_progress_and_log_view() {
    let mut h = loaded_levels();
    for _ in 0..4 {
        h.send("fire", json!({"wait": true}));
    }
    let inside = h.result("get_state", json!({"path": l1()}));
    assert_eq!(
        landed_by_name(&inside),
        json!({"Walk In": 1, "Fight": 1, "Win": 1})
    );
    assert_eq!(
        inside["progress"]["counts"],
        json!({"reserved": 3, "launched": 3, "landed": 3, "failed": 0})
    );
    assert_eq!(inside["progress"]["last_landed"], "Win");
    let world = h.result("get_state", json!({}));
    assert_eq!(landed_by_name(&world), json!({"Enter": 1}));
    assert_eq!(
        world["progress"]["counts"],
        json!({"reserved": 1, "launched": 1, "landed": 1, "failed": 0}),
        "the world counts its own firings, and not its subnet's"
    );
    let log = h.result("get_log", json!({"path": l1()}));
    let entries = log["entries"].as_array().unwrap();
    let names: Vec<&Value> = entries.iter().map(|e| &e["transition"]).collect();
    assert_eq!(names, [&json!("Walk In"), &json!("Fight"), &json!("Win")]);
    assert!(entries.iter().all(|e| e["path"] == l1()));
}

#[test]
fn a_reset_builds_new_subnets_and_takes_their_baselines_afresh() {
    let mut h = loaded_levels();
    let before = h.nested_id(&l1());
    h.send("fire", json!({"wait": true}));
    h.send("reset", json!({}));
    let after = h.nested_id(&l1());
    assert_ne!(after, before);
    assert_eq!(
        h.error("get_state", json!({"nested_id": before})),
        "unknown_net"
    );
    let lines = h.send("fire", json!({"wait": true}));
    let enabled_lines = inner(&lines, "enabled");
    assert_eq!(enabled_lines.len(), 1, "{lines:#?}");
    assert_eq!(enabled_lines[0].0["nested_id"], after);
    assert_eq!(
        enabled_lines[0].1["transitions"],
        json!({"Walk In": degree(1, false)})
    );
}

/// A level's `reward` is fixed by its template: the world declares no
/// parameter, and `set_param` is for the loaded net alone, so no request
/// sets it, and every hero leaves with 1 xp from level 1 and 2 from level 2.
#[test]
fn the_levels_net_runs_to_rest_and_no_request_sets_a_level_s_reward() {
    let mut h = loaded_levels();
    let reward = json!({"param": "reward", "value": 5});
    assert_eq!(
        h.error("set_param", reward.clone()),
        "invalid_params",
        "the world declares no reward"
    );
    let mut by_path = reward;
    by_path["path"] = l2();
    assert_eq!(
        h.error("set_param", by_path),
        "invalid_params",
        "the loaded net only"
    );
    let lines = h.send("start", json!({}));
    let stopped = outer(&lines, "execution_stopped");
    assert_eq!(stopped.last().unwrap()["reason"], "no_enabled_transitions");
    let state = h.result("get_state", json!({}));
    assert_eq!(state["marking"]["places"]["Outside"]["count"], 3);
    assert_eq!(
        landed_by_name(&state),
        json!({"Enter": 3, "Climb": 3, "Leave": 3})
    );
    for level in ["Level 1", "Level 2"] {
        let entry = &state["marking"]["places"][level];
        assert_eq!(entry["subnet"]["count"], 1, "nobody is left inside");
        assert_eq!(entry["ports"]["Gate"]["count"], 1, "and the gate is open");
    }
    let outside = h.result("query", json!({"places": ["Outside"]}));
    let heroes: Vec<Value> = outside["matches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|found| json!([found["json"]["name"], found["json"]["xp"]]))
        .collect();
    assert_eq!(
        heroes,
        [json!(["Ada", 3]), json!(["Bram", 3]), json!(["Cato", 3])]
    );
}

// ----- the topology ------------------------------------------------------------

#[test]
fn the_outer_topology_lists_a_subnet_place_with_its_ports_and_arcs_name_a_port() {
    let mut h = loaded_levels();
    let topology = h.result("get_state", json!({}))["topology"].clone();
    let names: Vec<&Value> = topology["places"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| &p["name"])
        .collect();
    assert_eq!(
        names,
        [
            &json!("Door"),
            &json!("Level 1"),
            &json!("Level 2"),
            &json!("Outside")
        ],
        "nothing else of the subnets"
    );
    let level = &topology["places"][1];
    assert_eq!(
        (&level["type_name"], &level["subnet"], &level["autonomous"]),
        (&json!("Level"), &json!(true), &json!(true))
    );
    assert!(level.get("serializable").is_none());
    let ports: Vec<&Value> = level["ports"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| &p["name"])
        .collect();
    assert_eq!(ports, ["Lobby", "Exit Hall", "Gate"]);
    assert!(level["ports"][0].get("port").is_none());
    let arcs = topology["arcs"].as_array().unwrap();
    assert!(arcs.contains(
        &json!({"name": "hero", "place": "Level 1", "port": "Exit Hall", "transition": "Climb",
                "direction": "in", "does": "take"})
    ));
    assert!(arcs.contains(
        &json!({"name": "hero", "place": "Level 2", "port": "Lobby", "transition": "Climb",
                "direction": "out", "count": 1})
    ));
}

#[test]
fn a_subnet_s_own_topology_marks_its_ports_and_so_does_a_net_loaded_alone() {
    let mut h = loaded_levels();
    let marks = |state: &Value| -> Vec<Value> {
        state["topology"]["places"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p.get("port").cloned().unwrap_or(Value::Null))
            .collect()
    };
    let inside = h.result("get_state", json!({"path": l1()}));
    assert_eq!(
        marks(&inside),
        [json!(true), Value::Null, json!(true), json!(true)]
    );
    h.result("load", json!({"net": "lone-level"}));
    let alone = h.result("get_state", json!({}));
    assert_eq!(
        marks(&alone),
        [json!(true), Value::Null, json!(true), json!(true)],
        "every net shows its own ports"
    );
}

#[test]
fn a_subnet_place_without_a_template_has_an_empty_type_name() {
    let mut h = loaded("unstamped", json!({}));
    let state = h.result("get_state", json!({}));
    assert_eq!(state["topology"]["places"][0]["type_name"], "");
    assert!(
        state["marking"]["places"]["Inside"]["subnet"]
            .get("template")
            .is_none()
    );
}

// ----- addresses ---------------------------------------------------------------

#[test]
fn a_subnet_step_names_its_subnet_and_the_wrong_steps_name_none() {
    let mut h = loaded_levels();
    assert_eq!(
        h.result("get_state", json!({"path": l1()}))["net"],
        "Level 1"
    );
    for (path, says) in [
        (
            json!([{"place": "Door"}]),
            "step 0 of the path: place \"Door\" is not a subnet place",
        ),
        (
            json!([{"place": "Nowhere"}]),
            "step 0 of the path: no place named \"Nowhere\"",
        ),
        (
            json!([{"place": "Level 1", "token": "0", "net": ""}]),
            "step 0 of the path: place \"Level 1\" is a subnet place",
        ),
        (
            json!([{"place": "Level 1"}, {"place": "Lobby"}]),
            "step 1 of the path: place \"Lobby\" is not a subnet place",
        ),
    ] {
        let lines = h.send("get_state", json!({ "path": path }));
        assert_eq!(lines[0]["error"]["code"], "unknown_net", "{path}");
        let message = lines[0]["error"]["message"].as_str().unwrap();
        assert!(message.starts_with(says), "{path}: {message}");
    }
}

#[test]
fn two_depths_of_subnets() {
    let mut h = loaded("tower", json!({"room": true}));
    let room = h.nested_id(&room_path());
    assert_eq!(
        h.result("get_state", json!({"nested_id": room}))["path"],
        room_path()
    );
    let floor = h.result("get_state", json!({"path": floor_path()}));
    let entry = &floor["marking"]["places"]["Room"]["subnet"];
    assert_eq!(
        (&entry["path"], &entry["nested_id"]),
        (&room_path(), &json!(room))
    );
    h.send("fire", json!({"wait": true})); // Enter
    h.send("fire", json!({"wait": true})); // the floor's Go In
    h.send("fire", json!({"wait": true})); // Enter again, whose turn it is
    let lines = h.send("fire", json!({"wait": true})); // the room's Sit, two levels down
    let answer = &lines.last().unwrap()["result"]["firings"][0];
    assert_eq!(
        (&answer["path"], &answer["nested_id"], &answer["status"]),
        (&room_path(), &json!(room), &json!("landed"))
    );
    let launched = inner(&lines, "launched");
    let landed = inner(&lines, "landed");
    assert_eq!((launched.len(), landed.len()), (1, 1), "{lines:#?}");
    for (wrapper, event) in [launched[0], landed[0]] {
        assert_eq!(
            (&wrapper["path"], &event["transition"], &event["firing"]),
            (&room_path(), &json!("Sit"), &json!(1)),
            "the room's first firing"
        );
    }
    assert_eq!(launched[0].1["tokens"][0]["arc"], "den");
    assert_eq!(landed[0].1["produced"][0]["arc"], "seat");
}

#[test]
fn a_subnet_inside_a_token_s_net() {
    let mut h = loaded("harbour", json!({}));
    let state = h.result("get_state", json!({}));
    let token = &state["marking"]["places"]["Harbour"]["tokens"][0];
    let ship = token["nets"][0]["nested_id"].clone();
    let ship_path = json!([{"place": "Harbour", "token": token["id"], "net": ""}]);
    let hold_path =
        json!([{"place": "Harbour", "token": token["id"], "net": ""}, {"place": "Hold"}]);
    let hold = h.result("get_state", json!({"path": hold_path}));
    assert_eq!(
        (&hold["net"], &hold["template"], &hold["path"]),
        (&json!("Hold"), &json!("Hold"), &hold_path)
    );
    let ship_state = h.result("get_state", json!({ "nested_id": ship }));
    assert_eq!(
        ship_state["marking"]["places"]["Hold"]["subnet"]["path"],
        hold_path
    );

    let deck = ship_state["marking"]["places"]["Deck"]["tokens"][0]["id"].clone();

    let lines = h.send("fire", json!({"wait": true})); // the ship's Load, into its hold's bay
    let answer = lines.last().unwrap()["result"].clone();
    assert_eq!(answer["firings"][0]["path"], ship_path);
    let launched = inner(&lines, "launched");
    assert_eq!(launched.len(), 1, "{lines:#?}");
    assert_eq!(
        (&launched[0].0["path"], &launched[0].1["firing"]),
        (&ship_path, &json!(1))
    );
    assert_eq!(
        launched[0].1["tokens"],
        json!([{"arc": "deck", "place": "Deck", "id": deck, "does": "take"}])
    );
    assert!(
        launched[0].1.get("subnet_marking_stamps").is_none(),
        "the deck is the ship's own"
    );
    let landed = inner(&lines, "landed");
    assert_eq!(landed.len(), 1, "{lines:#?}");
    let (wrapper, load) = landed[0];
    assert_eq!(
        (&wrapper["path"], &load["firing"], &load["transition"]),
        (&ship_path, &json!(1), &json!("Load"))
    );
    let bay = h.result(
        "get_place_tokens",
        json!({"place": "Bay", "path": hold_path}),
    );
    assert_eq!(
        load["produced"],
        json!([{"arc": "bay", "place": "Hold", "port": "Bay", "id": bay["tokens"][0]["id"],
                "label": "\"crate\""}])
    );
    let stamps = load["subnet_marking_stamps"].as_object().unwrap();
    assert_eq!(stamps.keys().collect::<Vec<_>>(), ["Hold"]);
    assert_eq!(
        wrapper["marking_stamp"], answer["marking_stamp"],
        "the world sees no port of the hold"
    );
    assert_eq!(h.stamp(&hold_path), stamps["Hold"].as_u64().unwrap());

    let lines = h.send("fire", json!({"wait": true})); // the hold's Stow, two levels down
    assert_eq!(
        lines.last().unwrap()["result"]["firings"][0]["path"],
        hold_path
    );
    let launched = inner(&lines, "launched");
    let landed = inner(&lines, "landed");
    assert_eq!(
        (&launched[0].0["path"], &landed[0].0["path"]),
        (&hold_path, &hold_path)
    );
    assert_eq!(
        (&launched[0].1["firing"], &landed[0].1["firing"]),
        (&json!(1), &json!(1)),
        "the hold counts its own firings"
    );
    let ship_now = h.stamp(&ship_path);
    assert_eq!(
        launched[0].1["outer_marking_stamp"], ship_now,
        "the ship sees its hold's bay"
    );
    assert!(
        landed[0].1.get("outer_marking_stamp").is_none(),
        "the deep is the hold's own"
    );
}

#[test]
fn a_subnet_dies_with_the_token_whose_net_holds_it() {
    let mut h = loaded("harbour", json!({}));
    let state = h.result("get_state", json!({}));
    let token = &state["marking"]["places"]["Harbour"]["tokens"][0];
    let hold_path =
        json!([{"place": "Harbour", "token": token["id"], "net": ""}, {"place": "Hold"}]);
    let hold = h.nested_id(&hold_path);
    let fired: Vec<Value> = (0..3)
        .map(|_| h.result("fire", json!({"wait": true}))["firings"][0]["transition"].clone())
        .collect();
    assert_eq!(fired, [json!("Load"), json!("Stow"), json!("Scrap")]);
    assert_eq!(
        h.error("get_state", json!({"nested_id": hold})),
        "unknown_net"
    );
    assert_eq!(
        h.error("get_state", json!({"path": hold_path})),
        "unknown_net"
    );
}

#[test]
fn a_token_s_net_inside_a_port() {
    let mut h = loaded("yard", json!({}));
    let lines = h.send("fire", json!({"wait": true})); // Hire: the worker onto the yard's bench
    assert_eq!(
        lines.last().unwrap()["result"]["firings"][0]["transition"],
        "Hire"
    );
    let landed = outer(&lines, "landed")[0];
    assert_eq!(landed["firing"], 1);
    let produced = &landed["produced"][0];
    assert_eq!(
        (&produced["arc"], &produced["place"], &produced["port"]),
        (&json!("bench"), &json!("Yard"), &json!("Bench"))
    );
    let bench = h.result(
        "get_place_tokens",
        json!({"place": "Yard", "port": "Bench"}),
    );
    let token = bench["tokens"][0].clone();
    assert_eq!(produced["id"], token["id"]);
    let worker_path =
        json!([{"place": "Yard"}, {"place": "Bench", "token": token["id"], "net": ""}]);
    assert_eq!(
        token["nets"][0]["path"], worker_path,
        "a port's tokens' nets are reached through the subnet"
    );
    let world = h.result("get_state", json!({}));
    assert_eq!(
        world["marking"]["places"]["Yard"]["ports"]["Bench"]["tokens"][0]["nets"][0]["path"],
        worker_path
    );
    let lines = h.send("fire", json!({"wait": true})); // the worker's Work, on the bench
    assert_eq!(
        lines.last().unwrap()["result"]["firings"][0]["path"],
        worker_path
    );
    for (wrapper, event) in [inner(&lines, "launched")[0], inner(&lines, "landed")[0]] {
        assert_eq!(
            (&wrapper["path"], &event["transition"], &event["firing"]),
            (&worker_path, &json!("Work"), &json!(1))
        );
    }
    let worker = h.result("get_state", json!({"path": worker_path}));
    assert_eq!(landed_by_name(&worker), json!({"Work": 1}));
    let through = h.result(
        "get_token",
        json!({"id": token["id"], "path": [{"place": "Yard"}]}),
    );
    assert_eq!(through["nets"][0]["path"], worker_path);
}

// ----- references --------------------------------------------------------------

#[test]
fn a_firing_names_a_port_by_the_object_and_so_does_the_log() {
    let mut h = loaded_levels();
    let enter = h.send("fire", json!({"wait": true}));
    let launched = outer(&enter, "launched")[0];
    let ada = launched["tokens"][0]["id"].clone();
    assert_eq!(
        (&launched["firing"], &launched["tokens"]),
        (
            &json!(1),
            &json!([{"arc": "hero", "place": "Door", "id": ada, "does": "take"},
                    {"arc": "gate", "place": "Level 1", "port": "Gate", "id": "0", "does": "take"}])
        )
    );
    let landed = outer(&enter, "landed")[0];
    assert_eq!(landed["firing"], 1);
    let produced = &landed["produced"][0];
    assert_eq!(
        (&produced["arc"], &produced["place"], &produced["port"]),
        (&json!("hero"), &json!("Level 1"), &json!("Lobby")),
        "a port by `port` beside `place`"
    );
    // Every hero through level 1, for whom `Climb` waits.
    for _ in 0..11 {
        h.send("fire", json!({"wait": true}));
    }
    let climb = h.send("fire", json!({"wait": true}));
    assert_eq!(
        climb.last().unwrap()["result"]["firings"][0]["transition"],
        "Climb"
    );
    let launched = outer(&climb, "launched")[0];
    assert_eq!(
        launched["firing"], 4,
        "the world's fourth, after three Enters"
    );
    let taken = &launched["tokens"][0];
    assert_eq!(
        (
            &taken["arc"],
            &taken["place"],
            &taken["port"],
            &taken["does"]
        ),
        (
            &json!("hero"),
            &json!("Level 1"),
            &json!("Exit Hall"),
            &json!("take")
        )
    );
    let log = h.result("get_log", json!({}));
    let entries = log["entries"].as_array().unwrap();
    assert_eq!(entries[0]["firing"], 1);
    assert_eq!(
        entries[0]["produced"][0],
        json!({"arc": "hero", "place": "Level 1", "port": "Lobby", "id": produced["id"]})
    );
    let last = entries.last().unwrap();
    assert_eq!(last["firing"], 4);
    assert_eq!(
        last["consumed"][0],
        json!({"arc": "hero", "place": "Level 1", "port": "Exit Hall", "id": taken["id"]})
    );
    assert!(
        last.get("path").is_none(),
        "the world's firing is the world's entry"
    );
}

#[test]
fn added_removed_and_mutated_name_a_port_with_port_beside_place() {
    let mut h = loaded("keyed-world", json!({}));
    h.send("switch_off", json!({"transition": "Promote"}));
    h.send("fire", json!({"wait": true}));
    h.send("fire", json!({"wait": true}));
    // A caller's replace, which no firing makes: Ada, at the front, is
    // crowned a lord in place.
    let lines = h.send("press", json!({"control": "crown"}));
    let mutated = outer(&lines, "mutated");
    assert_eq!(mutated.len(), 1, "{lines:#?}");
    assert_eq!(
        (
            &mutated[0]["place"],
            &mutated[0]["port"],
            &mutated[0]["keys"]
        ),
        (
            &json!("Level"),
            &json!("Lobby"),
            &json!({"name": "Ada", "role": "Lord"})
        )
    );
    let level = h.stamp(&json!([{"place": "Level"}]));
    assert_eq!(mutated[0]["subnet_marking_stamps"], json!({"Level": level}));
    // `Promote`, a firing, sends no `mutated`: it takes the lord at the
    // front and puts back a new token, the newest in the lobby.
    h.send("switch_on", json!({"transition": "Promote"}));
    let lines = h.send("fire", json!({"wait": true}));
    assert!(outer(&lines, "mutated").is_empty(), "{lines:#?}");
    let landed = outer(&lines, "landed");
    assert_eq!(landed[0]["transition"], "Promote", "{lines:#?}");
    assert_eq!(landed[0]["firing"], 3, "after two Enters");
    let produced = &landed[0]["produced"][0];
    assert_eq!(
        (&produced["arc"], &produced["place"], &produced["port"]),
        (&json!("lobby"), &json!("Level"), &json!("Lobby"))
    );
    let page = h.result(
        "get_place_tokens",
        json!({"place": "Level", "port": "Lobby"}),
    );
    let names: Vec<&Value> = page["tokens"]
        .as_array()
        .expect("the lobby's tokens")
        .iter()
        .map(|token| &token["keys"]["name"])
        .collect();
    assert_eq!(names, [&json!("Bo"), &json!("Ada")]);
    let lines = h.send("press", json!({"control": "clear"}));
    let removed: Vec<(&Value, &Value)> = outer(&lines, "removed")
        .into_iter()
        .map(|r| (&r["place"], &r["port"]))
        .collect();
    assert_eq!(removed, [(&json!("Level"), &json!("Lobby")); 2]);
    let lines = h.send(
        "inject",
        json!({"place": "Level", "port": "Exit Hall", "token": {"name": "Cy", "role": "Bard"}}),
    );
    let added = outer(&lines, "added");
    assert_eq!(
        (&added[0]["place"], &added[0]["port"], &added[0]["keys"]),
        (
            &json!("Level"),
            &json!("Exit Hall"),
            &json!({"name": "Cy", "role": "Bard"})
        )
    );
}

#[test]
fn hidden_names_a_port_under_its_subnet_s_filter() {
    let mut h = loaded("keyed-world", json!({}));
    let mages = json!({"function": "equal", "key": "role", "value": "Mage"});
    h.result(
        "set_filter",
        json!({"filter": mages, "path": [{"place": "Level"}]}),
    );
    let lines = h.send(
        "inject",
        json!({"place": "Level", "port": "Lobby", "token": {"name": "Ada", "role": "Knight"}}),
    );
    let hidden = outer(&lines, "hidden");
    assert_eq!(
        (&hidden[0]["kind"], &hidden[0]["place"], &hidden[0]["port"]),
        (&json!("added"), &json!("Level"), &json!("Lobby"))
    );
    assert!(hidden[0]["subnet_marking_stamps"].get("Level").is_some());
    let lines = h.send(
        "inject",
        json!({"place": "Level", "port": "Lobby", "token": {"name": "Bo", "role": "Mage"}}),
    );
    assert_eq!(outer(&lines, "added")[0]["port"], "Lobby");
}

// ----- state -------------------------------------------------------------------

#[test]
fn a_subnet_place_s_entry_holds_its_subnet_and_its_ports_under_the_token_limit() {
    let mut h = loaded_exposed_levels();
    for name in ["Bram", "Cato", "Dara", "Eve"] {
        h.result(
            "inject",
            json!({"place": "Level 2", "port": "Lobby", "token": {"name": name, "xp": 0, "fought": false}}),
        );
    }
    // A level is encapsulated, as every net not declared exposed is, and its arena
    // is no port, so a hero reaches it by walking in, not by an inject
    // (DESIGN §6.9): Ada enters level 1 and walks in there, and then it is
    // level 2's turn, and Bram walks in.
    for _ in 0..3 {
        h.send("fire", json!({"wait": true}));
    }
    let state = h.result("get_state", json!({"token_limit": 2}));
    let entry = &state["marking"]["places"]["Level 2"];
    assert_eq!(
        entry["subnet"]["count"], 5,
        "its ports included, the token of its gate among them, and its own places"
    );
    assert_eq!(entry["ports"]["Lobby"]["count"], 3);
    assert_eq!(
        entry["ports"]["Lobby"]["tokens"].as_array().unwrap().len(),
        2
    );
    assert_eq!(
        entry["ports"]["Exit Hall"],
        json!({"count": 0, "tokens": []})
    );
}

#[test]
fn a_port_is_projected_by_its_subnet_s_filter_in_both_views() {
    let mut h = loaded("keyed-world", json!({}));
    h.send("fire", json!({"wait": true}));
    h.send("fire", json!({"wait": true}));
    let mages = json!({"function": "equal", "key": "role", "value": "Mage"});
    h.result(
        "set_filter",
        json!({"filter": mages, "path": [{"place": "Level"}]}),
    );
    let state = h.result("get_state", json!({}));
    let lobby = &state["marking"]["places"]["Level"]["ports"]["Lobby"];
    assert_eq!(
        (&lobby["count"], &lobby["matching"]),
        (&json!(2), &json!(1))
    );
    assert_eq!(lobby["tokens"][0]["keys"]["name"], "Bo");
    assert!(state["marking"]["places"]["Door"].get("matching").is_none());
    let inside = h.result("get_state", json!({"path": [{"place": "Level"}]}));
    let own = &inside["marking"]["places"]["Lobby"];
    assert_eq!((&own["count"], &own["matching"]), (&json!(2), &json!(1)));
    let page = h.result(
        "get_place_tokens",
        json!({"place": "Level", "port": "Lobby"}),
    );
    assert_eq!((&page["count"], &page["matching"]), (&json!(2), &json!(1)));

    let places = |result: &Value| -> Vec<(Value, Value)> {
        result["matches"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| {
                (
                    m["place"].clone(),
                    m.get("port").cloned().unwrap_or(Value::Null),
                )
            })
            .collect()
    };
    let found = h.result("query", json!({}));
    assert_eq!(
        places(&found),
        [
            (json!("Ticks"), Value::Null),
            (json!("Level"), json!("Lobby"))
        ],
        "the world's own places by its own filter, none; the port by its subnet's"
    );
    assert_eq!(found["matches"][1]["token"]["id"], lobby["tokens"][0]["id"]);
    let everyone = h.result("query", json!({"prefix": ""}));
    assert_eq!(
        places(&everyone),
        [
            (json!("Ticks"), Value::Null),
            (json!("Level"), json!("Lobby")),
            (json!("Level"), json!("Lobby"))
        ],
        "a filter of its own, ports included"
    );
}

#[test]
fn a_filter_on_the_net_around_projects_its_own_places_alone() {
    let mut h = loaded("keyed-world", json!({}));
    h.send("fire", json!({"wait": true})); // Enter Ada, a knight, into the lobby
    let mages = json!({"function": "equal", "key": "role", "value": "Mage"});
    h.result("set_filter", json!({"filter": mages}));
    let state = h.result("get_state", json!({}));
    assert_eq!(state["marking"]["places"]["Door"]["matching"], 1);
    let lobby = &state["marking"]["places"]["Level"]["ports"]["Lobby"];
    assert!(lobby.get("matching").is_none(), "{lobby}");
    assert_eq!(lobby["tokens"].as_array().unwrap().len(), 1);
    // Bo the mage enters: kept by the world's filter where he was, and told
    // in the port with nothing hidden, since the subnet has no filter.
    let lines = h.send("fire", json!({"wait": true}));
    let produced = &outer(&lines, "landed")[0]["produced"];
    assert_eq!(produced.as_array().unwrap().len(), 1, "{lines:#?}");
    assert_eq!(
        (&produced[0]["arc"], &produced[0]["port"]),
        (&json!("lobby"), &json!("Lobby"))
    );
    let tokens = outer(&lines, "launched")[0]["tokens"].as_array().unwrap();
    assert_eq!(tokens.len(), 1);
    assert_eq!(
        (&tokens[0]["arc"], &tokens[0]["place"]),
        (&json!("door"), &json!("Door"))
    );
}

// ----- requests ----------------------------------------------------------------

#[test]
fn a_port_s_tokens_are_read_and_put_both_ways_with_the_subnet_s_ids() {
    let mut h = loaded_exposed_levels();
    let by_pair = h.result(
        "inject",
        json!({"place": "Level 1", "port": "Lobby", "token": {"name": "Bram", "xp": 0, "fought": false}}),
    );
    let by_place = h.result(
        "inject",
        json!({"place": "Lobby", "path": l1(), "token": {"name": "Cato", "xp": 0, "fought": false}}),
    );
    let first: u64 = by_pair["id"].as_str().unwrap().parse().unwrap();
    assert_eq!(
        by_place["id"],
        (first + 1).to_string(),
        "one counter, the subnet's"
    );
    assert!(by_pair.get("path").is_none());
    assert_eq!(by_place["path"], l1());
    let outside = h.result(
        "get_place_tokens",
        json!({"place": "Level 1", "port": "Lobby"}),
    );
    let inside = h.result("get_place_tokens", json!({"place": "Lobby", "path": l1()}));
    assert_eq!(outside["tokens"], inside["tokens"]);
    assert_eq!(
        (&outside["place"], &outside["port"]),
        (&json!("Level 1"), &json!("Lobby"))
    );
    assert!(inside.get("port").is_none());
    assert_eq!(outside["marking_stamp"], h.stamp(&json!([])));
    assert_eq!(inside["marking_stamp"], h.stamp(&l1()));
}

#[test]
fn a_port_s_token_is_read_through_its_subnet() {
    let mut h = loaded_levels();
    let lines = h.send("fire", json!({"wait": true})); // Enter: Ada into level 1's lobby
    let produced = &outer(&lines, "landed")[0]["produced"][0];
    assert_eq!(
        (&produced["arc"], &produced["place"], &produced["port"]),
        (&json!("hero"), &json!("Level 1"), &json!("Lobby"))
    );
    let ada = produced["id"].clone();
    // The subnet minted her id in the lobby; the world's own places hold no
    // token by the id she had there, and a port's tokens are read through the
    // subnet.
    let at_the_door = outer(&lines, "launched")[0]["tokens"][0]["id"].clone();
    assert_eq!(
        h.error("get_token", json!({"id": at_the_door})),
        "unknown_token"
    );
    let value = h.result("get_token", json!({"id": ada, "path": l1()}));
    assert_eq!(
        (&value["place"], &value["kind"], &value["value"]),
        (
            &json!("Lobby"),
            &json!("json"),
            &json!({"name": "Ada", "xp": 0, "fought": false})
        )
    );
    assert_eq!(
        h.error("get_token", json!({"id": "+0", "path": l1()})),
        "unknown_token"
    );
}

#[test]
fn the_errors_of_naming_a_port() {
    let mut h = loaded_levels();
    let hero = json!({"name": "Bram", "xp": 0, "fought": false});
    for (method, params, code) in [
        (
            "get_place_tokens",
            json!({"place": "Level 1"}),
            "invalid_params",
        ),
        (
            "inject",
            json!({"place": "Level 1", "token": hero}),
            "invalid_params",
        ),
        (
            "get_place_tokens",
            json!({"place": "Level 1", "port": "Arena"}),
            "unknown_place",
        ),
        (
            "get_place_tokens",
            json!({"place": "Level 1", "port": "Kitchen"}),
            "unknown_place",
        ),
        (
            "inject",
            json!({"place": "Door", "port": "Lobby", "token": hero}),
            "unknown_place",
        ),
        (
            "get_place_tokens",
            json!({"place": "Nowhere", "port": "Lobby"}),
            "unknown_place",
        ),
        (
            "get_place_tokens",
            json!({"place": "Level 1", "port": 3}),
            "invalid_params",
        ),
        (
            "get_place_tokens",
            json!({"place": "Level 1", "port": "Lobby", "path": l1()}),
            "unknown_place",
        ),
        (
            "inject",
            json!({"place": "Level 1", "port": "Lobby", "token": {"name": "Bram"}}),
            "invalid_token",
        ),
    ] {
        assert_eq!(h.error(method, params.clone()), code, "{method} {params}");
    }
}

#[test]
fn filters_and_distinct_name_a_port_by_the_object() {
    let mut h = loaded("keyed-world", json!({}));
    h.send("fire", json!({"wait": true}));
    let lobby = json!({"place": "Level", "port": "Lobby"});
    let ports = |result: &Value| -> Vec<Value> {
        result["matches"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m.get("port").cloned().unwrap_or(Value::Null))
            .collect()
    };
    let found = h.result("query", json!({ "places": [lobby] }));
    assert_eq!(ports(&found), [json!("Lobby")]);
    assert_eq!(found["matches"][0]["place"], "Level");
    assert_eq!(
        h.result("query", json!({"places": ["Level"]}))["count"],
        0,
        "it holds none"
    );
    let found = h.result("query", json!({"prefix": "Lob"}));
    assert_eq!(ports(&found), [json!("Lobby")], "a port by its own name");
    let values = h.result("distinct", json!({"key": "name", "places": [lobby]}));
    assert_eq!(values["values"], json!(["Ada"]));
    let values = h.result("distinct", json!({"key": "name"}));
    assert_eq!(values["values"], json!(["Bo", "Ada"]));
    h.result("set_filter", json!({ "places": [lobby, "Door"] }));
    for (bad, code) in [
        (
            json!({"places": [{"place": "Level", "port": "Kitchen"}]}),
            "unknown_place",
        ),
        (
            json!({"places": [{"place": "Door", "port": "Lobby"}]}),
            "unknown_place",
        ),
        (json!({"places": [{"place": "Level"}]}), "invalid_params"),
        (
            json!({"places": [{"place": "Level", "port": 7}]}),
            "invalid_params",
        ),
        (json!({"places": "Level"}), "invalid_params"),
    ] {
        assert_eq!(h.error("query", bad.clone()), code, "{bad}");
    }
    let other_keys = json!({"places": [{"place": "Level", "port": "Lobby", "note": "ignored"}]});
    assert_eq!(h.result("query", other_keys)["count"], 1);
    assert_eq!(
        h.error(
            "distinct",
            json!({"key": "name", "places": [{"place": 1, "port": "x"}]})
        ),
        "invalid_params"
    );
}

// ----- one place, two views ----------------------------------------------------

#[test]
fn a_change_is_told_once_by_the_net_through_which_it_was_made() {
    let mut h = loaded_levels();
    // Enter, told by the world, whose set empties at the launch, the gate
    // being taken. The landing tells the thread given back.
    let lines = h.send("fire", json!({"wait": true}));
    assert_eq!(
        sequence(&lines),
        [
            "launched",
            "enabled",
            "landed",
            "enabled",
            "nested:enabled",
            "result"
        ]
    );
    assert_eq!(
        outer(&lines, "enabled")[0]["transitions"],
        json!({"Enter": degree(0, false)})
    );
    assert_eq!(outer(&lines, "enabled")[1]["transitions"], json!({}));
    // Walk In, told by the level alone, whose set empties while Walk In is
    // in flight. The world's `enabled` says only its threads in use, which
    // count the functions of the nets inside it.
    let lines = h.send("fire", json!({"wait": true}));
    assert_eq!(
        sequence(&lines),
        [
            "nested:launched",
            "enabled",
            "nested:enabled",
            "nested:landed",
            "enabled",
            "nested:enabled",
            "result"
        ]
    );
    let world: Vec<(&Value, &Value)> = outer(&lines, "enabled")
        .into_iter()
        .map(|params| (&params["transitions"], &params["threads"]))
        .collect();
    assert_eq!(
        world,
        [
            (&json!({}), &json!({"limit": 4, "in_use": [[1, 1]]})),
            (&json!({}), &json!({"limit": 4, "in_use": []})),
        ],
        "no transition of the world's changed"
    );
    let level: Vec<&Value> = lines
        .iter()
        .filter(|line| line["params"]["event"]["method"] == "enabled")
        .map(|line| &line["params"]["event"]["params"]["transitions"])
        .collect();
    assert_eq!(
        level[0],
        &json!({"Walk In": degree(0, false)}),
        "as the launch left it"
    );
}

#[test]
fn after_a_change_of_a_port_both_nets_enabled_sets_are_compared_the_outer_first() {
    let mut h = loaded_exposed_levels();
    let lines = h.send(
        "inject",
        json!({"place": "Exit Hall", "path": l2(), "token": {"name": "Cy", "xp": 0, "fought": true}}),
    );
    assert_eq!(
        sequence(&lines),
        ["nested:added", "enabled", "result"],
        "the level's set did not change"
    );
    assert_eq!(
        outer(&lines, "enabled")[0]["transitions"],
        json!({"Leave": degree(1, false)}),
        "Enter was enabled already"
    );
    let lines = h.send(
        "inject",
        json!({"place": "Level 2", "port": "Lobby", "token": {"name": "Di", "xp": 0, "fought": false}}),
    );
    assert_eq!(sequence(&lines), ["added", "nested:enabled", "result"]);
}

#[test]
fn a_net_s_enabled_precedes_the_nets_inside_it_at_two_depths() {
    let mut h = loaded("tower", json!({"room": true}));
    h.send("fire", json!({"wait": true})); // Enter
    let lines = h.send("fire", json!({"wait": true})); // the floor's Go In, into the room's den
    let paths: Vec<&Value> = inner(&lines, "enabled")
        .iter()
        .map(|(w, _)| &w["path"])
        .collect();
    assert_eq!(paths, [&floor_path(), &room_path()]);
}

// ----- stamps ----------------------------------------------------------------

#[test]
fn told_by_the_outer_net_the_subnet_s_stamp_rides_along_and_it_goes_on_from_there() {
    let mut h = loaded_levels();
    let before = h.stamp(&l1());
    let lines = h.send("fire", json!({"wait": true})); // Enter, into level 1's lobby
    assert_eq!(
        outer(&lines, "launched")[0]["subnet_marking_stamps"],
        json!({"Level 1": before + 1}),
        "the token of the gate taken"
    );
    assert_eq!(
        outer(&lines, "landed")[0]["subnet_marking_stamps"],
        json!({"Level 1": before + 2})
    );
    assert_eq!(inner(&lines, "enabled")[0].1["marking_stamp"], before + 2);
    let lines = h.send("fire", json!({"wait": true})); // Walk In, told by the level
    assert_eq!(
        inner(&lines, "launched")[0].1["marking_stamp"],
        before + 3,
        "no stamp skipped"
    );
    assert_eq!(inner(&lines, "landed")[0].1["marking_stamp"], before + 4);
}

#[test]
fn told_by_the_subnet_the_outer_stamp_rides_along_and_on_the_wrapper() {
    let mut h = loaded_levels();
    h.send("fire", json!({"wait": true})); // Enter
    let world = h.stamp(&json!([]));
    // Walk In: its launch takes out of the lobby, which the world sees, and
    // its landing puts into the arena, which it does not.
    let lines = h.send("fire", json!({"wait": true}));
    let (wrapper, walk_in) = inner(&lines, "launched")[0];
    assert_eq!(walk_in["outer_marking_stamp"], world + 1);
    assert_eq!(wrapper["marking_stamp"], world + 1);
    let (wrapper, walked_in) = inner(&lines, "landed")[0];
    assert!(walked_in.get("outer_marking_stamp").is_none());
    assert_eq!(wrapper["marking_stamp"], world + 1);
    assert_eq!(lines.last().unwrap()["result"]["marking_stamp"], world + 1);
    let lines = h.send("fire", json!({"wait": true})); // Fight, wholly inside
    for method in ["launched", "landed"] {
        let (wrapper, fight) = inner(&lines, method)[0];
        assert!(fight.get("outer_marking_stamp").is_none(), "{method}");
        assert_eq!(wrapper["marking_stamp"], world + 1, "{method}");
    }
    assert_eq!(h.stamp(&json!([])), world + 1);
}

/// `subnet` says the `marking_stamp` the subnet's own state says (PROTOCOL.md
/// §12.7), at any depth, and `get_token` that of the subnet it was addressed
/// to (§6.5).
#[test]
fn a_subnet_s_entry_and_a_token_read_in_it_carry_its_stamp() {
    let mut h = loaded("tower", json!({}));
    // Enter, the floor's Go In, which moves the room too, and Enter again.
    for _ in 0..3 {
        h.send("fire", json!({"wait": true}));
    }
    let [world, floor, room] = [json!([]), floor_path(), room_path()]
        .map(|path| h.result("get_state", json!({ "path": path })));
    let stamp = |state: &Value| state["marking_stamp"].as_u64().expect("a stamp");
    let named = |state: &Value, place: &str| stamp(&state["marking"]["places"][place]["subnet"]);
    assert_eq!(named(&world, "Floor"), stamp(&floor));
    assert_eq!(named(&floor, "Room"), stamp(&room));
    let each: std::collections::BTreeSet<u64> =
        [0, stamp(&world), stamp(&floor), stamp(&room)].into();
    assert_eq!(each.len(), 4, "each its own, and none 0: {each:?}");
    let bo = &floor["marking"]["places"]["Lobby"]["tokens"][0]["id"];
    let read = h.result("get_token", json!({"id": bo, "path": floor_path()}));
    assert_eq!(stamp(&read), stamp(&floor));
}

#[test]
fn one_notification_may_carry_both_fields() {
    let mut h = loaded("tower", json!({})); // the room driven: its den keeps what it is given
    h.send("fire", json!({"wait": true})); // Enter Ada
    // The floor's Go In, out of its own lobby and into the room's den: its
    // launch takes from the lobby, which the world sees, and its landing
    // puts into the den, which the room has, so each carries one field.
    let lines = h.send("fire", json!({"wait": true}));
    let (_, go_in) = inner(&lines, "launched")[0];
    assert_eq!(go_in["transition"], "Go In");
    assert!(go_in.get("outer_marking_stamp").is_some());
    assert!(go_in.get("subnet_marking_stamps").is_none());
    let (_, gone_in) = inner(&lines, "landed")[0];
    assert_eq!(gone_in["transition"], "Go In");
    assert!(gone_in.get("outer_marking_stamp").is_none());
    assert!(gone_in["subnet_marking_stamps"].get("Room").is_some());
    h.send("fire", json!({"wait": true})); // Enter Bo
    // The floor's Gather takes from its lobby and the room's den at once:
    // its `launched` carries both.
    let lines = h.send("fire", json!({"wait": true}));
    let (wrapper, gather) = inner(&lines, "launched")[0];
    assert_eq!(gather["transition"], "Gather");
    assert_eq!(
        wrapper["marking_stamp"], gather["outer_marking_stamp"],
        "the world is the floor's outer net"
    );
    let room = h.stamp(&room_path());
    assert_eq!(gather["subnet_marking_stamps"], json!({"Room": room}));
    let (_, gathered) = inner(&lines, "landed")[0];
    assert!(
        gathered.get("outer_marking_stamp").is_none()
            && gathered.get("subnet_marking_stamps").is_none(),
        "the hall is the floor's own: {gathered}"
    );
}

#[test]
fn deeper_down_the_wrapper_carries_the_loaded_net_s_stamp_unchanged() {
    let mut h = loaded("tower", json!({"room": true}));
    h.send("fire", json!({"wait": true})); // Enter
    h.send("fire", json!({"wait": true})); // Go In
    h.send("fire", json!({"wait": true})); // Enter again, whose turn it is
    let world = h.stamp(&json!([]));
    let floor = h.stamp(&floor_path());
    let lines = h.send("fire", json!({"wait": true})); // the room's Sit, out of its den, which the floor sees
    let (wrapper, sit) = inner(&lines, "launched")[0];
    assert_eq!(sit["outer_marking_stamp"], floor + 1);
    assert_eq!(
        wrapper["marking_stamp"], world,
        "the world does not see the den"
    );
    let (wrapper, sat) = inner(&lines, "landed")[0];
    assert!(sat.get("outer_marking_stamp").is_none(), "into its seat");
    assert_eq!(wrapper["marking_stamp"], world);
    assert_eq!(h.stamp(&floor_path()), floor + 1);
    assert_eq!(h.stamp(&json!([])), world);
}

#[test]
fn a_failed_firing_puts_back_into_the_port_and_names_the_pair() {
    let mut h = loaded("arcs", json!({}));
    let path = json!([{"place": "Level"}]);
    let ada = h.result(
        "inject",
        json!({"place": "Level", "port": "Lobby", "token": {"name": "Ada", "xp": 0, "fought": false}}),
    )["id"]
        .clone();
    let before = h.stamp(&path);
    h.send("switch_off", json!({"transition": "Look"}));
    let lines = h.send("fire", json!({"wait": true})); // Refuse: out of the lobby, and back
    let launched = outer(&lines, "launched");
    let failed = outer(&lines, "failed");
    assert_eq!(launched[0]["firing"], 1);
    assert_eq!(
        launched[0]["tokens"],
        json!([{"arc": "lobby", "place": "Level", "port": "Lobby", "id": ada, "does": "take"}])
    );
    assert_eq!(
        launched[0]["subnet_marking_stamps"],
        json!({"Level": before + 1})
    );
    assert_eq!(failed[0]["firing"], 1);
    assert_eq!(
        failed[0]["kind"], "transition_function",
        "the function refused"
    );
    assert_eq!(
        failed[0]["put_back"],
        json!([{"arc": "lobby", "place": "Level", "port": "Lobby", "id": ada}])
    );
    assert!(failed[0].get("consumed").is_none());
    assert!(failed[0].get("restored").is_none());
    assert_eq!(
        failed[0]["subnet_marking_stamps"],
        json!({"Level": before + 2})
    );
    let page = h.result("get_place_tokens", json!({"place": "Lobby", "path": path}));
    assert_eq!(page["tokens"][0]["id"], ada, "back with its id");
    assert_eq!(page["marking_stamp"], before + 2);
}

/// A read arc at a port changes who holds the token there, which the
/// subnet sees: its launch and its landing each raise the subnet's stamp
/// by one, told beside the outer one (PROTOCOL.md §12.7). A reset arc on an
/// empty port takes nothing and changes nothing there.
#[test]
fn a_read_arc_at_a_port_changes_it_and_a_reset_arc_on_an_empty_one_does_not() {
    let mut h = loaded("arcs", json!({}));
    let path = json!([{"place": "Level"}]);
    let ada = h.result(
        "inject",
        json!({"place": "Level", "port": "Lobby", "token": {"name": "Ada", "xp": 0, "fought": false}}),
    )["id"]
        .clone();
    h.send("switch_off", json!({"transition": "Refuse"}));
    let before = h.stamp(&path);
    let state = h.result("get_state", json!({}));
    let tick = |place: &str| state["marking"]["places"][place]["tokens"][0]["id"].clone();
    // Look lists the hero it reads, where she stays; Sweep's reset arc finds
    // the exit hall empty and lists nothing.
    let listed = [
        json!([{"arc": "looks", "place": "Looks", "id": tick("Looks"), "does": "take"},
               {"arc": "lobby", "place": "Level", "port": "Lobby", "id": ada, "does": "read"}]),
        json!([{"arc": "sweeps", "place": "Sweeps", "id": tick("Sweeps"), "does": "take"}]),
    ];
    let across = [
        [json!({"Level": before + 1}), json!({"Level": before + 2})],
        [Value::Null, Value::Null],
    ];
    for ((transition, tokens), across) in ["Look", "Sweep"].into_iter().zip(listed).zip(across) {
        let lines = h.send("fire", json!({"wait": true}));
        assert_eq!(
            lines.last().unwrap()["result"]["firings"][0]["transition"],
            transition
        );
        assert_eq!(
            outer(&lines, "launched")[0]["tokens"],
            tokens,
            "{transition}"
        );
        let told: Vec<Value> = outer(&lines, "launched")
            .into_iter()
            .chain(outer(&lines, "landed"))
            .map(|line| line["subnet_marking_stamps"].clone())
            .collect();
        assert_eq!(told, across, "{transition}");
    }
    assert_eq!(
        h.stamp(&path),
        before + 2,
        "the level moved at Look's launch and landing alone"
    );
}

#[test]
fn a_reader_that_follows_one_net_sees_a_change_told_by_the_other_as_a_gap() {
    // The exposed world: the encapsulated one shields its levels from the inject by
    // path at the end.
    let mut h = loaded_exposed_levels();
    let level = h.nested_id(&l1());
    let (mut world_lines, mut level_lines) = (Vec::new(), Vec::new());
    // Enter, Walk In, Fight, Win, Enter again; then one told by the level.
    let mut sends = vec![("fire", json!({"wait": true})); 5];
    sends.push((
        "inject",
        json!({"place": "Lobby", "path": l1(), "token": {"name": "Bram", "xp": 0, "fought": false}}),
    ));
    for (method, params) in sends {
        for line in h.send(method, params) {
            if line["method"] == "nested" && line["params"]["nested_id"] == level {
                level_lines.push(line["params"]["event"]["params"].clone());
            } else if line["method"].is_string() && line["method"] != "nested" {
                world_lines.push(line["params"].clone());
            }
        }
    }
    let steps = |stamps: &[Value]| -> Vec<u64> {
        let stamps: Vec<u64> = stamps
            .iter()
            .filter(|params| params.get("transitions").is_none())
            .map(|params| params["marking_stamp"].as_u64().unwrap())
            .collect();
        stamps.windows(2).map(|pair| pair[1] - pair[0]).collect()
    };
    // Walk In and Win moved the world, told by the level; each Enter the
    // level, told by the world: each reader meets the next value more than
    // one on.
    assert_eq!(steps(&world_lines), [1, 3, 1]);
    assert!(steps(&level_lines).into_iter().max().unwrap() > 1);
}

#[test]
fn a_reader_that_follows_both_nets_sees_no_stamp_skipped_in_either() {
    let mut h = loaded_levels();
    let level = h.nested_id(&l1());
    let (mut world, mut inside) = (0, 0);
    for _ in 0..5 {
        for line in h.send("fire", json!({"wait": true})) {
            let params = &line["params"];
            if line["method"] == "nested" && params["nested_id"] == level {
                let event = &params["event"];
                if event["method"] != "enabled" {
                    assert_eq!(event["params"]["marking_stamp"], inside + 1);
                    inside += 1;
                }
                if let Some(outer) = event["params"]["outer_marking_stamp"].as_u64() {
                    assert_eq!(outer, world + 1);
                    world = outer;
                }
            } else if [
                "launched", "landed", "failed", "added", "removed", "mutated", "hidden",
            ]
            .contains(&line["method"].as_str().unwrap_or(""))
            {
                assert_eq!(params["marking_stamp"], world + 1, "{line}");
                world += 1;
                if let Some(v) = params["subnet_marking_stamps"]["Level 1"].as_u64() {
                    assert_eq!(v, inside + 1);
                    inside = v;
                }
            }
        }
    }
    assert_eq!(h.stamp(&json!([])), world);
    assert_eq!(h.stamp(&l1()), inside);
}

// ----- reads during a firing ---------------------------------------------------

/// A level of `gated`: `Lobby`, its port.
fn gated_level() -> Result<Net, petritype::BuildError> {
    let mut b = NetBuilder::new();
    let lobby = b.place::<String>("Lobby");
    b.port(lobby);
    b.build()
}

/// `gated`: `Door` (Ada, Bram, Cato) `-Enter->` the `Lobby` port of the
/// subnet place `Level 1`, `Enter`'s transition function waiting at `gate`;
/// and `Level 2`, a subnet no transition touches.
fn gated(gate: &Gate) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let door = b.place::<String>("Door");
    b.seed(door, ["Ada", "Bram", "Cato"].map(str::to_owned));
    let first = b.subnet_place("Level 1", gated_level()?);
    b.subnet_place("Level 2", gated_level()?);
    let lobby = b.port_of::<String>(first, "Lobby");
    let gate = gate.clone();
    b.transition(
        "Enter",
        (TakeArc::new(door).named("door"),),
        (lobby.named("lobby").passing_on("door"),),
        move |hero: Lent<String>| {
            gate.pass();
            (hero.pass_on(),)
        },
    );
    Ok(b.build()?)
}

/// A subnet whose port an outer firing in flight reaches is read at once
/// (PROTOCOL.md §12.3), as it stands, and is not held: no `held_by`. Its
/// port shows Ada once `Enter` lands.
#[test]
fn a_subnet_is_read_at_once_while_an_outer_firing_on_its_port_is_in_flight() {
    let gate = Gate::new();
    let held = gate.clone();
    let entries = vec![NetEntry::new("gated", move |_: &Params| gated(&held))];
    let mut h = H::loaded(entries, "gated", json!({}));
    h.follow = false;
    let lines = h.send("fire", json!({"transition": "Enter"}));
    assert_eq!(
        sequence(&lines),
        ["launched", "enabled", "result"],
        "Enter answered at launch, its function held"
    );
    let enabled = outer(&lines, "enabled")[0];
    assert_eq!(
        (&enabled["transitions"], &enabled["threads"]),
        (
            &json!({"Enter": degree(0, false)}),
            &json!({"limit": 4, "in_use": [[1, 1]]})
        ),
        "Enter in flight is not enabled"
    );
    let level = h.result("get_state", json!({"path": l1()}));
    assert_eq!(level["path"], l1(), "read at once");
    assert!(
        level.get("held_by").is_none(),
        "a subnet is never held: {level}"
    );
    assert_eq!(
        level["marking"]["places"]["Lobby"]["count"], 0,
        "Ada not yet in"
    );
    let other = h.result("get_state", json!({"path": l2()}));
    assert_eq!(other["path"], l2());
    let state = h.result("get_state", json!({}));
    assert_eq!(
        state["transitions"]["Enter"]["in_flight"]
            .as_array()
            .map(Vec::len),
        Some(1)
    );
    assert_eq!(
        state["marking"]["places"]["Door"]["count"], 2,
        "Ada taken, Bram and Cato waiting"
    );
    assert_eq!(
        state["marking"]["places"]["Level 1"]["ports"]["Lobby"]["count"],
        0
    );
    let lines = h.let_go(&gate);
    assert!(
        lines.iter().any(|line| line["method"] == "landed"),
        "Enter lands: {lines:#?}"
    );
    assert!(
        lines.iter().all(|line| line.get("id").is_none()),
        "no read waited for the landing: {lines:#?}"
    );
    let level = h.result("get_state", json!({"path": l1()}));
    assert_eq!(level["marking"]["places"]["Lobby"]["count"], 1);
}

// ----- a hosted net ------------------------------------------------------------

/// A hosted `levels` world, declared exposed so that the program may put a
/// hero into a level's port by the pair, and its two subnets' nested ids.
fn hosted() -> (Host, Vec<String>) {
    let net = nets::exposed_levels(&Params::new()).expect("the world builds");
    let ids = ["Level 1", "Level 2"]
        .map(|name| {
            net.subnet(net.place_named(name).unwrap())
                .unwrap()
                .id()
                .to_string()
        })
        .to_vec();
    (Host::new("levels", net), ids)
}

/// `line` with each of `ids` written as its position and its times masked
/// ([`timeless`]), so that two worlds built alike read alike.
fn alike(line: &str, ids: &[String]) -> String {
    let mut value: Value = serde_json::from_str(line).expect("every line is JSON");
    timeless(&mut value);
    ids.iter()
        .enumerate()
        .fold(value.to_string(), |line, (at, id)| {
            line.replace(
                &format!(r#""nested_id":"{id}""#),
                &format!(r#""nested_id":"level {at}""#),
            )
        })
}

/// `value` with each `duration_ms` in it, at any depth, made `"<ms>"`, and
/// each `started_at`, `launched_at`, `last_progress_at` and clock's `now`
/// `"<time>"`: the time a transition function took, when it launched, when
/// a net last made progress and what its clock reads, read off real clocks,
/// which two hosts never share.
fn timeless(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (key, field) in map.iter_mut() {
                match key.as_str() {
                    "duration_ms" => *field = json!("<ms>"),
                    "started_at" | "launched_at" | "now" => *field = json!("<time>"),
                    "last_progress_at" if !field.is_null() => *field = json!("<time>"),
                    _ => timeless(field),
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(timeless),
        _ => {}
    }
}

fn read_all(host: &mut Host, ids: &[String]) -> Vec<String> {
    let mut asked = vec![
        r#"{"id":"s","method":"get_state"}"#.to_owned(),
        r#"{"id":"l","method":"get_log"}"#.to_owned(),
    ];
    asked.extend(ids.iter().map(|id| {
        json!({"id": "n", "method": "get_state", "params": {"nested_id": id}}).to_string()
    }));
    asked
        .iter()
        .flat_map(|request| host.request(request))
        .map(|line| alike(&line, ids))
        .collect()
}

#[test]
fn a_hosted_net_s_subnets_are_told_read_and_kept_quiet() {
    let (mut watched, watched_ids) = hosted();
    let (mut quiet, quiet_ids) = hosted();
    quiet.set_listening(false);
    let step = |host: &mut Host| {
        host.change(|net| {
            let fired = net.fire_with(None, Launch::WAIT).expect("the net can fire");
            if let Some(firing) = fired {
                assert!(
                    firing.outcome().is_some_and(Outcome::landed),
                    "nothing fails"
                );
            }
        })
        .1
    };
    // Enter, then level 1's Walk In, Fight and Win: the subnet's firings and
    // its ports, told by both nets, while one host is quiet.
    for _ in 0..4 {
        let lines = step(&mut watched);
        assert!(!lines.is_empty());
        assert_eq!(step(&mut quiet), Vec::<String>::new());
    }
    let lines: Vec<Value> = {
        let (_, lines) = watched.change(|net| {
            let level = net.place_named("Level 2").unwrap();
            let exit = net.port_ref::<Hero>(level, "Exit Hall").unwrap();
            net.put(exit, hero("Cy", true))
        });
        lines
            .iter()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    };
    let added = outer(&lines, "added");
    assert_eq!(
        (&added[0]["place"], &added[0]["port"]),
        (&json!("Level 2"), &json!("Exit Hall"))
    );
    assert!(added[0]["subnet_marking_stamps"].get("Level 2").is_some());
    quiet.change(|net| {
        let level = net.place_named("Level 2").unwrap();
        let exit = net.port_ref::<Hero>(level, "Exit Hall").unwrap();
        net.put(exit, hero("Cy", true))
    });

    quiet.set_listening(true);
    assert_eq!(
        read_all(&mut quiet, &quiet_ids),
        read_all(&mut watched, &watched_ids)
    );
    // From the switch on, the two tell alike to the end: Bram and Cato
    // through level 1, four firings each; every hero up and through level 2,
    // four each; four leaving, Cy among them; and then nothing.
    for _ in 0..25 {
        let told = |lines: Vec<String>, ids: &[String]| -> Vec<String> {
            lines.iter().map(|line| alike(line, ids)).collect()
        };
        assert_eq!(
            told(step(&mut quiet), &quiet_ids),
            told(step(&mut watched), &watched_ids)
        );
        assert_eq!(
            read_all(&mut quiet, &quiet_ids),
            read_all(&mut watched, &watched_ids)
        );
    }
    let state: Value =
        serde_json::from_str(&watched.request(r#"{"id":"s","method":"get_state"}"#)[0]).unwrap();
    assert_eq!(state["result"]["marking"]["places"]["Outside"]["count"], 4);
}

#[test]
fn the_program_may_change_a_subnet_through_its_scope_and_the_subnet_tells_it() {
    let (mut host, ids) = hosted();
    let before: Value =
        serde_json::from_str(&host.request(r#"{"id":"s","method":"get_state"}"#)[0]).unwrap();
    let world = before["result"]["marking_stamp"].as_u64().unwrap();
    let (_, lines) = host.change(|net| {
        let level = net.place_named("Level 2").unwrap();
        net.subnet_scope(level, |inside| {
            let lobby = inside.place_ref::<Hero>("Lobby").unwrap();
            inside.put(lobby, hero("Di", false))
        })
        .expect("nothing is in flight")
    });
    let lines: Vec<Value> = lines
        .iter()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(sequence(&lines), ["nested:added", "nested:enabled"]);
    let (wrapper, added) = inner(&lines, "added")[0];
    assert_eq!(
        (&wrapper["path"], &wrapper["nested_id"]),
        (&l2(), &json!(ids[1]))
    );
    assert_eq!(added["place"], "Lobby");
    assert!(
        added.get("port").is_none(),
        "the subnet names its own place alone"
    );
    assert_eq!(added["outer_marking_stamp"], world + 1);
    assert_eq!(wrapper["marking_stamp"], world + 1);
}

/// While a firing of the world with an arc on a port of `Level 1` is
/// reserved or in flight, the level is held still: an inject into it by
/// path and at the port by the pair, a launch and a cancel there, and a
/// press of the world's control that writes at the port are refused
/// `held_by_firing`, naming `Enter`, and nothing changes; a read is
/// answered. Once the firing has landed, the inject goes through.
#[test]
fn a_change_into_a_level_a_firing_on_its_port_holds_is_refused_held_by_firing() {
    for reserved in [true, false] {
        let gate = Gate::new();
        if reserved {
            gate.open();
        }
        let mut h = H::loaded(
            vec![NetEntry::new(
                "booked-level",
                booked_level(reserved, gate.clone()),
            )],
            "booked-level",
            json!({}),
        );
        h.follow = false;
        let fired = h.result("fire", json!({"transition": "Enter"}));
        let listed = if reserved { "reserved" } else { "firings" };
        assert_eq!(fired[listed][0]["transition"], "Enter", "{fired}");
        let state = if reserved {
            "is reserved"
        } else {
            "is in flight"
        };
        let held = format!(
            "is refused: the subnet of place \"Level 1\" is held still while firing 1 of \
             transition \"Enter\", which has an arc on one of its ports, {state}; the change can be made once that firing has ended"
        );
        let cy = json!({"name": "Cy", "xp": 0, "fought": false});
        for (method, params) in [
            (
                "inject",
                json!({"place": "Lobby", "path": l1(), "token": cy}),
            ),
            (
                "inject",
                json!({"place": "Level 1", "port": "Lobby", "token": cy}),
            ),
            ("launch", json!({"transition": "Walk In", "path": l1()})),
            ("cancel", json!({"transition": "Walk In", "path": l1()})),
            ("press", json!({"control": "add"})),
        ] {
            let case = format!("reserved {reserved}, {method} {params}");
            let lines = h.send(method, params);
            let error = &lines.last().unwrap()["error"];
            assert_eq!(error["code"], "held_by_firing", "{case}: {lines:#?}");
            let message = error["message"].as_str().unwrap();
            assert!(message.ends_with(&held), "{case}: {message}");
        }
        let lobby = h.result("get_place_tokens", json!({"place": "Lobby", "path": l1()}));
        assert_eq!(
            lobby["count"], 0,
            "nothing changed, and the read is answered"
        );

        if reserved {
            h.result("launch", json!({"transition": "Enter", "wait": true}));
        } else {
            h.let_go(&gate);
        }
        assert_eq!(
            h.result(
                "inject",
                json!({"place": "Lobby", "path": l1(), "token": cy})
            )["status"],
            "injected"
        );
        assert_eq!(
            h.result(
                "inject",
                json!({"place": "Level 1", "port": "Lobby", "token": cy})
            )["status"],
            "injected"
        );
        assert_eq!(
            h.result("press", json!({"control": "add"}))["status"],
            "pressed"
        );
    }
}
