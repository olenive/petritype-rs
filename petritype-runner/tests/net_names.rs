//! How the runner's text names a net, a place and a transition (since
//! 2026-11-30), `Owner` driven directly with a fixed clock. A net is named
//! by the name `load` gave the loaded net, by template and nested id or by
//! nested id alone an inner one, and by its template, `(not loaded)`, or as
//! `a net that is not loaded`, `that net` again, one that is not loaded; a
//! place or a transition by its name alone, a transition with no name by
//! its id. So does the text of a failed firing in `failed`, `nested`,
//! `execution_stopped` and the log, whether the runner, a control or the
//! host program made the firing: a refusal a body met, a library error it
//! returned, a failure or a choice it passed on from a net it holds. So do
//! a choice that could not be made, the loaded net's or an inner net's,
//! and an `inject`'s answer. A sweep holds that none of these says the
//! core's `NetId(7)`, or an id beside a name. The `closed_net` answers of
//! `inject` are `closed_nets.rs`'s.

use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use petritype::control::{Control, Pressed};
use petritype::{MutateEdge, Net, NetBuilder, NetError, Params, Stepping, TakeEdge, Templates};
use petritype_runner::protocol::Request;
use petritype_runner::{Host, Input, LoadError, NetEntry, Outgoing, Owner};
use serde_json::{Value, json};

// ----- the harness -------------------------------------------------------------

fn now() -> SystemTime {
    UNIX_EPOCH + Duration::from_millis(1_795_770_000_000)
}

/// An owner over [`entries`]: ids `"1"`, `"2"`, ... in order, every launch
/// landed at once and every tick asked for given.
struct H {
    owner: Owner,
    next: u64,
}

impl H {
    fn loaded(net: &str) -> H {
        let mut h = H {
            owner: Owner::new(
                entries(),
                Arc::new(Mutex::new(None)),
                Duration::from_secs(30),
            ),
            next: 0,
        };
        let lines = h.send("load", json!({ "net": net }));
        assert_eq!(
            lines.last().unwrap()["result"]["status"],
            "loaded",
            "{lines:#?}"
        );
        h
    }

    fn feed(&mut self, input: Input) -> Vec<Value> {
        let mut lines = Vec::new();
        for outgoing in self.owner.handle(input, now()) {
            match outgoing {
                Outgoing::Line(line) => lines.push(serde_json::from_str(&line).unwrap()),
                Outgoing::Launch(firing) => {
                    lines.extend(self.feed(Input::Completed(firing.run())));
                }
                Outgoing::Exit => {}
            }
        }
        if self.owner.wants_tick() {
            lines.extend(self.feed(Input::Tick));
        }
        lines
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

    /// The texts of a firing that failed, made by `step`, then by `start`
    /// (whose run stops on it), then read back with `get_log`: each
    /// `failed` or `nested` `failed`, the `execution_stopped`, and each log
    /// entry's `error`.
    fn failure_texts(&mut self) -> Vec<String> {
        let mut lines = self.send("step", json!({}));
        lines.extend(self.send("start", json!({})));
        lines.extend(self.send("get_log", json!({})));
        texts(&lines)
    }
}

/// Every text of `lines` that can name a net: the error of each `failed`,
/// lifted or not, each `execution_stopped`'s message, each error answer's
/// message, and each log entry's error.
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
        "cannot put a token into {place:?} from outside {net}, which is closed: from outside it, \
         tokens are written only at its ports, and {place:?} is not one. Mark the place as a \
         port, start the net with the token in its definition, or declare the net open"
    )
}

/// `again` is how the sentence names the closed net around after `around`.
fn put_inside(place: &str, net: &str, around: &str, again: &str) -> String {
    format!(
        "cannot put a token into {place:?} of {net}: the net is inside {around}, which is \
         closed, so from outside {again} nothing inside it is written. Put the token at a port \
         of {again} and let one of its transitions carry it in, or declare {again} open"
    )
}

