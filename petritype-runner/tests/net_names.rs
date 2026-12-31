//! How the runner's text names a net, a place and a transition, `Owner`
//! driven directly with a fixed clock. A net is named
//! by the name `load` gave the loaded net, by template and nested id or by
//! nested id alone an inner one, and by its template, `(not loaded)`, or as
//! `a net that is not loaded`, `that net` again, one that is not loaded; a
//! place or a transition by its name alone, a transition with no name by
//! its id. So does the text of a failed firing in `failed`, `nested`, the
//! answer that names the firing, `execution_stopped` and the log, whether the runner, a control or the
//! host program made the firing: a refusal a transition function met, or a
//! library error it returned. So do a choice that could not be made, the
//! loaded net's or an inner net's, and an `inject`'s answer. A sweep holds
//! that none of these says the core's `NetId(7)`, or an id beside a name.
//! The `encapsulated_net` answers of `inject` are `encapsulated_nets.rs`'s.

use std::time::Duration;

use petritype::control::Control;
use petritype::{
    Command, Guard, Launch, Lent, Net, NetBuilder, NetError, Offered, Outcome, Params, PassOn,
    Placement, PlacementFunction, Priority, Reach, Selector, TakeArc, Templates,
};
use petritype_runner::protocol::Request;
use petritype_runner::{Host, Input, LoadError, NetEntry, Outgoing, Owner};
use serde_json::{Value, json};

use crate::gate;

use gate::{Wakes, settle};

// ----- the harness -------------------------------------------------------------

/// An owner over [`entries`]: ids `"1"`, `"2"`, ... in order, each request
/// followed while a firing is in flight, each transition function's return
/// fed as the owner's wake tells it, and every tick asked for given.
struct H {
    owner: Owner,
    wakes: Wakes,
    next: u64,
}

impl H {
    /// An owner over [`entries`], nothing loaded.
    fn new() -> H {
        let mut owner = Owner::new(entries(), Default::default(), Duration::from_secs(30));
        let wakes = Wakes::of(&mut owner);
        H {
            owner,
            wakes,
            next: 0,
        }
    }

    fn loaded(net: &str) -> H {
        let mut h = H::new();
        let lines = h.send("load", json!({"net": net, "threads": 4}));
        assert_eq!(
            lines.last().unwrap()["result"]["status"],
            "loaded",
            "{lines:#?}"
        );
        h
    }

    fn feed(&mut self, input: Input) -> Vec<Value> {
        settle(&mut self.owner, &self.wakes, input, true)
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

    /// The texts of a firing that failed, made by `fire`, then by `start`
    /// (whose run stops on it), then read back with `get_log`: each
    /// `failed` or `nested` `failed`, the error of the firing the answer to
    /// `fire` names, the `execution_stopped`, and each log entry's `error`.
    fn failure_texts(&mut self) -> Vec<String> {
        let mut lines = self.send("fire", json!({"wait": true}));
        lines.extend(self.send("start", json!({})));
        lines.extend(self.send("get_log", json!({})));
        texts(&lines)
    }
}

/// Every text of `lines` that can name a net: the error of each `failed`,
/// lifted or not, of each firing an answer names, each
/// `execution_stopped`'s message, each error answer's message, and each log
/// entry's error.
fn texts(lines: &[Value]) -> Vec<String> {
    let mut texts = Vec::new();
    let mut push = |text: &Value| {
        texts.push(text.as_str().expect("a text").to_owned());
    };
    for line in lines {
        let params = &line["params"];
        match line["method"].as_str() {
            Some("failed") => push(&params["error"]),
            Some("nested") if params["event"]["method"] == "failed" => {
                push(&params["event"]["params"]["error"]);
            }
            Some("execution_stopped") if !params["message"].is_null() => push(&params["message"]),
            _ => {}
        }
        if let Some(message) = line.get("error").map(|error| &error["message"]) {
            push(message);
        }
        for entry in line["result"]["entries"].as_array().into_iter().flatten() {
            if !entry["error"].is_null() {
                push(&entry["error"]);
            }
        }
        for firing in line["result"]["firings"].as_array().into_iter().flatten() {
            if !firing["error"].is_null() {
                push(&firing["error"]);
            }
        }
    }
    texts
}

/// How the wire names the inner net `net`, an entry of a token's `nets` or
/// a subnet place's `subnet`.
fn wire_name(net: &Value) -> String {
    let id = net["nested_id"].as_str().expect("a nested id");
    match net["template"].as_str() {
        Some(template) => format!("net {template:?} (nested_id {id})"),
        None => format!("the net with nested_id {id}"),
    }
}

/// The first net of the first token of `place` in a `get_state` answer, or
/// a subnet place's subnet.
fn inner(state: &Value, place: &str) -> Value {
    let entry = &state["marking"]["places"][place];
    match entry.get("subnet") {
        Some(subnet) => subnet.clone(),
        None => entry["tokens"][0]["nets"][0].clone(),
    }
}

// ----- the sentences, as the core words them -----------------------------------

fn put_outside(place: &str, net: &str) -> String {
    format!(
        "cannot put a token into {place:?} from outside {net}, which is encapsulated: from outside it, \
         tokens are written only at its ports, and {place:?} is not one. Mark the place as a \
         port, start the net with the token in its definition, or declare the net exposed"
    )
}

/// A transition function's put at `place`, no port of `net` and in no reach
/// of its arc: both are told.
fn put_unreached(place: &str, net: &str) -> String {
    format!(
        "{}; also, the arc that hands the transition function {net} does not name place {place:?} \
         in its reaching, and a transition function changes only the places its arc reaches. \
         Name it there, .reaching([{place:?}]), beside any place the arc names already",
        put_outside(place, net)
    )
}

/// `again` is how the sentence names the encapsulated net around after `around`.
fn put_inside(place: &str, net: &str, around: &str, again: &str) -> String {
    format!(
        "cannot put a token into {place:?} of {net}: the net is inside {around}, which is \
         encapsulated, so from outside {again} nothing inside it is written. Put the token at a port \
         of {again} and let one of its transitions carry it in, or declare {again} exposed"
    )
}

fn import_inside(net: &str, around: &str, again: &str) -> String {
    format!(
        "cannot import a marking into {net}: the net is inside {around}, which is encapsulated, and an \
         import replaces the tokens of every place, so from outside {again} it is not done. \
         Import a marking into {again} as a whole, which loads the nets inside it, or declare \
         {again} exposed"
    )
}

fn undeclared(place: &str, net: &str) -> String {
    format!(
        "cannot put a token into {place:?} of {net} from a transition function: the arc that hands \
         the function the net does not name the place in its reaching. Name it there, \
         .reaching([{place:?}]), beside any place the arc names already"
    )
}

fn deeper(place: &str, net: &str) -> String {
    format!(
        "cannot put a token into {place:?} of {net} from a transition function: the net is inside \
         the net the function holds, and an arc's reaching names ports of the net it hands over, \
         not of the nets inside it. Put the token at a port of the net the function holds, and let \
         a transition of that net carry it further in"
    )
}

// ----- the nets ---------------------------------------------------------------

/// An encapsulated post: `Inbox`, its port, and `Ledger`. Exposed when `exposed` is.
fn post(exposed: bool) -> Result<Net, petritype::BuildError> {
    let mut b = NetBuilder::new();
    let inbox = b.place::<String>("Inbox");
    let ledger = b.place::<String>("Ledger");
    b.serializable(inbox);
    b.serializable(ledger);
    b.port(inbox);
    if exposed {
        b.exposed();
    }
    b.build()
}

/// An encapsulated unit: ports `Orders In` and `Shots Out`, `Ledger`, `Gears`
/// with a transition `Turn`, and a subnet place `Bay` holding an encapsulated net
/// whose port is `Dock`.
fn unit() -> Result<Net, petritype::BuildError> {
    let mut bay = NetBuilder::new();
    let dock = bay.place::<String>("Dock");
    bay.port(dock);
    let bay = bay.build()?;
    let mut b = NetBuilder::new();
    let orders_in = b.place::<String>("Orders In");
    let shots_out = b.place::<String>("Shots Out");
    let ledger = b.place::<String>("Ledger");
    let gears = b.place::<u32>("Gears");
    b.serializable(orders_in);
    b.serializable(shots_out);
    b.serializable(ledger);
    b.port(orders_in);
    b.port(shots_out);
    b.subnet_place("Bay", bay);
    b.transition(
        "Turn",
        (TakeArc::new(gears).named("gears"),),
        (),
        |_: Lent<u32>| (),
    );
    b.build()
}

/// An encapsulated berth: `Cabins`, a driven place of nets holding an exposed post.
fn berth() -> Result<Net, petritype::BuildError> {
    let mut b = NetBuilder::new();
    let cabins = b.place_nested::<Net>("Cabins");
    b.autonomous(cabins, false);
    b.seed(cabins, [post(true)?]);
    b.build()
}

/// `Unit` and `Post`, as the free functions build them.
fn templates() -> Templates {
    let mut templates = Templates::new();
    templates.register("Unit", |_: &Params| unit());
    templates.register("Post", |_: &Params| post(false));
    templates
}

fn from(template: &str) -> Net {
    templates()
        .build(template, &Params::new())
        .expect("a template")
}

/// `f` with the first net of the first token of `place` of `net`.
fn first<R>(net: &mut Net, place: &str, f: impl FnOnce(&mut Net) -> R) -> R {
    let place = net.place_named(place).expect("the place");
    let (token, _) = net.tokens(place).next().expect("a token");
    net.nested_scope(place, token, |nets| f(&mut *nets[0].1))
        .expect("a place of nets")
}

/// What the transition function of `Use` writes into the net it holds,
/// through its loan, or does with a net it builds.
#[derive(Clone, Copy)]
enum Act {
    /// Puts into `Shots Out`, a port its arc does not name.
    Undeclared,
    /// Puts into `Ledger`, which is no port.
    NotAPort,
    /// Puts into `Dock` of the subnet in `Bay`.
    Deeper,
    /// Builds an encapsulated post, by the template `Post` when `true`, and puts
    /// into its `Ledger`.
    Builds(bool),
    /// Builds an encapsulated berth and puts into its cabin's `Inbox`.
    BuildsAround,
    /// Builds an encapsulated berth and imports a marking into its cabin.
    BuildsImport,
}

/// An exposed net whose `Use` lends its transition function `held` through
/// an arc naming `Orders In`, twice over (`Orders` holds two orders), and
/// the function does `act`.
fn field(act: Act, held: Net) -> Result<Net, LoadError> {
    holding(
        held,
        move |order: &str, lent: &Lent<Net>| -> Result<(), NetError> {
            let order = order.to_owned();
            let held = lent.net();
            let put = |net: &mut Net, place: &str, order: String| {
                let place = net.place_ref::<String>(place).expect("the place");
                net.try_put(place, order).map(drop)
            };
            match act {
                Act::Undeclared => {
                    let place = held.place_ref::<String>("Shots Out").expect("Shots Out");
                    held.put(place, order)
                }
                Act::NotAPort => {
                    let place = held.place_ref::<String>("Ledger").expect("Ledger");
                    held.put(place, order)
                }
                Act::Deeper => {
                    let bay = held.place_named("Bay").expect("Bay");
                    let dock = held
                        .subnet(bay)
                        .and_then(|bay| bay.place_ref::<String>("Dock"))
                        .expect("Dock");
                    held.put(dock, order)
                }
                Act::Builds(templated) => {
                    let mut built = if templated {
                        from("Post")
                    } else {
                        post(false).expect("a post")
                    };
                    put(&mut built, "Ledger", order)
                }
                Act::BuildsAround => {
                    let mut built = berth().expect("a berth");
                    first(&mut built, "Cabins", |cabin| put(cabin, "Inbox", order))
                }
                Act::BuildsImport => {
                    let mut built = berth().expect("a berth");
                    let marking = first(&mut built, "Cabins", |cabin| {
                        cabin.export_marking().expect("a marking")
                    });
                    first(&mut built, "Cabins", |cabin| cabin.import_marking(&marking)).map_err(
                        |error| match error {
                            petritype::CommandError::Net(error) => error,
                            other => panic!("not a refusal: {other}"),
                        },
                    )
                }
            }
        },
    )
}

/// An exposed net whose `Use` takes `held` through an arc naming
/// `Orders In`, twice over (`Orders` holds two orders), lends it to its
/// transition function, which does what `function` does, with an error of
/// its own type, and passes it on to where it was.
fn holding<E: std::error::Error + Send + Sync + 'static>(
    held: Net,
    function: impl Fn(&str, &Lent<Net>) -> Result<(), E> + Send + Sync + 'static,
) -> Result<Net, LoadError> {
    holding_reaching(held, vec!["Orders In".into()], function)
}

