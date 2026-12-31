//! An error of the program's that quotes one of the library's, as a
//! function passes it on in words of its own, is told on the wire with each
//! net named as a request addresses it (PROTOCOL.md §3), as the library's
//! error itself is: in a `failed`, a `try_failed`, a stop, the log, the
//! `error` of a `function_returned` and an error answer. No text spells an
//! id of the library's, which every line fed through [`settle`] is checked
//! for. No test sleeps or polls: the clock is moved by hand.

use std::error::Error;
use std::fmt;
use std::sync::Mutex;
use std::time::{Duration, UNIX_EPOCH};

use petritype::control::Control;
use petritype::{
    Clock, Guard, Lent, ManualTime, Net, NetBuilder, NetError, Params, PassOn, Reach, ReadArc,
    TakeArc, Templates, Timing,
};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, LoadError, NetEntry, Outgoing, Owner};
use serde_json::{Value, json};

use crate::gate;

use gate::{Gate, Wakes, settle};

type BoxedError = Box<dyn Error + Send + Sync>;

/// An error that quotes the one it was made from, its source.
#[derive(Debug)]
struct NoBay(BoxedError);

impl fmt::Display for NoBay {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "no bay: {} (it left)", self.0)
    }
}

impl Error for NoBay {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(&*self.0)
    }
}

/// What a function fails with: the error it holds, and that one's source.
#[derive(Debug)]
struct Passed(BoxedError);

impl fmt::Display for Passed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl Error for Passed {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(&*self.0)
    }
}

/// How a function passes on an error of the library's.
#[derive(Debug, Clone, Copy)]
enum Passes {
    /// In an error whose source it is.
    AsItsSource,
    /// Two errors deep.
    Deeper,
    /// In a `std::io::Error`, whose own source leaves it out.
    InAnIoError,
    /// By its words alone, nothing linking the two.
    ItsWords,
    /// By its `Debug` form, as `unwrap` gives it.
    ItsDebugForm,
}

impl Passes {
    fn on(self, refusal: NetError) -> BoxedError {
        match self {
            Passes::AsItsSource => NoBay(refusal.into()).into(),
            Passes::Deeper => NoBay(NoBay(refusal.into()).into()).into(),
            Passes::InAnIoError => std::io::Error::other(refusal).into(),
            Passes::ItsWords => format!("no bay: {refusal} (it left)").into(),
            Passes::ItsDebugForm => format!("no bay: {refusal:?} (it left)").into(),
        }
    }

    /// What the error it makes of one that says `words` says.
    fn says(self, words: &str) -> String {
        match self {
            Passes::Deeper => format!("no bay: no bay: {words} (it left) (it left)"),
            Passes::InAnIoError => words.to_owned(),
            _ => format!("no bay: {words} (it left)"),
        }
    }
}

/// One try, which no wait follows.
const ONCE: (u32, Duration) = (1, Duration::ZERO);

struct H {
    owner: Owner,
    wakes: Wakes,
    next: u64,
}

impl H {
    /// An owner with `net` loaded.
    fn of(net: impl Fn() -> Result<Net, LoadError> + Send + Sync + 'static) -> H {
        let entry = NetEntry::new("yard", move |_: &Params| net());
        let mut owner = Owner::new(vec![entry], Default::default(), Duration::from_secs(30));
        let wakes = Wakes::of(&mut owner);
        let mut h = H {
            owner,
            wakes,
            next: 0,
        };
        h.send("load", json!({"net": "yard", "threads": 4}));
        h
    }

    fn feed(&mut self, input: Input, follow: bool) -> Vec<Value> {
        settle(&mut self.owner, &self.wakes, input, follow)
            .into_iter()
            .filter_map(|outgoing| match outgoing {
                Outgoing::Line(line) => Some(serde_json::from_str(&line).unwrap()),
                Outgoing::Exit => None,
            })
            .collect()
    }