fn import_inside(net: &str, around: &str, again: &str) -> String {
    format!(
        "cannot import a marking into {net}: the net is inside {around}, which is closed, and an \
         import replaces the tokens of every place, so from outside {again} it is not done. \
         Import a marking into {again} as a whole, which loads the nets inside it, or declare \
         {again} open"
    )
}

fn undeclared(place: &str, net: &str) -> String {
    format!(
        "cannot put a token into {place:?} of {net} from a body: the place is a port, but the \
         edge that hands the body the net does not name it in its reaching. Name it there, \
         .reaching([{place:?}]), beside any port the edge names already"
    )
}

fn deeper(place: &str, net: &str) -> String {
    format!(
        "cannot put a token into {place:?} of {net} from a body: the net is inside the net the \
         body holds, and an edge's reaching names ports of the net it hands over, not of the nets \
         inside it. Put the token at a port of the net the body holds, and let a transition of \
         that net carry it further in"
    )
}

fn held_switch(net: &str) -> String {
    format!(
        "cannot switch a transition of {net} from a body of the net around it: the parameters, \
         switches, tie-break, stepping rules, selector and controls of a net a body holds, and \
         firing its transitions by name, are for the program, its drivers and the runner. Do it \
         from the program, or give the net a transition of its own that does it"
    )
}

// ----- the nets ---------------------------------------------------------------

/// A closed post: `Inbox`, its port, and `Ledger`. Open when `open` is.
fn post(open: bool) -> Result<Net, petritype::BuildError> {
    let mut b = NetBuilder::new();
    let inbox = b.place::<String>("Inbox");
    let ledger = b.place::<String>("Ledger");
    b.serializable(inbox);
    b.serializable(ledger);
    b.port(inbox);
    if open {
        b.open();
    }
    b.build()
}

/// A closed unit: ports `Orders In` and `Shots Out`, `Ledger`, `Gears`
/// with a transition `Turn`, and a subnet place `Bay` holding a closed net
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
    b.transition("Turn", (TakeEdge(gears),), (), |_: u32| ());
    b.build()
}

/// A closed berth: `Cabins`, a passive place of nets holding an open post.
fn berth() -> Result<Net, petritype::BuildError> {
    let mut b = NetBuilder::new();
    let cabins = b.place_nested::<Net>("Cabins");
    b.stepping(cabins, Stepping::Passive);
    b.seed(cabins, [post(true)?]);
    b.build()
}

/// An open dock: `Berths`, a passive place of nets holding `berth`.
fn dock(berth: Net) -> Result<Net, petritype::BuildError> {
    let mut b = NetBuilder::new();
    let berths = b.place_nested::<Net>("Berths");
    b.stepping(berths, Stepping::Passive);
    b.seed(berths, [berth]);
    b.open();
    b.build()
}