/// [`holding`], its arc's reach `reach` in place of `Orders In`.
fn holding_reaching<E: std::error::Error + Send + Sync + 'static>(
    held: Net,
    reach: Vec<Reach>,
    function: impl Fn(&str, &Lent<Net>) -> Result<(), E> + Send + Sync + 'static,
) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let orders = b.place::<String>("Orders");
    let field = b.place_nested::<Net>("Field");
    b.serializable(orders);
    b.seed(orders, ["Hold".to_owned(), "Hold".to_owned()]);
    b.seed(field, [held]);
    b.autonomous(field, false);
    b.exposed();
    b.transition(
        "Use",
        (
            TakeArc::new(orders).named("orders"),
            TakeArc::new(field).reaching(reach).named("field"),
        ),
        (field.named("field").passing_on("field"),),
        move |order: Lent<String>, net: Lent<Net>| -> Result<(PassOn<Net>,), E> {
            function(&order, &net)?;
            Ok((net.pass_on(),))
        },
    );
    let mut net = b.build()?;
    net.had_its_turn();
    Ok(net)
}

/// An exposed net whose `Depots` hold a `field` doing `NotAPort`: its `Use`
/// fires inside, as an inner firing.
fn depots() -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let depots = b.place_nested::<Net>("Depots");
    b.seed(depots, [field(Act::NotAPort, unit()?)?]);
    b.exposed();
    let mut net = b.build()?;
    net.had_its_turn();
    Ok(net)
}

/// An exposed net with an encapsulated post in `Sacks`, whose control `forge` fires
/// `Forge`, a transition whose function is refused a write to the post's
/// `Ledger`.
fn panel() -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let sacks = b.place_nested::<Net>("Sacks");
    let orders = b.place::<String>("Orders");
    b.autonomous(sacks, false);
    b.seed(sacks, [post(false)?]);
    b.seed(orders, ["IOU".to_owned()]);
    b.exposed();
    b.transition(
        "Forge",
        (
            TakeArc::new(orders).named("orders"),
            TakeArc::new(sacks).named("sacks"),
        ),
        (sacks.named("sacks").passing_on("sacks"),),
        |order: Lent<String>, post: Lent<Net>| -> Result<(PassOn<Net>,), NetError> {
            let ledger = post.place_ref::<String>("Ledger").expect("Ledger");
            post.net().put(ledger, (*order).clone())?;
            Ok((post.pass_on(),))
        },
    );
    b.control(Control::button("forge", "Forge", |_, net: &Net| {
        let forge = net.transition_named("Forge").expect("Forge");
        Ok(Some(Command::fire(forge)))
    }));
    let mut net = b.build()?;
    net.had_its_turn();
    Ok(net)
}

/// A wheel whose one transition, `Turn`, has a priority of NaN.
fn wheel() -> Result<Net, petritype::BuildError> {
    let mut b = NetBuilder::new();
    let spokes = b.place::<u32>("Spokes");
    b.seed(spokes, [1]);
    b.transition(
        "Turn",
        (TakeArc::new(spokes).named("spokes"),),
        (),
        |_: Lent<u32>| (),
    )
    .priority(Priority::function("wobble", ("spokes",), |_: &u32| {
        f64::NAN
    }));
    b.build()
}

/// A cart with a wheel in `Wheels`, by the template `Wheel` when
/// `templated` is.
fn cart(templated: bool) -> Result<Net, LoadError> {
    let wheel = if templated {
        let mut templates = Templates::new();
        templates.register("Wheel", |_: &Params| wheel());
        templates
            .build("Wheel", &Params::new())
            .map_err(|error| LoadError::Other(error.to_string()))?
    } else {
        wheel()?
    };
    let mut b = NetBuilder::new();
    let wheels = b.place_nested::<Net>("Wheels");
    b.seed(wheels, [wheel]);
    b.exposed();
    let mut net = b.build()?;
    net.had_its_turn();
    Ok(net)
}

/// An encapsulated net with an encapsulated bare post in `Sacks`, for an `inject`.
fn office() -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let sacks = b.place_nested::<Net>("Sacks");
    b.autonomous(sacks, false);
    b.seed(sacks, [post(false)?]);
    let inbox = b.place::<String>("Inbox");
    b.serializable(inbox);
    b.place::<String>("Ledger");
    b.port(inbox);
    let mut net = b.build()?;
    net.had_its_turn();
    Ok(net)
}