    fn ask(&mut self, method: &str, params: Value, follow: bool) -> Vec<Value> {
        self.next += 1;
        let request = Request {
            id: self.next.to_string(),
            method: method.into(),
            params,
        };
        self.feed(Input::Request(request), follow)
    }

    fn send(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.ask(method, params, true)
    }

    /// The net at `Sheds` in the loaded net, as the wire names it.
    fn shed(&mut self) -> String {
        let nested_id = self.nested_id(json!({}));
        format!("the net with nested_id {nested_id}")
    }

    /// The same of one that the template `Shed` built, in the net `address`
    /// names.
    fn templated_shed(&mut self, address: Value) -> String {
        let nested_id = self.nested_id(address);
        format!("net \"Shed\" (nested_id {nested_id})")
    }

    /// The nested id of the net at `Sheds` in the net `address` names.
    fn nested_id(&mut self, address: Value) -> String {
        let state = self.send("get_state", address).pop().unwrap();
        let shed = &state["result"]["marking"]["places"]["Sheds"]["tokens"][0]["nets"][0];
        shed["nested_id"].as_str().expect("a shed").to_owned()
    }
}

/// The `error` or the `message` of the first `method` of `lines`.
fn told(lines: &[Value], method: &str) -> String {
    let line = lines.iter().find(|line| line["method"] == method);
    let params = &line.unwrap_or_else(|| panic!("no {method}: {lines:#?}"))["params"];
    params["error"]
        .as_str()
        .or_else(|| params["message"].as_str())
        .expect("a text")
        .to_owned()
}

/// A put into a place of the shed `net` that no arc's reach names.
fn undeclared(place: &str, net: &str) -> String {
    format!(
        "cannot put a token into {place:?} of {net} from a transition function: the arc that hands \
         the function the net does not name the place in its reaching. Name it there, \
         .reaching([{place:?}]), beside any place the arc names already"
    )
}

/// A shed with ports `Bays`, `Loft` and `Yard`, built by the template
/// `Shed` where `templated`.
fn shed(templated: bool) -> Net {
    let build = || {
        let mut b = NetBuilder::new();
        for name in ["Bays", "Loft", "Yard"] {
            let place = b.place::<u32>(name);
            b.port(place);
        }
        b.build()
    };
    if !templated {
        return build().expect("a shed");
    }
    let mut templates = Templates::new();
    templates.register("Shed", move |_: &Params| build());
    let shed = templates.build("Shed", &Params::new());
    shed.expect("a shed")
}

/// `yard`: `Park` takes the shed at `Sheds`, a net of its own, whose port
/// `Bays` it reaches and whose ports `Loft` and `Yard` it does not, and does
/// what `park` does; `tries` tries, each `wait` after the last.
fn yard(
    source: Option<ManualTime>,
    (tries, wait): (u32, Duration),
    shed: Net,
    park: impl Fn(&Lent<Net>) -> Result<(), BoxedError> + Send + Sync + 'static,
) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    if let Some(source) = source {
        b.clock(Clock::real().source(source));
    }
    let sheds = b.place_nested::<Net>("Sheds");
    b.seed(sheds, [shed]);
    let mut built = b.transition(
        "Park",
        (TakeArc::new(sheds)
            .reaching([Reach::new("Bays")])
            .named("shed"),),
        (sheds.named("out").passing_on("shed"),),
        move |shed: Lent<Net>| -> Result<(PassOn<Net>,), Passed> {
            park(&shed).map_err(Passed)?;
            Ok((shed.pass_on(),))
        },
    );
    built.real_time_limit(Duration::from_secs(600));
    if tries > 1 {
        built.tries(tries).wait_between_tries(Timing::after(wait));
    }
    let mut net = b.build()?;
    net.had_its_turn();
    Ok(net)
}

/// The refusal of a put into `place` of `shed`.
fn put(shed: &Lent<Net>, place: &str) -> NetError {
    let shed = shed.net();
    let place = shed.place_ref::<u32>(place).expect("a place");
    shed.put(place, 1).expect_err("the arc does not reach it")
}