/// `Unit`, `Post` and `Berth`, as the free functions build them.
fn templates() -> Templates {
    let mut templates = Templates::new();
    templates.register("Unit", |_: &Params| unit());
    templates.register("Post", |_: &Params| post(false));
    templates.register("Berth", |_: &Params| berth());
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

/// What the body of `Use` does with the net it holds, or builds.
#[derive(Clone, Copy)]
enum Act {
    /// Puts into `Shots Out`, a port its edge does not name.
    Undeclared,
    /// Puts into `Ledger`, which is no port.
    NotAPort,
    /// Puts into `Dock` of the subnet in `Bay`.
    Deeper,
    /// Switches off `Turn`.
    Held,
    /// Puts into the `Inbox` of the open cabin of the closed berth of the
    /// open dock it holds.
    Around,
    /// Builds a closed post, by the template `Post` when `true`, and puts
    /// into its `Ledger`.
    Builds(bool),
    /// Builds a closed berth and puts into its cabin's `Inbox`.
    BuildsAround,
    /// Builds a closed berth and imports a marking into its cabin.
    BuildsImport,
}

/// An open net whose `Use` lends its body `held` through an edge naming
/// `Orders In`, twice over (`Orders` holds two orders), and the body does
/// `act`.
fn field(act: Act, held: Net) -> Result<Net, LoadError> {
    holding(
        held,
        move |order: String, net: &mut Net| -> Result<(), NetError> {
            let put = |net: &mut Net, place: &str, order: String| {
                let place = net.place_ref::<String>(place).expect("the place");
                net.try_put(place, order).map(drop)
            };
            match act {
                Act::Undeclared => put(net, "Shots Out", order),
                Act::NotAPort => put(net, "Ledger", order),
                Act::Deeper => {
                    let bay = net.place_named("Bay").expect("Bay");
                    net.subnet_scope(bay, |bay| put(bay, "Dock", order))?
                }
                Act::Held => {
                    let turn = net.transition_named("Turn").expect("Turn");
                    net.set_enabled(turn, false)
                }
                Act::Around => first(net, "Berths", |berth| {
                    first(berth, "Cabins", |cabin| put(cabin, "Inbox", order))
                }),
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

/// An open net whose `Use` lends its body `held` through an edge naming
/// `Orders In`, twice over (`Orders` holds two orders), and the body does
/// what `body` does, with an error of its own type.
fn holding<E: std::error::Error + Send + Sync + 'static>(
    held: Net,
    body: impl Fn(String, &mut Net) -> Result<(), E> + Send + Sync + 'static,
) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let orders = b.place::<String>("Orders");
    let field = b.place_nested::<Net>("Field");
    b.serializable(orders);
    b.seed(orders, ["Hold".to_owned(), "Hold".to_owned()]);
    b.seed(field, [held]);
    b.stepping(field, Stepping::Passive);
    b.open();
    b.transition(
        "Use",
        (TakeEdge(orders), MutateEdge(field).reaching(["Orders In"])),
        (),
        body,
    );
    Ok(b.build()?)
}

/// An open net whose `Depots` hold a `field` doing `NotAPort`: its `Use`
/// fires inside, as an inner firing.
fn depots() -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let depots = b.place_nested::<Net>("Depots");
    b.seed(depots, [field(Act::NotAPort, unit()?)?]);
    b.open();
    Ok(b.build()?)
}

/// An open net with a closed post in `Sacks`, whose control `forge` fires
/// `Forge`, a transition whose body is refused a write to the post's
/// `Ledger`.
fn panel() -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let sacks = b.place_nested::<Net>("Sacks");
    let orders = b.place::<String>("Orders");
    b.stepping(sacks, Stepping::Passive);
    b.seed(sacks, [post(false)?]);
    b.seed(orders, ["IOU".to_owned()]);
    b.open();
    b.transition(
        "Forge",
        (TakeEdge(orders), MutateEdge(sacks)),
        (),
        |order: String, post: &mut Net| -> Result<(), NetError> {
            let ledger = post.place_ref::<String>("Ledger").expect("Ledger");
            post.try_put(ledger, order).map(drop)
        },
    );
    b.control(Control::button("forge", "Forge", |net: &mut Net, _| {
        let forge = net.transition_named("Forge").expect("Forge");
        let _failed = net.fire(forge);
        Ok(Pressed::Applied)
    }));
    Ok(b.build()?)
}

/// A wheel whose one transition, `Turn`, has a priority of NaN.
fn wheel() -> Result<Net, petritype::BuildError> {
    let mut b = NetBuilder::new();
    let spokes = b.place::<u32>("Spokes");
    b.seed(spokes, [1]);
    b.transition("Turn", (TakeEdge(spokes),), (), |_: u32| ())
        .priority(|_| f64::NAN);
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
    b.open();
    Ok(b.build()?)
}

/// A closed net with a closed bare post in `Sacks`, for an `inject`.
fn office() -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let sacks = b.place_nested::<Net>("Sacks");
    b.stepping(sacks, Stepping::Passive);
    b.seed(sacks, [post(false)?]);
    let inbox = b.place::<String>("Inbox");
    b.serializable(inbox);
    b.place::<String>("Ledger");
    b.port(inbox);
    Ok(b.build()?)
}