/// An exposed net with `Inbox`, serializable, and `Notes`, not.
fn notes() -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let inbox = b.place::<String>("Inbox");
    b.serializable(inbox);
    b.place::<String>("Notes");
    b.exposed();
    Ok(b.build()?)
}

/// A wheel whose selector chooses `chosen` of its `Turn` and `Brake`,
/// `Brake` never enabled.
fn chooser(chosen: &'static str) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let spokes = b.place::<u32>("Spokes");
    b.seed(spokes, [1]);
    let turn = b
        .transition(
            "Turn",
            (TakeArc::new(spokes).named("spokes"),),
            (),
            |_: Lent<u32>| (),
        )
        .id();
    let brake = b
        .transition(
            "Brake",
            (TakeArc::new(spokes).named("spokes"),),
            (),
            |_: Lent<u32>| (),
        )
        .guard(Guard::function("never", ("spokes",), |_: &u32| false))
        .id();
    let chosen = match chosen {
        "Turn" => turn,
        "Brake" => brake,
        id => id.parse().expect("a name or an id"),
    };
    b.selector(Selector::function("chooser", (), move |_: &[Offered]| {
        Some(chosen)
    }));
    Ok(b.build()?)
}

/// An exposed net with `Ledger`, serializable, and `Notes`, not, both of
/// strings, and `Spokes` with a transition `Turn` that has nothing to take.
fn ledger() -> Result<Net, petritype::BuildError> {
    let mut b = NetBuilder::new();
    let ledger = b.place::<String>("Ledger");
    b.serializable(ledger);
    b.place::<String>("Notes");
    let spokes = b.place::<u32>("Spokes");
    b.transition(
        "Turn",
        (TakeArc::new(spokes).named("spokes"),),
        (),
        |_: Lent<u32>| (),
    );
    b.exposed();
    b.build()
}

/// What a transition function that holds a `ledger` does to it through its
/// loan, or to a `ledger` it builds, failing with an error of the library's
/// own. A function writes into the net it holds only through its loan,
/// which has no JSON command and no subnet to open, so those are done on a
/// net it builds.
fn on_ledger(act: &'static str) -> Result<Net, LoadError> {
    let extend = |place: &str, token: Value| {
        ledger()
            .expect("a ledger")
            .apply_json(petritype::JsonCommand::Extend {
                place: place.into(),
                tokens: vec![token],
            })
            .map(drop)
    };
    match act {
        "json" => holding(ledger()?, move |_, _| extend("Ledger", json!(7))),
        "notes" => holding(ledger()?, move |_, _| extend("Notes", json!("x"))),
        // The arc names the place the transition function removes from,
        // with a removal.
        "no-token" => holding_reaching(
            ledger()?,
            vec![Reach::new("Ledger").removes_at_most_any()],
            |_, lent| {
                let held = lent.net();
                let ledger = held.place_ref::<String>("Ledger").expect("Ledger");
                let gone: petritype::TokenId = serde_json::from_value(json!(99)).expect("an id");
                held.remove(ledger, gone).map(drop)
            },
        ),
        "not-subnet" => holding(ledger()?, |_, _| {
            let mut built = ledger().expect("a ledger");
            let ledger = built.place_named("Ledger").expect("Ledger");
            built.subnet_scope(ledger, |_| ())
        }),
        // An import into a net the transition function built, refused for a
        // firing in flight in its subnet, which the error names by where it
        // is.
        "in-flight" => holding(ledger()?, |_, _| {
            let mut yard = NetBuilder::new();
            let spokes = yard.place::<u32>("Spokes");
            yard.seed(spokes, [1]);
            yard.transition(
                "Turn",
                (TakeArc::new(spokes).named("spokes"),),
                (),
                |_: Lent<u32>| (),
            );
            yard.exposed();
            let mut b = NetBuilder::new();
            b.subnet_place("Yard", yard.build().expect("a yard"));
            b.exposed();
            let mut built = b.build().expect("a net");
            let place = built.place_named("Yard").expect("Yard");
            built
                .subnet_scope(place, |yard| {
                    let turn = yard.transition_named("Turn").expect("Turn");
                    yard.fire(turn).map(drop)
                })
                .and_then(|launched| launched)
                .expect("launched, and left in flight");
            built.import_marking(&petritype::Marking::new())
        }),
        "not-enabled" => holding(ledger()?, |_, _| {
            let mut built = ledger().expect("a ledger");
            let turn = built.transition_named("Turn").expect("Turn");
            built.fire(turn).map(drop)
        }),
        _ => unreachable!("{act}"),
    }
}

/// A net whose `Weigh` takes from `Inbox`, which holds two, and gives
/// what it took along an arc into `Elsewhere`, which is not one of its
/// output arcs.
fn weigh() -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let uploads = b.place::<u32>("Uploads");
    let elsewhere = b.place::<u32>("Elsewhere").named("elsewhere").arc_ref();
    b.seed(inbox, [1, 2]);
    b.transition(
        "Weigh",
        (TakeArc::new(inbox).named("inbox"),),
        (uploads.named("uploads").passing_on("inbox").at_least(0),),
        (|n: Lent<u32>| n.pass_on()).placement_function("astray", move |n: PassOn<u32>| {
            Placement::new().along(&elsewhere, n)
        }),
    );
    Ok(b.build()?)
}

fn entries() -> Vec<NetEntry> {
    vec![
        NetEntry::new("function-json", |_| on_ledger("json")),
        NetEntry::new("function-notes", |_| on_ledger("notes")),
        NetEntry::new("function-no-token", |_| on_ledger("no-token")),
        NetEntry::new("function-not-subnet", |_| on_ledger("not-subnet")),
        NetEntry::new("function-not-enabled", |_| on_ledger("not-enabled")),
        NetEntry::new("function-in-flight", |_| on_ledger("in-flight")),
        NetEntry::new("weigh", |_| weigh()),
        NetEntry::new("notes", |_| notes()),
        NetEntry::new("wheel", |_| Ok(wheel()?)),
        NetEntry::new("chooser", |_| chooser("Brake")),
        NetEntry::new("chooser-nowhere", |_| chooser("9")),
        NetEntry::new("undeclared", |_| field(Act::Undeclared, unit()?)),
        NetEntry::new("undeclared-unit", |_| field(Act::Undeclared, from("Unit"))),
        // A removal where the reach states none, and a put where it states a
        // removal alone: each refused as made, naming the net held.
        NetEntry::new("removes-unstated", |_| {
            holding(unit()?, |_, lent| {
                let held = lent.net();
                let tray = held.place_ref::<String>("Orders In").expect("Orders In");
                let any: petritype::TokenId = serde_json::from_value(json!(99)).expect("an id");
                held.remove(tray, any).map(drop)
            })
        }),
        NetEntry::new("puts-unstated", |_| {
            holding_reaching(
                unit()?,
                vec![Reach::new("Orders In").removes_at_most_any()],
                |order, lent| {
                    let held = lent.net();
                    let tray = held.place_ref::<String>("Orders In").expect("Orders In");
                    held.put(tray, order.to_owned())
                },
            )
        }),
        NetEntry::new("not-a-port", |_| field(Act::NotAPort, unit()?)),
        NetEntry::new("deeper", |_| field(Act::Deeper, unit()?)),
        NetEntry::new("builds", |_| field(Act::Builds(false), unit()?)),
        NetEntry::new("builds-post", |_| field(Act::Builds(true), unit()?)),
        NetEntry::new("builds-around", |_| field(Act::BuildsAround, unit()?)),
        NetEntry::new("builds-import", |_| field(Act::BuildsImport, unit()?)),
        NetEntry::new("depots", |_| depots()),
        NetEntry::new("panel", |_| panel()),
        NetEntry::new("cart", |_| cart(false)),
        NetEntry::new("cart-wheel", |_| cart(true)),
        NetEntry::new("office", |_| office()),
        NetEntry::new("busy", |_| refusing(|| busy_yard(None, None))),
        NetEntry::new("busy-ship", |_| refusing(|| busy_yard(Some("Ship"), None))),
        NetEntry::new("busy-crate", |_| refusing(|| busy_yard(None, Some(None)))),
        NetEntry::new("busy-ship-crate", |_| {
            refusing(|| busy_yard(Some("Ship"), Some(Some("Crate"))))
        }),
        NetEntry::new("not-reserved", |_| refusing(|| launch_nothing(None))),
        NetEntry::new("not-reserved-ship", |_| {
            refusing(|| launch_nothing(Some("Ship")))
        }),
        NetEntry::new("due-first", |_| refusing(|| advance_past(None))),
        NetEntry::new("due-first-till", |_| {
            refusing(|| advance_past(Some("Till")))
        }),
        NetEntry::new("not-outermost", |_| refusing(advance_inside)),
        NetEntry::new("thread-unavailable", |_| refusing(no_thread)),
        NetEntry::new("in-flight", |_| removes_a_busy_crate(None, false)),
        NetEntry::new("in-flight-crate", |_| {
            removes_a_busy_crate(Some("Crate"), false)
        }),
        NetEntry::new("in-flight-deeper", |_| removes_a_busy_crate(None, true)),
        NetEntry::new("below-minimum", |_| removes_below_minimum(None)),
        NetEntry::new("below-minimum-bay", |_| removes_below_minimum(Some("Bay"))),
        NetEntry::new("removes-twice", |_| removes_twice()),
        NetEntry::new("foreign-place", |_| refusing(foreign_place)),
        NetEntry::new("foreign-transition", |_| refusing(foreign_transition)),
        NetEntry::new("not-due", |_| refusing(fire_before_due)),
        NetEntry::new("foreign-firing", |_| refusing(wait_for_a_foreign_firing)),
        NetEntry::new("run-stopped", |_| {
            holding(ledger()?, |_, _| run_that_fails())
        }),
        NetEntry::new("builds-busy", |_| {
            holding(ledger()?, |_, _| given_a_busy_net(None).map(drop))
        }),
        NetEntry::new("controls", |_| controls()),
        NetEntry::new("busy-factory", |_| Ok(given_a_busy_net(None)?)),
        NetEntry::new("busy-factory-crate", |_| {
            Ok(given_a_busy_net(Some("Crate"))?)
        }),
    ]
}