/// The function meets two refusals and passes on the second, which its
/// firing's own first failure is not.
#[test]
fn a_second_refusal_a_function_passes_on_names_the_net() {
    for passes in [
        Passes::AsItsSource,
        Passes::Deeper,
        Passes::InAnIoError,
        Passes::ItsWords,
        Passes::ItsDebugForm,
    ] {
        let mut h = H::of(move || {
            yard(None, ONCE, shed(false), move |shed| {
                put(shed, "Loft");
                Err(passes.on(put(shed, "Yard")))
            })
        });
        let net = h.shed();
        let lines = h.send("start", json!({}));
        let error = format!(
            "{}; then its transition function failed: {}",
            undeclared("Loft", &net),
            passes.says(&undeclared("Yard", &net))
        );
        assert_eq!(told(&lines, "failed"), error, "{passes:?}");
        assert_eq!(told(&lines, "execution_stopped"), error, "{passes:?}");
        let log = h.send("get_log", json!({})).pop().unwrap();
        assert_eq!(log["result"]["entries"][0]["error"], error, "{passes:?}");
    }
}

/// A refusal a try met is named where a later try passes on what it kept
/// of it, in that try's `try_failed` and in the last one's `failed`.
#[test]
fn a_refusal_an_earlier_try_met_names_the_net_where_a_later_one_quotes_it() {
    let mut h = H::of(|| {
        let kept = Mutex::new(None::<String>);
        yard(None, (3, Duration::ZERO), shed(true), move |shed| {
            let mut kept = kept.lock().unwrap();
            let words = kept.get_or_insert_with(|| put(shed, "Loft").to_string());
            Err(format!("still no bay: {words}").into())
        })
    });
    let net = h.templated_shed(json!({}));
    let lines = h.send("fire", json!({"wait": true}));
    let refusal = undeclared("Loft", &net);
    let tries: Vec<&Value> = lines
        .iter()
        .filter(|line| line["method"] == "try_failed")
        .map(|line| &line["params"]["error"])
        .collect();
    let quoted = format!("still no bay: {refusal}");
    assert_eq!(tries, [&json!(refusal), &json!(quoted)]);
    assert_eq!(told(&lines, "failed"), quoted);
}

/// A firing between tries, its last try having quoted a refusal an earlier
/// one met, tells that try so as a cancel ends it, and as the net is
/// replaced while an abandoned function's net keeps it.
#[test]
fn a_try_told_after_what_ends_its_firing_names_the_net_it_quotes() {
    const MINUTE: Duration = Duration::from_secs(60);
    let clock = json!({"kind": "simulated", "start": "2026-12-12T09:00:00.000Z"});
    let quoting = || {
        let kept = Mutex::new(None::<String>);
        yard(None, (3, MINUTE), shed(true), move |shed| {
            let mut kept = kept.lock().unwrap();
            let words = kept.get_or_insert_with(|| put(shed, "Loft").to_string());
            Err(format!("still no bay: {words}").into())
        })
    };
    let told_after = |error: &str, net: &str| {
        let tried = format!("still no bay: {}", undeclared("Loft", net));
        let after = error.split_once("; its try had failed: ");
        assert_eq!(after.map(|(_, tried)| tried), Some(&*tried), "{error}");
    };

    let mut h = H::of(quoting);
    h.send("load", json!({"net": "yard", "clock": clock}));
    let net = h.templated_shed(json!({}));
    h.send("fire", json!({}));
    h.send("advance", json!({"by": 60}));
    h.send("step", json!({}));
    let lines = h.ask("cancel", json!({"firing": 1}), false);
    told_after(&told(&lines, "failed"), &net);

    let gate = Gate::new();
    let held = gate.clone();
    let mut h = H::of(move || {
        let mut b = NetBuilder::new();
        b.exposed();
        let yards = b.place_nested::<Net>("Sheds");
        b.seed(yards, [quoting()?]);
        let held = held.clone();
        let read = (ReadArc::new(yards).named("yard"),);
        b.transition("Watch", read, (), move |_: &Net| held.pass());
        let mut net = b.build()?;
        net.had_its_turn();
        Ok(net)
    });
    h.send("load", json!({"net": "yard", "clock": clock}));
    let yard = h.nested_id(json!({}));
    let net = h.templated_shed(json!({"nested_id": yard}));
    h.send("fire", json!({}));
    h.send("advance", json!({"by": 60}));
    // The try due launches first, and holds the yard from `Watch`.
    h.send("fire", json!({"transition": "Watch"}));
    h.ask("fire", json!({"transition": "Watch"}), false);
    gate.arrivals(1);
    let lines = h.ask("reset", json!({}), false);
    gate.open();
    let failed = lines
        .iter()
        .find(|line| line["params"]["event"]["method"] == "failed")
        .expect("it waited there");
    let error = &failed["params"]["event"]["params"]["error"];
    told_after(error.as_str().unwrap(), &net);
}