/// An open net with `Inbox`, serializable, and `Notes`, not.
fn notes() -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let inbox = b.place::<String>("Inbox");
    b.serializable(inbox);
    b.place::<String>("Notes");
    b.open();
    Ok(b.build()?)
}

/// A wheel whose selector chooses `chosen` of its `Turn` and `Brake`,
/// `Brake` never fireable.
fn chooser(chosen: &'static str) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let spokes = b.place::<u32>("Spokes");
    b.seed(spokes, [1]);
    b.transition("Turn", (TakeEdge(spokes),), (), |_: u32| ());
    b.transition("Brake", (TakeEdge(spokes),), (), |_: u32| ())
        .guard(|_| false);
    let mut net = b.build()?;
    let chosen = net
        .transition_named(chosen)
        .unwrap_or_else(|| chosen.parse().expect("a name or an id"));
    net.set_selector(move |_, _| Some(chosen));
    Ok(net)
}

/// An open net with `Ledger`, serializable, and `Notes`, not, both of
/// strings, and `Spokes` with a transition `Turn` that has nothing to take.
fn ledger() -> Result<Net, petritype::BuildError> {
    let mut b = NetBuilder::new();
    let ledger = b.place::<String>("Ledger");
    b.serializable(ledger);
    b.place::<String>("Notes");
    let spokes = b.place::<u32>("Spokes");
    b.transition("Turn", (TakeEdge(spokes),), (), |_: u32| ());
    b.open();
    b.build()
}

/// What a body that holds a `ledger` does to it, failing with an error
/// of the library's own.
fn on_ledger(act: &'static str) -> Result<Net, LoadError> {
    let extend = |net: &mut Net, place: &str, token: Value| {
        net.apply_json(petritype::JsonCommand::Extend {
            place: place.into(),
            tokens: vec![token],
        })
    };
    match act {
        "json" => holding(ledger()?, move |_, net| extend(net, "Ledger", json!(7))),
        "notes" => holding(ledger()?, move |_, net| extend(net, "Notes", json!("x"))),
        "no-token" => holding(ledger()?, |_, net| {
            let ledger = net.place_named("Ledger").expect("Ledger");
            let gone: petritype::TokenId = serde_json::from_value(json!(99)).expect("an id");
            net.remove(ledger, gone).map(drop)
        }),
        "not-subnet" => holding(ledger()?, |_, net| {
            let ledger = net.place_named("Ledger").expect("Ledger");
            net.subnet_scope(ledger, |_| ())
        }),
        // An import into a net the body built, refused for a firing in
        // flight in its subnet, which the error names by where it is.
        "in-flight" => holding(ledger()?, |_, _| {
            let mut yard = NetBuilder::new();
            let spokes = yard.place::<u32>("Spokes");
            yard.seed(spokes, [1]);
            yard.transition("Turn", (TakeEdge(spokes),), (), |_: u32| ());
            yard.open();
            let mut b = NetBuilder::new();
            b.subnet_place("Yard", yard.build().expect("a yard"));
            b.open();
            let mut built = b.build().expect("a net");
            let place = built.place_named("Yard").expect("Yard");
            built
                .subnet_scope(place, |yard| {
                    let turn = yard.transition_named("Turn").expect("Turn");
                    yard.launch(turn).map(drop)
                })
                .and_then(|launched| launched)
                .expect("launched, and left in flight");
            built.import_marking(&petritype::Marking::new())
        }),
        "not-fireable" => holding(ledger()?, |_, _| {
            let mut built = ledger().expect("a ledger");
            let turn = built.transition_named("Turn").expect("Turn");
            built.fire(turn)
        }),
        _ => unreachable!("{act}"),
    }
}