/// What `build` builds, by the template `template` where one is given,
/// and else bare.
fn templated(
    template: Option<&'static str>,
    build: impl Fn() -> Result<Net, petritype::BuildError> + Send + Sync + 'static,
) -> Net {
    let Some(template) = template else {
        return build().expect("a net");
    };
    let mut templates = Templates::new();
    templates.register(template, move |_: &Params| build());
    templates
        .build(template, &Params::new())
        .expect("the template builds")
}

/// A net whose `Use` fails each time with the library's refusal `refused`
/// gives the transition function, which meets it on a net it built.
fn refusing(
    refused: impl Fn() -> Result<(), NetError> + Send + Sync + 'static,
) -> Result<Net, LoadError> {
    holding(ledger()?, move |_, _| refused())
}

/// A net whose `Work`, inline, takes the token of `Bin` and waits for its
/// launch.
fn worker() -> Result<Net, petritype::BuildError> {
    let mut b = NetBuilder::new();
    let bin = b.place::<u32>("Bin");
    b.seed(bin, [1]);
    b.transition(
        "Work",
        (TakeArc::new(bin).named("bin"),),
        (),
        |_: Lent<u32>| (),
    )
    .inline()
    .waits_for_launch();
    b.build()
}

/// A net whose place `place` has a token that carries `inner`.
fn carrying(place: &str, inner: Net) -> Result<Net, petritype::BuildError> {
    let mut b = NetBuilder::new();
    let place = b.place_nested::<Net>(place);
    b.seed(place, [inner]);
    b.exposed();
    b.build()
}

/// `f` with the innermost net of `net` down the places `places`, each the
/// first net of the first token of each.
fn deepest<R>(net: &mut Net, places: &[&str], f: impl FnOnce(&mut Net) -> R) -> R {
    match places {
        [] => f(net),
        [place, rest @ ..] => first(net, place, |inner| deepest(inner, rest, f)),
    }
}

/// A transition function's own yard, whose token at `Yard` carries a
/// ship, by the template given or bare, its worker reserved; or, for
/// `deeper`, a ship carrying at `Crates` a crate, by its template or bare,
/// whose worker is reserved. `Unload` would take the ship: refused, the
/// ship's net busy.
fn busy_yard(
    ship: Option<&'static str>,
    deeper: Option<Option<&'static str>>,
) -> Result<(), NetError> {
    let busy = |template| templated(template, worker);
    let (ship, way): (Net, &[&str]) = match deeper {
        None => (busy(ship), &["Yard"]),
        Some(crate_template) => {
            let inner = std::sync::Mutex::new(Some(busy(crate_template)));
            let ship = templated(ship, move || {
                carrying("Crates", inner.lock().unwrap().take().expect("once"))
            });
            (ship, &["Yard", "Crates"])
        }
    };
    let mut b = NetBuilder::new();
    let yard = b.place_nested::<Net>("Yard");
    b.seed(yard, [ship]);
    let unload = b
        .transition(
            "Unload",
            (TakeArc::new(yard).named("ship"),),
            (),
            |_: Lent<Net>| (),
        )
        .inline()
        .id();
    let mut net = b.build().expect("a yard");
    deepest(&mut net, way, |busy| {
        let work = busy.transition_named("Work").expect("Work");
        busy.fire(work).expect("reserved").expect("named");
    });
    net.fire(unload).map(drop)
}

/// A launch of a transition of a transition function's own net, built by
/// the template given or bare, with nothing reserved.
fn launch_nothing(template: Option<&'static str>) -> Result<(), NetError> {
    let mut net = templated(template, worker);
    let work = net.transition_named("Work").expect("Work");
    net.launch(work, petritype::control::Value::None).map(drop)
}

/// A till whose `Ring`, inline, is due ten seconds after it is enabled.
fn till() -> Result<Net, petritype::BuildError> {
    let mut b = NetBuilder::new();
    let bell = b.place::<u32>("Bell");
    b.seed(bell, [1]);
    b.transition(
        "Ring",
        (TakeArc::new(bell).named("bell"),),
        (),
        |_: Lent<u32>| (),
    )
    .inline()
    .timing(petritype::Timing::after(Duration::from_secs(10)));
    b.build()
}

/// An advance of a transition function's own net, on a clock that stands
/// still, past a till at `Tills`, by the template given or bare, due first.
fn advance_past(template: Option<&'static str>) -> Result<(), NetError> {
    let mut b = NetBuilder::new();
    let tills = b.place_nested::<Net>("Tills");
    b.seed(tills, [templated(template, till)]);
    b.clock(petritype::Clock::simulated(
        std::time::SystemTime::UNIX_EPOCH,
    ));
    let mut net = b.build().expect("a net");
    net.advance_by(Duration::from_secs(20)).map(drop)
}

/// An advance of the till a transition function's own net carries, which
/// goes by its net's clock.
fn advance_inside() -> Result<(), NetError> {
    let mut net = carrying("Tills", till().expect("a till")).expect("a net");
    first(&mut net, "Tills", |till| till.advance().map(drop))
}

/// An unnamed `fire` of a transition function's own net, whose cart at
/// `Wheels` has a wheel to turn on a thread, where no thread can be had.
fn no_thread() -> Result<(), NetError> {
    let mut wheel = NetBuilder::new();
    let spokes = wheel.place::<u32>("Spokes");
    wheel.seed(spokes, [1]);
    wheel.transition(
        "Turn",
        (TakeArc::new(spokes).named("spokes"),),
        (),
        |_: Lent<u32>| (),
    );
    let mut wheel = wheel.build().expect("a wheel");
    wheel.set_thread_starter(|_| Err(std::io::Error::other("no threads here")));
    let mut net = carrying("Wheels", wheel).expect("a cart");
    net.fire(None).map(drop)
}

/// An exposed net whose `Field` holds an encapsulated hangar, whose port
/// `Dock` holds a crate, by the template given or bare, a worker, or, for
/// `deeper`, a net carrying a worker at `Boxes`; and `Use`, which takes on
/// the hangar, its transition function removing the crate: refused once a
/// deep step has reserved the worker's `Work`.
fn removes_a_busy_crate(template: Option<&'static str>, deeper: bool) -> Result<Net, LoadError> {
    let crate_net = if deeper {
        templated(template, || carrying("Boxes", worker()?))
    } else {
        templated(template, worker)
    };
    let mut hangar = NetBuilder::new();
    let dock = hangar.place_nested::<Net>("Dock");
    hangar.port(dock);
    hangar.seed(dock, [crate_net]);
    let mut b = NetBuilder::new();
    let field = b.place_nested::<Net>("Field");
    b.seed(field, [hangar.build()?]);
    b.exposed();
    b.transition(
        "Use",
        (TakeArc::new(field)
            .reaching([Reach::new("Dock").removes_at_most_any()])
            .named("field"),),
        (field.named("field").passing_on("field"),),
        |lent: Lent<Net>| -> Result<(PassOn<Net>,), NetError> {
            let held = lent.net();
            let dock = held.place_ref::<Net>("Dock").expect("Dock");
            let (crate_token, _) = held.tokens(dock.id()).next().expect("a crate");
            held.remove(dock, crate_token)?;
            Ok((lent.pass_on(),))
        },
    )
    .inline();
    let mut net = b.build()?;
    net.had_its_turn();
    Ok(net)
}