/// A wait of a net the function built for a firing another of its nets has
/// in flight, refused.
fn of_a_net_it_built() -> NetError {
    let mut waits = NetBuilder::new().build().expect("a net");
    let mut b = NetBuilder::new();
    let place = b.place::<u32>("Bin");
    b.seed(place, [1]);
    let spin = b
        .transition(
            "Spin",
            (TakeArc::new(place).named("bin"),),
            (),
            |_: Lent<u32>| (),
        )
        .id();
    let mut net = b.build().expect("a net");
    let spinning = net.fire(spin).expect("launched").expect("named");
    waits.wait(&[spinning]).expect_err("of another net")
}

/// An error about a net the function built, nothing of which its firing
/// recorded, names it as one that is not loaded where it is linked to the
/// error that quotes it: as the firing fails, and once it is abandoned.
#[test]
fn an_error_about_a_net_a_function_built_names_it_as_one_that_is_not_loaded() {
    let words = "a wait on a net that is not loaded cannot reach firing 1 of transition \"Spin\": its net is in \
                 another tree; wait for it on a net of that tree";
    for passes in [Passes::AsItsSource, Passes::Deeper, Passes::InAnIoError] {
        let mut h = H::of(move || {
            yard(None, ONCE, shed(false), move |_: &Lent<Net>| {
                Err(passes.on(of_a_net_it_built()))
            })
        });
        let lines = h.send("start", json!({}));
        assert_eq!(told(&lines, "failed"), passes.says(words), "{passes:?}");
    }
}

/// An abandoned function's late error that quotes a refusal it met before
/// it was abandoned, its second, or an error about a net it built.
#[test]
fn a_late_error_of_an_abandoned_function_names_the_nets_it_quotes() {
    for passes in [Passes::AsItsSource, Passes::ItsWords, Passes::ItsDebugForm] {
        for built in [false, true] {
            if built && !matches!(passes, Passes::AsItsSource) {
                continue;
            }
            let (gate, hand) = (Gate::new(), ManualTime::new(UNIX_EPOCH));
            let (held, source) = (gate.clone(), hand.clone());
            let mut h = H::of(move || {
                let held = held.clone();
                yard(Some(source.clone()), ONCE, shed(false), move |shed| {
                    put(shed, "Loft");
                    let second = put(shed, "Yard");
                    held.pass();
                    Err(passes.on(match built {
                        true => of_a_net_it_built(),
                        false => second,
                    }))
                })
            });
            let net = h.shed();
            h.ask("fire", json!({}), false);
            gate.arrivals(1);
            hand.move_on(Duration::from_secs(601));
            let lines = h.feed(Input::Tick, false);
            let failed = lines.iter().find(|line| line["method"] == "failed");
            assert_eq!(failed.unwrap()["params"]["abandoned"], true);
            gate.open();
            h.wakes.take(1);
            let lines = h.feed(Input::Returned, false);
            let words = match built {
                true => "a wait on a net that is not loaded cannot reach firing 1 of transition \"Spin\": its net is in \
                 another tree; wait for it on a net of that tree".into(),
                false => undeclared("Yard", &net),
            };
            assert_eq!(
                told(&lines, "function_returned"),
                passes.says(&words),
                "{passes:?}, built {built}"
            );
        }
    }
}