/// A net whose `Weigh` takes from `Inbox`, which holds two, and gives
/// what it took to `Elsewhere`, which is not one of its outputs.
fn weigh() -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let uploads = b.place::<u32>("Uploads");
    let elsewhere = b.place::<u32>("Elsewhere");
    b.seed(inbox, [1, 2]);
    b.transition("Weigh", (TakeEdge(inbox),), (uploads,), move |n: u32| {
        petritype::Distribution::new().to(elsewhere, n)
    });
    Ok(b.build()?)
}

/// An open net whose `Depots`, which it steps, hold a `field` doing
/// `NotAPort`.
fn depot() -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let depots = b.place_nested::<Net>("Depots");
    b.seed(depots, [field(Act::NotAPort, unit()?)?]);
    b.open();
    Ok(b.build()?)
}

/// A body that steps the net it holds, deep or not, and passes on what the
/// step fails with.
fn passes_on(held: Net, deep: bool) -> Result<Net, LoadError> {
    holding(held, move |_, net| {
        let stepped = if deep {
            net.step_deep().map(drop)
        } else {
            net.step().map(drop)
        };
        stepped.map_err(NetError::from)
    })
}

fn entries() -> Vec<NetEntry> {
    vec![
        NetEntry::new("body-json", |_| on_ledger("json")),
        NetEntry::new("body-notes", |_| on_ledger("notes")),
        NetEntry::new("body-no-token", |_| on_ledger("no-token")),
        NetEntry::new("body-not-subnet", |_| on_ledger("not-subnet")),
        NetEntry::new("body-not-fireable", |_| on_ledger("not-fireable")),
        NetEntry::new("body-in-flight", |_| on_ledger("in-flight")),
        NetEntry::new("weigh", |_| weigh()),
        NetEntry::new("passes-on", |_| {
            passes_on(field(Act::NotAPort, unit()?)?, false)
        }),
        NetEntry::new("passes-on-deeper", |_| passes_on(depot()?, true)),
        NetEntry::new("passes-on-choice", |_| passes_on(wheel()?, false)),
        NetEntry::new("passes-on-choice-deeper", |_| passes_on(cart(false)?, true)),
        NetEntry::new("notes", |_| notes()),
        NetEntry::new("wheel", |_| Ok(wheel()?)),
        NetEntry::new("chooser", |_| chooser("Brake")),
        NetEntry::new("chooser-nowhere", |_| chooser("9")),
        NetEntry::new("undeclared", |_| field(Act::Undeclared, unit()?)),
        NetEntry::new("undeclared-unit", |_| field(Act::Undeclared, from("Unit"))),
        NetEntry::new("not-a-port", |_| field(Act::NotAPort, unit()?)),
        NetEntry::new("deeper", |_| field(Act::Deeper, unit()?)),
        NetEntry::new("held", |_| field(Act::Held, unit()?)),
        NetEntry::new("around", |_| field(Act::Around, dock(berth()?)?)),
        NetEntry::new("around-berth", |_| field(Act::Around, dock(from("Berth"))?)),
        NetEntry::new("builds", |_| field(Act::Builds(false), unit()?)),
        NetEntry::new("builds-post", |_| field(Act::Builds(true), unit()?)),
        NetEntry::new("builds-around", |_| field(Act::BuildsAround, unit()?)),
        NetEntry::new("builds-import", |_| field(Act::BuildsImport, unit()?)),
        NetEntry::new("depots", |_| depots()),
        NetEntry::new("panel", |_| panel()),
        NetEntry::new("cart", |_| cart(false)),
        NetEntry::new("cart-wheel", |_| cart(true)),
        NetEntry::new("office", |_| office()),
    ]
}

/// The held net of a `field` net, as `get_state` lists it.
fn held(h: &mut H) -> Value {
    inner(&h.result("get_state", json!({})), "Field")
}