/// A `Use` that takes on a bay, by the template given or bare, whose
/// port `Bay` keeps one token, and removes that token: refused as the
/// firing lands.
fn removes_below_minimum(template: Option<&'static str>) -> Result<Net, LoadError> {
    let bay = templated(template, || {
        let mut b = NetBuilder::new();
        let bay = b.place::<u32>("Bay");
        b.port(bay);
        b.minimum(bay, 1);
        b.seed(bay, [1]);
        b.build()
    });
    holding_reaching(
        bay,
        vec![Reach::new("Bay").removes_at_most_any()],
        |_, lent| -> Result<(), NetError> {
            let held = lent.net();
            let bay = held.place_ref::<u32>("Bay").expect("Bay");
            let (token, _) = held.tokens(bay.id()).next().expect("a token");
            held.remove(bay, token).map(drop)
        },
    )
}

/// An encapsulated till: `Drawer`, its port, holds one number.
fn till_drawer() -> Result<Net, petritype::BuildError> {
    let mut b = NetBuilder::new();
    let drawer = b.place::<u32>("Drawer");
    b.port(drawer);
    b.seed(drawer, [1]);
    b.build()
}

/// A `Use` that takes on a till and removes its drawer's token twice.
fn removes_twice() -> Result<Net, LoadError> {
    holding_reaching(
        till_drawer()?,
        vec![Reach::new("Drawer").removes_at_most_any()],
        |_, lent| -> Result<(), NetError> {
            let held = lent.net();
            let drawer = held.place_ref::<u32>("Drawer").expect("Drawer");
            let (token, _) = held.tokens(drawer.id()).next().expect("a token");
            held.remove(drawer, token)?;
            held.remove(drawer, token).map(drop)
        },
    )
}

/// A put into a transition function's own net at a place of another net.
fn foreign_place() -> Result<(), NetError> {
    let mut other = NetBuilder::new();
    let shelf = other.place::<u32>("Shelf");
    let mut net = NetBuilder::new().build().expect("a net");
    net.try_put(shelf, 1).map(drop)
}

/// A fire of a transition function's own net naming a transition of
/// another net.
fn foreign_transition() -> Result<(), NetError> {
    let other = till().expect("a till");
    let ring = other.transition_named("Ring").expect("Ring");
    let mut net = NetBuilder::new().build().expect("a net");
    net.fire(ring).map(drop)
}

/// A fire of a transition function's own net, on a clock that stands
/// still, of its `Ring`, due ten seconds on.
fn fire_before_due() -> Result<(), NetError> {
    let mut b = NetBuilder::new();
    let bell = b.place::<u32>("Bell");
    b.seed(bell, [1]);
    let ring = b
        .transition(
            "Ring",
            (TakeArc::new(bell).named("bell"),),
            (),
            |_: Lent<u32>| (),
        )
        .inline()
        .timing(petritype::Timing::after(Duration::from_secs(10)))
        .id();
    b.clock(petritype::Clock::simulated(
        std::time::SystemTime::UNIX_EPOCH,
    ));
    let mut net = b.build().expect("a net");
    net.fire(ring).map(drop)
}

/// A wait of a transition function's own net for a firing another of its
/// nets has in flight, its function on a thread.
fn wait_for_a_foreign_firing() -> Result<(), NetError> {
    let mut other = NetBuilder::new();
    let bin = other.place::<u32>("Bin");
    other.seed(bin, [1]);
    let spin = other
        .transition(
            "Spin",
            (TakeArc::new(bin).named("bin"),),
            (),
            |_: Lent<u32>| (),
        )
        .id();
    let mut other = other.build().expect("a net");
    let in_flight = other.fire(spin)?.expect("named");
    let mut net = NetBuilder::new().build().expect("a net");
    net.wait(&[in_flight]).map(drop)
}

/// What `Break` fails with.
#[derive(Debug)]
struct Broke;

impl std::fmt::Display for Broke {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("broke")
    }
}

impl std::error::Error for Broke {}

/// A run of a transition function's own net, which stops on its `Break`,
/// which fails.
fn run_that_fails() -> Result<(), petritype::drivers::DriverError> {
    let mut b = NetBuilder::new();
    let bin = b.place::<u32>("Bin");
    b.seed(bin, [1]);
    b.transition(
        "Break",
        (TakeArc::new(bin).named("bin"),),
        (),
        |_: Lent<u32>| -> Result<(), Broke> { Err(Broke) },
    )
    .inline();
    let mut net = b.build().expect("a net");
    petritype::drivers::run(
        &mut net,
        petritype::drivers::Mode::Sequential,
        petritype::drivers::Limits::default(),
    )
    .map(drop)
}

/// A net whose `Yard` is given a net carrying at `Crates` a worker, by the
/// template given or bare, whose `Work` is reserved: refused as it is
/// built.
fn given_a_busy_net(template: Option<&'static str>) -> Result<Net, petritype::BuildError> {
    let mut given = carrying("Crates", templated(template, worker))?;
    first(&mut given, "Crates", |busy| {
        let work = busy.transition_named("Work").expect("Work");
        busy.fire(work).expect("reserved").expect("named");
    });
    let mut b = NetBuilder::new();
    let yard = b.place_nested::<Net>("Yard");
    b.seed(yard, [given]);
    b.build()
}

/// An exposed net with `Shelf`, serializable, holding as many as its
/// capacity of 1, and `Float`, which keeps its one token; and controls
/// whose commands the net refuses: one that switches a transition of
/// another net, one that removes a token that is not there, one that
/// overfills the shelf and one that takes the float below its minimum.
fn controls() -> Result<Net, LoadError> {
    let other = till()?;
    let ring = other.transition_named("Ring").expect("Ring");
    let mut b = NetBuilder::new();
    let shelf = b.place::<u32>("Shelf");
    let float = b.place::<u32>("Float");
    b.serializable(shelf);
    b.capacity(shelf, 1);
    b.minimum(float, 1);
    b.seed(shelf, [1]);
    b.seed(float, [1]);
    b.exposed();
    b.control(Control::button("switch-foreign", "", move |_, _| {
        Ok(Some(Command::switch_off(ring)))
    }));
    b.control(Control::button("remove-gone", "", move |_, _| {
        let gone: petritype::TokenId = serde_json::from_value(json!(99)).expect("an id");
        Ok(Some(Command::remove(shelf, gone)))
    }));
    b.control(Control::button("overfill", "", move |_, _| {
        Ok(Some(Command::put(shelf, 2)))
    }));
    b.control(Control::button("below", "", move |_, net: &Net| {
        let (token, _) = net.tokens(float.id()).next().expect("a token");
        Ok(Some(Command::remove(float, token)))
    }));
    Ok(b.build()?)
}

/// The held net of a `field` net, as `get_state` lists it.
fn held(h: &mut H) -> Value {
    inner(&h.result("get_state", json!({})), "Field")
}

/// Each of the six texts of a failing `Use` that fails each time it
/// fires: its `failed` and the answer's firing for `fire`, its `failed` and
/// `execution_stopped` for `start`, and the two log entries.
fn six(text: &str) -> Vec<String> {
    vec![text.to_owned(); 6]
}

// ----- a transition function's failure ------------------------------------------

#[test]
fn a_function_s_refusal_names_the_net_it_holds_by_nested_id_or_by_template_and_nested_id() {
    for (name, sentence) in [
        ("undeclared", undeclared as fn(&str, &str) -> String),
        ("undeclared-unit", undeclared),
        ("not-a-port", |_, net| put_unreached("Ledger", net)),
    ] {
        let mut h = H::loaded(name);
        let unit = wire_name(&held(&mut h));
        assert_eq!(
            h.failure_texts(),
            six(&sentence("Shots Out", &unit)),
            "{name}"
        );
    }
    let field = "arc \"field\" of transition \"Use\" reaches it";
    for (name, sentence) in [
        (
            "removes-unstated",
            Box::new(|unit: &str| {
                format!(
                    "cannot remove a token from \"Orders In\" of {unit} from a transition \
                     function: {field} stating no removal, so the transition function may remove \
                     none there: state what it removes on the reach, with removes, \
                     removes_at_least or removes_at_most; also, place \"Orders In\" \
                     holds no token 99"
                )
            }) as Box<dyn Fn(&str) -> String>,
        ),
        (
            "puts-unstated",
            Box::new(|unit: &str| {
                format!(
                    "cannot put a token into \"Orders In\" of {unit} from a transition function: \
                     {field} stating only a removal, so the transition function may put none \
                     there: state what it puts on the reach"
                )
            }),
        ),
    ] {
        let mut h = H::loaded(name);
        let unit = wire_name(&held(&mut h));
        assert_eq!(h.failure_texts(), six(&sentence(&unit)), "{name}");
    }
}