/// A saved net whose template's factory fails with an error that quotes one
/// about a net it built is refused so too.
#[test]
fn a_template_whose_factory_quotes_an_error_names_the_net() {
    let mut h = H::of(|| {
        let mut templates = Templates::new();
        templates.register("Shed", |_: &Params| -> Result<Net, NoBay> {
            Err(NoBay(of_a_net_it_built().into()))
        });
        let mut b = NetBuilder::new();
        b.templates(&templates);
        let sheds = b.place_nested::<Net>("Sheds");
        b.port(sheds);
        b.serializable(sheds);
        let mut net = b.build()?;
        net.had_its_turn();
        Ok(net)
    });
    let shed = json!({"template": "Shed", "marking": {}, "params": {}, "switched_on": {}, "autonomous": {}});
    let params = json!({"place": "Sheds", "token": shed});
    let refused = h.send("inject", params).pop().unwrap();
    let message = refused["error"]["message"].as_str().expect("a refusal");
    assert!(
        message.contains(
            "no bay: a wait on a net cannot reach firing 1 of transition \"Spin\": its net is in \
             another tree; wait for it on a net of that tree (it left)"
        ),
        "{message}"
    );
}

/// The refusal of moving the clock of a net inside one built here.
fn inside_another() -> NetError {
    let mut b = NetBuilder::new();
    let place = b.place_nested::<Net>("Inside");
    b.seed(place, [NetBuilder::new().build().expect("a net")]);
    let mut net = b.build().expect("a net");
    let (token, _) = net.tokens(place.id()).next().expect("a token");
    net.nested_scope(place.id(), token, |nets| {
        nets[0].1.advance_by(Duration::ZERO)
    })
    .expect("a scope")
    .expect_err("of a net inside")
}

/// What is text alone, a panic of a guard's, a control's refusal and panic
/// and a factory's, names each net it spells by the library's id, and no
/// other id, as the wire does.
#[test]
fn a_text_that_spells_a_net_by_its_id_names_it() {
    let built = "advancing the clock of a net that is not loaded is refused: the net is inside \
                 another and goes by the clock of the outermost net, which is moved through that \
                 net";
    let mut h = H::of(|| {
        let mut b = NetBuilder::new();
        let bin = b.place::<u32>("Bin");
        b.seed(bin, [1]);
        b.transition(
            "Look",
            (TakeArc::new(bin).named("bin"),),
            (),
            |_: Lent<u32>| (),
        )
        .guard(Guard::function("open", ("bin",), |_: &u32| -> bool {
            panic!("no bay: {}", inside_another())
        }));
        b.control(Control::button("no", "No", |_, _| {
            Err(inside_another().to_string())
        }));
        b.control(Control::button("broken", "Broken", |_, _| {
            panic!("no bay: {}", inside_another())
        }));
        Ok(b.build()?)
    });
    for (method, params) in [
        ("press", json!({"control": "no"})),
        ("press", json!({"control": "broken"})),
        ("fire", json!({})),
    ] {
        let refused = h.send(method, params.clone()).pop().unwrap();
        let message = refused["error"]["message"].as_str().expect("a refusal");
        assert!(message.ends_with(built), "{method} {params}: {message}");
    }
    assert!(told(&h.send("start", json!({})), "execution_stopped").ends_with(built));

    let mut h = H::of(|| Err(LoadError::Other(inside_another().to_string())));
    let refused = h.send("load", json!({"net": "yard"})).pop().unwrap();
    assert_eq!(refused["error"]["message"], built);
}