/// Each of the five texts of a failing `Use` that fails each time it
/// fires: `failed` twice (`step`, then `start`), `execution_stopped`, and
/// the two log entries.
fn five(text: &str) -> Vec<String> {
    vec![text.to_owned(); 5]
}

// ----- a body's failure ---------------------------------------------------------

#[test]
fn a_body_s_refusal_names_the_net_it_holds_by_nested_id_or_by_template_and_nested_id() {
    for (name, sentence) in [
        ("undeclared", undeclared as fn(&str, &str) -> String),
        ("undeclared-unit", undeclared),
        ("not-a-port", |_, net| put_outside("Ledger", net)),
        ("held", |_, net| held_switch(net)),
    ] {
        let mut h = H::loaded(name);
        let unit = wire_name(&held(&mut h));
        assert_eq!(
            h.failure_texts(),
            five(&sentence("Shots Out", &unit)),
            "{name}"
        );
    }
}

#[test]
fn a_body_s_refusal_deeper_in_the_net_it_holds_names_that_net() {
    let mut h = H::loaded("deeper");
    let unit = held(&mut h);
    let aboard = h.result("get_state", json!({"nested_id": unit["nested_id"]}));
    let bay = wire_name(&inner(&aboard, "Bay"));
    assert_eq!(h.failure_texts(), five(&deeper("Dock", &bay)));
}

#[test]
fn a_body_s_refusal_inside_a_closed_net_it_holds_names_both_nets() {
    for name in ["around", "around-berth"] {
        let mut h = H::loaded(name);
        let dock = held(&mut h);
        let berths = h.result("get_state", json!({"nested_id": dock["nested_id"]}));
        let berth = inner(&berths, "Berths");
        let cabins = h.result("get_state", json!({"nested_id": berth["nested_id"]}));
        let cabin = wire_name(&inner(&cabins, "Cabins"));
        let berth = wire_name(&berth);
        assert_eq!(
            h.failure_texts(),
            five(&put_inside("Inbox", &cabin, &berth, &berth)),
            "{name}"
        );
    }
}

#[test]
fn a_net_a_body_built_is_named_as_a_net_that_is_not_loaded() {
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
        assert_eq!(h.failure_texts(), five(&text), "{name}");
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
    let text = put_outside("Ledger", &wire_name(&unit));
    let mut lines = h.send("step", json!({}));
    let failed = lines
        .iter()
        .find(|line| line["method"] == "nested" && line["params"]["event"]["method"] == "failed")
        .unwrap_or_else(|| panic!("a nested failed: {lines:#?}"));
    assert_eq!(failed["params"]["nested_id"], depot["nested_id"]);
    lines.extend(h.send("start", json!({})));
    lines.extend(h.send("get_log", json!({})));
    assert_eq!(texts(&lines), five(&text));
}