#[test]
fn a_transition_function_s_refusal_deeper_in_the_net_it_holds_names_that_net() {
    let mut h = H::loaded("deeper");
    let unit = held(&mut h);
    let aboard = h.result("get_state", json!({"nested_id": unit["nested_id"]}));
    let bay = wire_name(&inner(&aboard, "Bay"));
    assert_eq!(h.failure_texts(), six(&deeper("Dock", &bay)));
}

#[test]
fn a_net_a_transition_function_built_is_named_as_a_net_that_is_not_loaded() {
    let bare = "a net that is not loaded";
    for (name, text) in [
        ("builds", put_outside("Ledger", bare)),
        (
            "builds-post",
            put_outside("Ledger", "net \"Post\" (not loaded)"),
        ),
        ("builds-around", put_inside("Inbox", bare, bare, "that net")),
        ("builds-import", import_inside(bare, bare, "that net")),
    ] {
        let mut h = H::loaded(name);
        assert_eq!(h.failure_texts(), six(&text), "{name}");
    }
}

#[test]
fn an_inner_firing_s_refusal_is_named_in_nested_failed_and_its_log_entry() {
    let mut h = H::loaded("depots");
    let depot = inner(&h.result("get_state", json!({})), "Depots");
    let unit = inner(
        &h.result("get_state", json!({"nested_id": depot["nested_id"]})),
        "Field",
    );
    let text = put_unreached("Ledger", &wire_name(&unit));
    let mut lines = h.send("fire", json!({"wait": true}));
    let failed = lines
        .iter()
        .find(|line| line["method"] == "nested" && line["params"]["event"]["method"] == "failed")
        .unwrap_or_else(|| panic!("a nested failed: {lines:#?}"));
    assert_eq!(failed["params"]["nested_id"], depot["nested_id"]);
    lines.extend(h.send("start", json!({})));
    lines.extend(h.send("get_log", json!({})));
    assert_eq!(texts(&lines), six(&text));
}

#[test]
fn a_hosted_net_s_failure_names_the_net_its_transition_function_holds() {
    let net = field(Act::NotAPort, unit().expect("a unit")).expect("a field");
    let mut host = Host::new("hosted", net);
    let state = host.request(r#"{"id": "1", "method": "get_state"}"#);
    let state: Value = serde_json::from_str(&state[0]).expect("a line");
    let text = put_unreached("Ledger", &wire_name(&inner(&state["result"], "Field")));
    let (_, lines) = host.change(|net| {
        let use_ = net.transition_named("Use").expect("Use");
        let firing = net
            .fire_with(use_, Launch::WAIT)
            .expect("Use launches")
            .expect("named, so launched");
        assert!(
            firing.outcome().and_then(Outcome::failure).is_some(),
            "refused"
        );
    });
    let mut lines: Vec<Value> = lines
        .iter()
        .map(|line| serde_json::from_str(line).expect("a line"))
        .collect();
    let log = host.request(r#"{"id": "2", "method": "get_log"}"#);
    lines.push(serde_json::from_str(&log[0]).expect("a line"));
    assert_eq!(texts(&lines), [text.clone(), text]);
}

#[test]
fn a_firing_a_control_makes_names_its_nets_in_the_log() {
    let mut h = H::loaded("panel");
    let post = wire_name(&inner(&h.result("get_state", json!({})), "Sacks"));
    let text = put_unreached("Ledger", &post);
    let mut lines = h.send("press", json!({"control": "forge"}));
    lines.extend(h.send("get_log", json!({})));
    assert_eq!(texts(&lines), [text.clone(), text]);
}

// ----- a choice that could not be made ------------------------------------------

/// The texts of a choice that could not be made, met by `fire`, which is
/// answered `net_function_failed`, then by `start`, whose run stops on it.
fn choice_texts(h: &mut H) -> Vec<String> {
    let mut lines = h.send("fire", json!({"wait": true}));
    assert_eq!(
        lines.last().expect("an answer")["error"]["code"],
        "net_function_failed",
        "{lines:#?}"
    );
    lines.extend(h.send("start", json!({})));
    texts(&lines)
}

/// What [`choice_texts`] gives for a choice that failed saying `text`:
/// the answer to `fire` and the run's `execution_stopped`, each saying
/// which launch met it before any launch.
fn refused(text: &str) -> [String; 2] {
    [
        format!("a firing met an error before any launch: {text}"),
        format!("the run's next firing met an error before any launch: {text}"),
    ]
}

#[test]
fn a_choice_that_could_not_be_made_in_an_inner_net_names_it_and_its_transition_by_name() {
    for name in ["cart", "cart-wheel"] {
        let mut h = H::loaded(name);
        let wheel = wire_name(&inner(&h.result("get_state", json!({})), "Wheels"));
        let text = format!(
            "the priority of transition \"Turn\" inside {wheel} is NaN, which ranks neither \
             above nor below any other, so no transition can be chosen by it. A priority is a \
             finite number"
        );
        assert_eq!(choice_texts(&mut h), refused(&text), "{name}");
    }
}

// ----- a library error a transition function returns --------------------------------

#[test]
fn a_library_error_a_transition_function_returns_names_each_place_and_transition_alone() {
    for (name, text) in [
        (
            "function-json",
            "place \"Ledger\": token does not parse as alloc::string::String: invalid type: \
             integer `7`, expected a string",
        ),
        (
            "function-notes",
            "place \"Notes\" is not marked serializable",
        ),
        // A token has no name, and goes by its number.
        ("function-no-token", "place \"Ledger\" holds no token 99"),
        ("function-not-subnet", "place \"Ledger\" holds no subnet"),
        (
            "function-not-enabled",
            "transition \"Turn\" is not enabled: no binding",
        ),
        // The subnet, in a net the transition function built, named with
        // the way to it, as the error's own words name it.
        (
            "function-in-flight",
            "subnet place \"Yard\" holds a net built without a template, so it has no saved form to \
             load; also, firing 1 of transition \"Turn\" is in flight in a net that is not loaded, \
             the subnet of place \"Yard\", until it lands",
        ),
        (
            "weigh",
            "transition \"Weigh\": pair 0 of its placement names \"elsewhere\" into place \
             \"Elsewhere\", which is not an output arc of the transition; its output arcs are \
             \"uploads\"",
        ),
    ] {
        let mut h = H::loaded(name);
        assert_eq!(h.failure_texts(), six(text), "{name}");
    }
}

// ----- a library refusal a transition function met ---------------------------------

/// A net that is not loaded, as the wire names it: by its template, or as
/// one that is not loaded.
fn not_loaded(template: Option<&str>) -> String {
    match template {
        Some(template) => format!("net {template:?} (not loaded)"),
        None => "a net that is not loaded".to_owned(),
    }
}

/// A refusal of the library that names a net, which a transition function
/// met on a net it built and returned, names each net it names as the wire
/// names a net that is not loaded, by its template where one built it:
/// a busy carrier's nets, the net asked of a launch of nothing reserved, the
/// net of a transition due first, a net inside asked to move its clock, the
/// net of a transition no thread can be had for.
#[test]
fn a_library_refusal_a_function_met_names_its_nets_as_nets_that_are_not_loaded() {
    let busy = |net: &str| {
        format!(
            "transition \"Unload\" waits for a free token: a firing of transition \"Work\" is reserved \
             in {net}, which a token it would take at place \"Yard\" carries, until it lands or \
             is cancelled, and an arc that takes passes over a token whose net, at any depth, has \
             a firing reserved, unless every token the arc takes is passed on, so that the firing \
             lands in the tree it began in, or the arc declares that it cancels what is reserved. \
             Fire it again once that firing has landed or has been cancelled"
        )
    };
    let inside = |inner: Option<&str>, around: Option<&str>| {
        format!("{}, a net inside {}", not_loaded(inner), not_loaded(around))
    };
    let not_reserved = |net: &str| {
        format!(
            "transition \"Work\" of {net} has no firing reserved; a launch launches a firing \
             that waits for it"
        )
    };
    let due = |net: &str| {
        format!(
            "the clock stands still, and transition \"Ring\" in {net}, which token 0 at place \
             \"Tills\" carries, is due to fire at 1970-01-01T00:00:10.000Z, before the instant \
             asked: advance to that first, and it happens when its net next chooses"
        )
    };
    for (name, text) in [
        ("busy", busy(&not_loaded(None))),
        ("busy-ship", busy(&not_loaded(Some("Ship")))),
        ("busy-crate", busy(&inside(None, None))),
        (
            "busy-ship-crate",
            busy(&inside(Some("Crate"), Some("Ship"))),
        ),
        ("not-reserved", not_reserved(&not_loaded(None))),
        ("not-reserved-ship", not_reserved(&not_loaded(Some("Ship")))),
        ("due-first", due(&not_loaded(None))),
        ("due-first-till", due(&not_loaded(Some("Till")))),
        (
            "not-outermost",
            "advancing the clock of a net that is not loaded is refused: the net is inside another \
             and goes by the clock of the outermost net, which is moved through that net"
                .to_owned(),
        ),
        (
            "thread-unavailable",
            "transition \"Turn\" in a net that is not loaded, which token 0 at place \"Wheels\" \
             carries, did not launch: no thread could be had for its transition function (no threads here), so nothing was taken and no firing was recorded; a transition function runs on a thread of its own unless its transition is declared inline"
                .to_owned(),
        ),
    ] {
        let mut h = H::loaded(name);
        assert_eq!(h.failure_texts(), six(&text), "{name}");
    }
}

/// A transition function's removal from the net it holds of a token whose
/// net has a firing reserved, at any depth, is refused naming the nets of
/// the way to that firing, which are loaded, as a request addresses them.
#[test]
fn a_function_s_removal_of_a_busy_carrier_names_its_net_by_nested_id() {
    for (name, template, deeper) in [
        ("in-flight", None, false),
        ("in-flight-crate", Some("Crate"), false),
        ("in-flight-deeper", None, true),
    ] {
        let mut h = H::loaded(name);
        let hangar = held(&mut h);
        let docked = h.result("get_state", json!({"nested_id": hangar["nested_id"]}));
        let crate_net = inner(&docked, "Dock");
        assert_eq!(crate_net["template"].as_str(), template, "{name}");
        let busy = if deeper {
            let boxed = h.result("get_state", json!({"nested_id": crate_net["nested_id"]}));
            format!(
                "{}, a net inside {}",
                wire_name(&inner(&boxed, "Boxes")),
                wire_name(&crate_net)
            )
        } else {
            wire_name(&crate_net)
        };
        // A deep step goes to the nets inside first, and reserves the
        // crate's worker.
        let reserved = h.send("fire", json!({}));
        assert!(
            reserved.iter().any(|line| line["method"] == "nested"
                && line["params"]["event"]["method"] == "reserved"),
            "{name}: {reserved:#?}"
        );
        let text = format!(
            "transition \"Work\" is reserved in {busy}, which token 0 at place \"Dock\" carries"
        );
        // The failure of `Use`, fired by name, and its log entry.
        let mut lines = h.send("fire", json!({"transition": "Use", "wait": true}));
        lines.extend(h.send("get_log", json!({})));
        assert_eq!(texts(&lines), vec![text; 3], "{name}");
    }
}

/// A transition function's writes that would leave a place of the net it
/// holds below its minimum fail its firing as it lands, naming that net as
/// a request addresses it.
#[test]
fn a_minimum_met_as_a_function_s_firing_lands_names_the_net_by_nested_id() {
    for name in ["below-minimum", "below-minimum-bay"] {
        let mut h = H::loaded(name);
        let bay = wire_name(&held(&mut h));
        let text = format!(
            "landing the transition function's writes into {bay} is refused: place \"Bay\" keeps \
             1, and it would be left with 0 of the 1 present. A transition function's removal is \
             checked against the minimum as its firing lands, so a function that removes puts \
             others there before it returns"
        );
        assert_eq!(h.failure_texts(), six(&text), "{name}");
    }
}

// ----- no id of the library ------------------------------------------------------

/// A library error a transition function met, alone or quoted by another,
/// names each place and transition by its name alone, a token by its
/// number, and a place, a transition or a firing it cannot name with no
/// id of the library's.
#[test]
fn a_function_s_failure_names_no_id_of_the_library() {
    for (name, text) in [
        (
            "removes-twice",
            "place \"Drawer\" loses token 0 once: this transition function removed it already, \
             and the removal lands with the firing"
                .to_owned(),
        ),
        (
            "foreign-place",
            "no such place: no place of this net has the id given".to_owned(),
        ),
        (
            "foreign-transition",
            "no such transition: no transition of this net has the id given".to_owned(),
        ),
        (
            "not-due",
            "transition \"Ring\" is not due until 1970-01-01T00:00:10.000Z, and the clock reads \
             1970-01-01T00:00:00.000Z"
                .to_owned(),
        ),
        (
            "foreign-firing",
            "a wait on a net that is not loaded cannot reach firing 1 of transition \"Spin\": its net is in \
                 another tree; wait for it on a net of that tree".to_owned(),
        ),
        (
            "run-stopped",
            "the run stopped on a failed firing: transition \"Break\" failed: broke".to_owned(),
        ),
        (
            "builds-busy",
            format!(
                "place \"Yard\" is given a net that cannot come under this net's clock: transition \
                 \"Work\" is reserved in {}, which token 0 at place \"Crates\" carries",
                not_loaded(None)
            ),
        ),
    ] {
        let mut h = H::loaded(name);
        assert_eq!(h.failure_texts(), six(&text), "{name}");
    }
}

/// A command a control gives that the net refuses, and an inject it
/// refuses, name each place and transition by its name alone and a token
/// by its number, a transition of another net with no id.
#[test]
fn a_refused_command_names_no_id_of_the_library() {
    let mut h = H::loaded("controls");
    for (control, code, text) in [
        (
            "switch-foreign",
            "unknown_transition",
            "no such transition: no transition of this net has the id given",
        ),
        (
            "remove-gone",
            "unknown_token",
            "place \"Shelf\" holds no token 99",
        ),
        (
            "overfill",
            "place_full",
            "place \"Shelf\" has a capacity of 1 and holds 1, so it has room for 0 and not for 1",
        ),
        (
            "below",
            "below_minimum",
            "place \"Float\" keeps 1, and it would be left with 0 of the 1 present",
        ),
    ] {
        let lines = h.send("press", json!({"control": control}));
        let error = &lines.last().expect("an answer")["error"];
        assert_eq!(
            (&error["code"], &error["message"]),
            (&json!(code), &json!(text)),
            "{control}"
        );
    }
    let lines = h.send("inject", json!({"place": "Shelf", "token": 3}));
    assert_eq!(
        lines.last().expect("an answer")["error"],
        json!({"code": "place_full", "message": "place \"Shelf\" has a capacity of 1 and holds 1, so it has room for 0 and not for 1"})
    );
}

/// A factory whose net did not build, given a net with a firing reserved
/// inside, is refused naming the transition by its name alone and the nets
/// of the way to it as nets that are not loaded.
#[test]
fn a_net_that_did_not_build_names_no_id_of_the_library() {
    for (name, template) in [
        ("busy-factory", None),
        ("busy-factory-crate", Some("Crate")),
    ] {
        let mut h = H::new();
        let lines = h.send("load", json!({"net": name, "threads": 4}));
        assert_eq!(
            lines.last().expect("an answer")["error"],
            json!({"code": "load_failed", "message": format!(
                "the net did not build: place \"Yard\" is given a net that cannot come under this \
                 net's clock: transition \"Work\" is reserved in {}, which token 0 at place \
                 \"Crates\" carries",
                not_loaded(template)
            )}),
            "{name}"
        );
    }
}

// ----- names alone ----------------------------------------------------------------

#[test]
fn an_inject_s_answer_names_the_place_alone() {
    let mut h = H::loaded("notes");
    for (params, code, text) in [
        (
            json!({"place": "Notes", "token": "x"}),
            "not_serializable",
            "place \"Notes\" is not marked serializable",
        ),
        (
            json!({"place": "Inbox", "token": 7}),
            "invalid_token",
            "place \"Inbox\": token does not parse as alloc::string::String: invalid type: \
             integer `7`, expected a string",
        ),
    ] {
        let lines = h.send("inject", params);
        let error = &lines.last().expect("an answer")["error"];
        assert_eq!(error["code"], code);
        assert_eq!(error["message"], text);
    }
}

#[test]
fn a_choice_the_loaded_net_could_not_make_names_its_transitions_alone() {
    let offered = "it was offered the firable transitions [\"Turn\"], and answers with one of \
                   them";
    for (name, text) in [
        (
            "wheel",
            "the priority of transition \"Turn\" is NaN, which ranks neither above nor below \
             any other, so no transition can be chosen by it. A priority is a finite number"
                .to_owned(),
        ),
        (
            "chooser",
            format!("the selector chose transition \"Brake\"; {offered}"),
        ),
        // A transition the net does not have has no name to go by.
        (
            "chooser-nowhere",
            format!("the selector chose a transition this net does not have; {offered}"),
        ),
    ] {
        let mut h = H::loaded(name);
        assert_eq!(choice_texts(&mut h), refused(&text), "{name}");
    }
}

// ----- no core id ----------------------------------------------------------------

/// Every net above, each failing as it does, each control of `controls`
/// refused, three `inject`s refused by an encapsulated net, two refused a
/// place and one a full place, and each factory whose net did not build: no
/// text the runner writes for them spells an id of the library's, `NetId(7)`,
/// `PlaceId(3)`, `TransitionId(0)`, `TokenId(5)` or `FiringId(1)`, whether
/// beside a name or alone. `common/gate.rs` holds every text of every line
/// any test here or in the other wire tests reads to the same.
#[test]
fn no_text_names_a_net_by_the_core_s_id_nor_a_named_place_or_transition_by_its_id() {
    let mut said = Vec::new();
    for entry in entries() {
        let name = entry.name();
        if name.starts_with("busy-factory") {
            let mut h = H::new();
            said.extend(texts(&h.send("load", json!({"net": name, "threads": 4}))));
            continue;
        }
        let mut h = H::loaded(name);
        said.extend(h.failure_texts());
        for control in [
            "forge",
            "switch-foreign",
            "remove-gone",
            "overfill",
            "below",
        ] {
            said.extend(texts(&h.send("press", json!({"control": control}))));
        }
        if name == "office" {
            let post = inner(&h.result("get_state", json!({})), "Sacks");
            for (place, address) in [
                ("Ledger", json!(null)),
                ("Inbox", post["nested_id"].clone()),
                ("Ledger", post["nested_id"].clone()),
            ] {
                let params = json!({"place": place, "token": "x", "nested_id": address});
                let params = match address {
                    Value::Null => json!({"place": place, "token": "x"}),
                    _ => params,
                };
                said.extend(texts(&h.send("inject", params)));
            }
        }
        if name == "notes" {
            for (place, token) in [("Notes", json!("x")), ("Inbox", json!(7))] {
                said.extend(texts(
                    &h.send("inject", json!({"place": place, "token": token})),
                ));
            }
        }
        if name == "controls" {
            said.extend(texts(
                &h.send("inject", json!({"place": "Shelf", "token": 3})),
            ));
        }
    }
    let refusals = said.iter().filter(|text| text.contains("cannot")).count();
    assert!(refusals >= 48, "the cases were met: {said:#?}");
    for id in [
        "NetId(",
        "PlaceId(",
        "TransitionId(",
        "TokenId(",
        "FiringId(",
    ] {
        let spelled: Vec<&String> = said.iter().filter(|text| text.contains(id)).collect();
        assert!(spelled.is_empty(), "{id}: {spelled:#?}");
    }
    for met in [
        "not marked serializable",
        "token does not parse",
        "is NaN",
        "chose transition \"Brake\"; it was offered",
        "chose a transition this net does not have",
        "holds no token 99",
        "holds no subnet",
        "is not enabled",
        "which is not an output arc of the transition",
        "is in flight in a net that is not loaded, the subnet of place",
        "loses token 0 once",
        "no such place: no place of this net has the id given",
        "no such transition: no transition of this net has the id given",
        "transition \"Ring\" is not due until",
        "a wait on a net that is not loaded cannot reach firing 1 of transition \"Spin\"",
        "the run stopped on a failed firing: transition \"Break\" failed",
        "is given a net that cannot come under this net's clock: transition \"Work\" is reserved \
         in a net that is not loaded",
        "place \"Shelf\" holds no token 99",
        "place \"Shelf\" has a capacity of 1 and holds 1, so it has room for 0 and not for 1",
        "place \"Float\" keeps 1",
        "the net did not build: place \"Yard\"",
    ] {
        assert!(
            said.iter().any(|text| text.contains(met)),
            "{met}: {said:#?}"
        );
    }
}

// ----- a net that is not restored or not built -------------------------------

/// The message of the error the last of `requests`, asked of an owner of
/// one net, `yard`, built by `build`, is answered with, or else of the first
/// `failed`. No line spells an id of the library's ([`settle`]).
fn answered(
    build: fn(&petritype_runner::Params) -> Result<Net, LoadError>,
    requests: &[(&str, Value)],
) -> String {
    let entry = NetEntry::new("yard", build);
    let mut owner = Owner::new(vec![entry], Default::default(), Duration::from_secs(30));
    let wakes = Wakes::of(&mut owner);
    let mut h = H {
        owner,
        wakes,
        next: 0,
    };
    let lines = requests
        .iter()
        .flat_map(|(method, params)| h.send(method, params.clone()));
    let lines: Vec<Value> = lines.collect();
    let refused = &lines.last().expect("an answer")["error"]["message"];
    let failed = lines.iter().find(|line| line["method"] == "failed");
    refused
        .as_str()
        .or_else(|| failed?["params"]["error"].as_str())
        .unwrap_or_else(|| panic!("{lines:#?}"))
        .into()
}

/// A saved net brought in as a token that does not load says why as the
/// same refusal of the loaded net does, each place by its name alone.
#[test]
fn a_saved_net_that_does_not_load_names_its_places_by_name_alone() {
    let build = |_: &petritype_runner::Params| {
        let mut templates = Templates::new();
        templates.register("Shed", |_: &Params| {
            let mut b = NetBuilder::new();
            let bays = b.place::<u32>("Bays");
            b.serializable(bays);
            b.place::<u32>("Loft");
            b.build()
        });
        let mut b = NetBuilder::new();
        b.exposed();
        b.templates(&templates);
        let sheds = b.place_nested::<Net>("Sheds");
        b.serializable(sheds);
        let mut net = b.build()?;
        net.had_its_turn();
        Ok(net)
    };
    let shed = json!({"template": "Shed", "marking": {"Bays": [1], "Loft": [2]},
                      "params": {}, "switched_on": {}, "autonomous": {}});
    let refused = answered(
        build,
        &[
            ("load", json!({"net": "yard"})),
            ("inject", json!({"place": "Sheds", "token": shed})),
        ],
    );
    assert!(
        refused.ends_with(": template \"Shed\": place \"Loft\" is not marked serializable"),
        "{refused}"
    );
}

/// A net that does not build for a control whose transition another
/// builder declared says so without the id it knows the transition by, as
/// a `load` is refused and as a function that passes the error on fails.
#[test]
fn a_control_of_another_net_s_transition_is_refused_without_its_id() {
    fn elsewhere() -> petritype::TransitionId {
        let mut b = NetBuilder::new();
        b.transition("Go", (), (), || ()).waits_for_launch().id()
    }
    let launches = |_: &petritype_runner::Params| {
        let mut b = NetBuilder::new();
        b.control(Control::launch("go", "Go", elsewhere()));
        Ok(b.build()?)
    };
    let cancels = |_: &petritype_runner::Params| {
        let mut b = NetBuilder::new();
        b.control(Control::cancel("go", "Go", elsewhere()));
        Ok(b.build()?)
    };
    let load = [("load", json!({"net": "yard"}))];
    for (verb, refused) in [
        ("launches", answered(launches, &load)),
        ("cancels", answered(cancels, &load)),
    ] {
        assert_eq!(
            refused,
            format!(
                "the net did not build: control \"go\" {verb} a transition this net does not \
                 have, which is not a transition that waits for its launch"
            )
        );
    }
    let builds = |_: &petritype_runner::Params| {
        let mut b = NetBuilder::new();
        b.transition("Build", (), (), || -> Result<(), petritype::BuildError> {
            let mut b = NetBuilder::new();
            b.control(Control::cancel("go", "Go", elsewhere()));
            b.build().map(drop)
        });
        Ok(b.build()?)
    };
    assert_eq!(
        answered(builds, &[load[0].clone(), ("start", json!({}))]),
        "control \"go\" cancels a transition this net does not have, which is not a transition \
         that waits for its launch"
    );
}