#[test]
fn a_hosted_net_s_failure_names_the_net_its_body_holds() {
    let net = field(Act::NotAPort, unit().expect("a unit")).expect("a field");
    let mut host = Host::new("hosted", net);
    let state = host.request(r#"{"id": "1", "method": "get_state"}"#, now());
    let state: Value = serde_json::from_str(&state[0]).expect("a line");
    let text = put_outside("Ledger", &wire_name(&inner(&state["result"], "Field")));
    let (_, lines) = host.change(now(), |net| {
        let use_ = net.transition_named("Use").expect("Use");
        net.fire(use_).expect_err("refused")
    });
    let mut lines: Vec<Value> = lines
        .iter()
        .map(|line| serde_json::from_str(line).expect("a line"))
        .collect();
    let log = host.request(r#"{"id": "2", "method": "get_log"}"#, now());
    lines.push(serde_json::from_str(&log[0]).expect("a line"));
    assert_eq!(texts(&lines), [text.clone(), text]);
}

#[test]
fn a_firing_a_control_makes_names_its_nets_in_the_log() {
    let mut h = H::loaded("panel");
    let post = wire_name(&inner(&h.result("get_state", json!({})), "Sacks"));
    let text = put_outside("Ledger", &post);
    let mut lines = h.send("press", json!({"control": "forge"}));
    lines.extend(h.send("get_log", json!({})));
    assert_eq!(texts(&lines), [text.clone(), text]);
}

// ----- a choice that could not be made ------------------------------------------

#[test]
fn a_choice_that_could_not_be_made_in_an_inner_net_names_it_and_its_transition_by_name() {
    for name in ["cart", "cart-wheel"] {
        let mut h = H::loaded(name);
        let wheel = wire_name(&inner(&h.result("get_state", json!({})), "Wheels"));
        let text = format!(
            "the priority of transition \"Turn\" inside {wheel} is NaN, which ranks neither \
             above nor below any other, so no transition can be chosen by it. Give it a number; \
             infinity ranks as itself"
        );
        let mut lines = h.send("step", json!({}));
        lines.extend(h.send("start", json!({})));
        assert_eq!(texts(&lines), [text.clone(), text], "{name}");
    }
}

// ----- a library error a body returns, and a failure it passes on (since 2026-11-30)

#[test]
fn a_library_error_a_body_returns_names_each_place_and_transition_alone() {
    for (name, text) in [
        (
            "body-json",
            "place \"Ledger\": token does not parse as alloc::string::String: invalid type: \
             integer `7`, expected a string",
        ),
        ("body-notes", "place \"Notes\" is not marked serializable"),
        // A token has no name, and keeps its id.
        (
            "body-no-token",
            "place \"Ledger\" holds no token TokenId(99)",
        ),
        ("body-not-subnet", "place \"Ledger\" holds no subnet"),
        ("body-not-fireable", "transition \"Turn\" is not fireable"),
        // The subnet, named by a place id in the error's own words, is in a
        // net the body built.
        (
            "body-in-flight",
            "transition \"Turn\" inside a net that is not loaded is in flight",
        ),
        (
            "weigh",
            "transition \"Weigh\" distributed a token to place \"Elsewhere\", which is not one \
             of its outputs",
        ),
    ] {
        let mut h = H::loaded(name);
        assert_eq!(h.failure_texts(), five(text), "{name}");
    }
}

#[test]
fn a_failure_a_body_passes_on_names_its_nets_and_transitions_as_the_wire_does() {
    let mut h = H::loaded("passes-on");
    let passer = held(&mut h);
    let unit = inner(
        &h.result("get_state", json!({"nested_id": passer["nested_id"]})),
        "Field",
    );
    let refused = put_outside("Ledger", &wire_name(&unit));
    let passed = format!("transition \"Use\" failed: {refused}");
    // The held net's own failure, lifted, then the body's, which passes it
    // on, at each firing: by `step`, by `start` with the run's stop, and in
    // the log.
    let mut lines = h.send("step", json!({}));
    lines.extend(h.send("start", json!({})));
    assert_eq!(
        texts(&lines),
        [&refused, &passed, &refused, &passed, &passed].map(String::clone)
    );
    let log = texts(&h.send("get_log", json!({})));
    assert_eq!(
        log,
        [&refused, &passed, &refused, &passed].map(String::clone)
    );
}

#[test]
fn a_failure_a_body_passes_on_from_deeper_names_the_net_it_failed_in() {
    let mut h = H::loaded("passes-on-deeper");
    let depot = held(&mut h);
    let inside = inner(
        &h.result("get_state", json!({"nested_id": depot["nested_id"]})),
        "Depots",
    );
    let unit = inner(
        &h.result("get_state", json!({"nested_id": inside["nested_id"]})),
        "Field",
    );
    let refused = put_outside("Ledger", &wire_name(&unit));
    let passed = format!(
        "transition \"Use\" inside {} failed: {refused}",
        wire_name(&inside)
    );
    let lines = h.send("step", json!({}));
    assert_eq!(texts(&lines), [refused, passed]);
}

#[test]
fn a_choice_a_body_passes_on_names_its_transitions_alone_and_the_net_that_chose() {
    let nan = |inside: &str| {
        format!(
            "the priority of transition \"Turn\"{inside} is NaN, which ranks neither above nor \
             below any other, so no transition can be chosen by it. Give it a number; infinity \
             ranks as itself"
        )
    };
    let mut h = H::loaded("passes-on-choice");
    assert_eq!(h.failure_texts(), five(&nan("")));
    let mut h = H::loaded("passes-on-choice-deeper");
    let cart = held(&mut h);
    let wheel = inner(
        &h.result("get_state", json!({"nested_id": cart["nested_id"]})),
        "Wheels",
    );
    assert_eq!(
        h.failure_texts(),
        five(&nan(&format!(" inside {}", wire_name(&wheel))))
    );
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
    let offered = "it was offered the fireable transitions [\"Turn\"], and answers with one of \
                   them, or None to fire nothing";
    for (name, text) in [
        (
            "wheel",
            "the priority of transition \"Turn\" is NaN, which ranks neither above nor below \
             any other, so no transition can be chosen by it. Give it a number; infinity ranks \
             as itself"
                .to_owned(),
        ),
        (
            "chooser",
            format!(
                "the selector chose transition \"Brake\", which is not fireable now; {offered}"
            ),
        ),
        // A transition the net does not have has no name to go by.
        (
            "chooser-nowhere",
            format!("the selector chose TransitionId(9), which this net does not have; {offered}"),
        ),
    ] {
        let mut h = H::loaded(name);
        let mut lines = h.send("step", json!({}));
        lines.extend(h.send("start", json!({})));
        assert_eq!(texts(&lines), [text.clone(), text], "{name}");
    }
}

// ----- no core id ----------------------------------------------------------------

/// Every net above, each failing as it does, two `inject`s refused by a
/// closed net and two refused a place: no text the runner writes for them
/// says `NetId(`, nor an id in brackets after a name in quotes,
/// `"Turn" (TransitionId(0))`. An id with no name before it is what a
/// transition the net does not have goes by, and stays.
#[test]
fn no_text_names_a_net_by_the_core_s_id_nor_a_named_place_or_transition_by_its_id() {
    let mut said = Vec::new();
    for entry in entries() {
        let name = entry.name();
        let mut h = H::loaded(name);
        said.extend(h.failure_texts());
        said.extend(texts(&h.send("press", json!({"control": "forge"}))));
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
    }
    let refusals = said.iter().filter(|text| text.contains("cannot")).count();
    assert!(refusals >= 50, "the cases were met: {said:#?}");
    let named_by_id: Vec<&String> = said.iter().filter(|text| text.contains("NetId(")).collect();
    assert!(named_by_id.is_empty(), "{named_by_id:#?}");
    let beside_a_name: Vec<&String> = said
        .iter()
        .filter(|text| text.contains("\" (PlaceId(") || text.contains("\" (TransitionId("))
        .collect();
    assert!(beside_a_name.is_empty(), "{beside_a_name:#?}");
    // Nor a place id at all, so no net named by a path of them.
    let by_place_id: Vec<&String> = said
        .iter()
        .filter(|text| text.contains("PlaceId("))
        .collect();
    assert!(by_place_id.is_empty(), "{by_place_id:#?}");
    for met in [
        "not marked serializable",
        "token does not parse",
        "is NaN",
        "not fireable now",
        "chose TransitionId(9), which this net does not have",
        "holds no token TokenId(99)",
        "holds no subnet",
        "is not fireable",
        "which is not one of its outputs",
        "transition \"Use\" failed: cannot put",
        "transition \"Use\" inside the net with nested_id",
        "inside a net that is not loaded is in flight",
    ] {
        assert!(
            said.iter().any(|text| text.contains(met)),
            "{met}: {said:#?}"
        );
    }
}
