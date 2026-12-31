//! A load, held to a plain reckoning of the reasons it is refused for
//! (`rules/from-outside.md` 2, 13, 14).
//!
//! The net loaded has a place of numbers with a key and perhaps a capacity,
//! `P`; a subnet, `Inside`, of the same making, two deep; and a place of
//! nets, `Bins`, which an arc reaches with no most. It may be the subnet of
//! nets around it, or rest in a token of one, each exposed or not. Firings
//! that wait for their launch go on in each net and in a net a token of each
//! carries. What is given names what is not there or not, was saved from
//! another template or not, leaves out a name, a rule or a key it must give
//! or not, is no list where it must be one, and holds tokens of another
//! type, with a key that cannot be read or whose net an arc could reserve
//! no room in, parameters of another kind or that are no data, and counts,
//! switches and entries of `autonomous` that are malformed. The reckoning is told
//! what was drawn, reads no refusal of the library's, and writes down each
//! reason as the rule words it. The library must tell the same ones, in the
//! same order, change nothing, and ask the key function of each number that
//! is one once, or, where a name is not there or is left out, nothing.
//!
//! The same form is restored, too: a refusal there is words, which must say
//! the reasons reckoned, three of a kind.
//!
//! Then each reason's cause is removed, in an order drawn, the load tried
//! again after each: the reasons left are those of the reckoning at every
//! step, and with the last cause gone it lands.

use std::sync::{Arc, Mutex};

use proptest::prelude::*;
use proptest::test_runner::TestCaseError;
use serde_json::{Value, json};

use petritype::{
    BuildError, CommandError, Launch, Lent, Marking, Net, NetBuilder, NetError, Params, PathStep,
    TakeArc, Templates,
};

use crate::common::seeded;

/// The names of the templates of the net loaded and of its subnets, by
/// depth.
const NAMES: [&str; 3] = ["Yard", "South", "Deep"];
const BAD_KEY: i64 = -1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Number {
    Fits,
    Wrong,
    BadKey,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Rate {
    LeftOut,
    Fits,
    Kind,
    NoData,
}

/// What a form says its net was built with; it was built with a `rate` of 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum BuiltWith {
    Fits,
    /// Nothing, which says that it was built with its `params`.
    LeftOut,
    Another,
    /// No parameter.
    Empty,
    Kind,
    NoData,
}

/// What a form gives a subnet place.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Entry {
    LeftOut,
    Form,
    /// No list of one form.
    Malformed,
    /// A form saved from another template.
    OtherTemplate,
}

/// What a form leaves out that it must give, beside its `Rate` and its
/// `Entry`: the switch of `Tip`, whether the nets of `Bins` are autonomous,
/// or a key whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum LeftOut {
    Nothing,
    Switch,
    Bins,
    Template,
    Marking,
    Params,
    Switches,
    Autonomous,
}

impl LeftOut {
    /// The key left out of the form of the net at `depth`: a restore needs
    /// its template to build a net at all, so the outermost form gives one.
    fn key(self, depth: usize) -> Option<&'static str> {
        match self {
            LeftOut::Nothing | LeftOut::Switch | LeftOut::Bins => None,
            LeftOut::Template => (depth > 0).then_some("template"),
            LeftOut::Marking => Some("marking"),
            LeftOut::Params => Some("params"),
            LeftOut::Switches => Some("switched_on"),
            LeftOut::Autonomous => Some("autonomous"),
        }
    }
}

/// What is given to one net, and what the net is.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Side {
    pub tokens: Vec<Number>,
    /// Whether `P` is given a list.
    pub list: bool,
    pub capacity: Option<u32>,
    pub rate: Rate,
    pub built_with: BuiltWith,
    pub switches: bool,
    /// Whether what it says of the nets of `Bins` is true or false.
    pub autonomous: bool,
    pub counts: bool,
    /// Whether a place, a parameter and a transition are named that are not
    /// there, driven nets in a place that holds none, and a key that no saved
    /// form has.
    pub absent: bool,
    pub left_out: LeftOut,
    /// The bins given: whether each is tight.
    pub bins: Vec<bool>,
    /// How many firings wait in the net.
    pub firings: u64,
    /// And in the net the token in its `Bins` carries.
    pub carried: u64,
    /// What it gives its subnet place.
    pub inside: Entry,
    /// Whether a template built its subnet.
    pub saved: bool,
    /// Whether its subnet place is declared before `P`.
    pub inside_first: bool,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Scene {
    pub sides: [Side; 3],
    /// Whether the net loaded rests in a token of the nearest net around, or
    /// is its subnet.
    pub carried: bool,
    /// The nets around, the nearest first: whether each is exposed.
    pub around: Vec<bool>,
}

/// One reason, as the reckoning writes it: the depth of its net, and which.
pub type Reason = (usize, String);

impl Side {
    /// Whether its form says that its net was built with another `rate`: a
    /// value that is none of it says nothing.
    fn built_otherwise(&self) -> bool {
        match self.built_with {
            BuiltWith::Fits | BuiltWith::Empty | BuiltWith::Kind | BuiltWith::NoData => false,
            BuiltWith::LeftOut => self.rate == Rate::Fits && self.left_out != LeftOut::Params,
            BuiltWith::Another => true,
        }
    }
}

type Asked = Arc<Mutex<Vec<i64>>>;

/// One over the number written: of a 0, infinite, which no save keeps.
#[derive(Debug, Clone)]
struct Share(f64);

impl serde::Serialize for Share {
    fn serialize<S: serde::Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        to.serialize_f64(match self.0.is_finite() {
            true => 1.0 / self.0,
            false => self.0,
        })
    }
}

impl<'de> serde::Deserialize<'de> for Share {
    fn deserialize<D: serde::Deserializer<'de>>(from: D) -> Result<Share, D::Error> {
        f64::deserialize(from).map(|parts| Share(1.0 / parts))
    }
}

fn bin(tight: bool) -> Result<Net, BuildError> {
    let mut b = NetBuilder::new();
    b.exposed();
    let turns = b.place::<i64>("In");
    let slots = b.place::<i64>("Slots");
    b.serializable(turns);
    b.serializable(slots);
    if tight {
        b.capacity(slots, 2);
    }
    b.seed(turns, [0; 3]);
    b.transition(
        "Work",
        (TakeArc::new(turns).named("n"),),
        (),
        |_: Lent<i64>| {},
    )
    .waits_for_launch()
    .auto_concurrency(9);
    b.build()
}

/// `times` firings of `transition`, each waiting for its launch.
fn wait(net: &mut Net, transition: &str, times: u64) {
    let transition = net.transition_named(transition).expect("declared");
    for _ in 0..times {
        net.fire_with(transition, Launch::default())
            .expect("it may fire")
            .expect("one");
    }
}

/// The net at `depth`, with its subnets.
fn net(sides: &[Side; 3], depth: usize, asked: &Asked) -> Result<Net, BuildError> {
    let side = &sides[depth];
    let mut bins = Templates::new();
    bins.register("Plain Bin", |_: &Params| bin(false));
    bins.register("Tight Bin", |_: &Params| bin(true));
    let mut b = NetBuilder::new();
    b.exposed();
    b.templates(&bins);
    let subnet = |b: &mut NetBuilder| -> Result<(), BuildError> {
        if depth == 2 {
            return Ok(());
        }
        let inner = match side.saved {
            true => {
                let (sides, asked) = (sides.clone(), Arc::clone(asked));
                let mut one = Templates::new();
                one.register(NAMES[depth + 1], move |_: &Params| {
                    net(&sides, depth + 1, &asked)
                });
                one.build(NAMES[depth + 1], &Params::new()).expect("a net")
            }
            false => net(sides, depth + 1, asked)?,
        };
        b.subnet_place("Inside", inner);
        Ok(())
    };
    if side.inside_first {
        subnet(&mut b)?;
    }
    let numbers = b.place::<i64>("P");
    b.serializable(numbers);
    if let Some(capacity) = side.capacity {
        b.capacity(numbers, capacity);
    }
    let asks = Arc::clone(asked);
    b.key(numbers, "tag", move |number: &i64| {
        asks.lock().unwrap().push(*number);
        assert!(*number != BAD_KEY, "no tag");
        *number
    });
    b.seed(numbers, [5]);
    let turns = b.place::<i64>("Turns");
    b.serializable(turns);
    b.seed(turns, [0; 3]);
    if !side.inside_first {
        subnet(&mut b)?;
    }
    let held = b.place_nested::<Net>("Bins");
    b.serializable(held);
    b.autonomous(held, false);
    b.seed(
        held,
        [bins.build("Plain Bin", &Params::new()).expect("a bin")],
    );
    b.param("rate", Share(1.0));
    b.transition(
        "Wait",
        (TakeArc::new(turns).named("n"),),
        (),
        |_: Lent<i64>| {},
    )
    .waits_for_launch()
    .auto_concurrency(9);
    b.transition(
        "Tip",
        (TakeArc::new(held).reaching(["Slots"]).named("bin"),),
        (),
        |_: Lent<Net>| {},
    );
    b.build()
}

/// The firings that wait, made in the net at `depth` and in its subnets: a
/// net with one goes into no other.
fn make_wait(net: &mut Net, sides: &[Side; 3], depth: usize) {
    wait(net, "Wait", sides[depth].firings);
    let bins = net.place_named("Bins").expect("declared");
    let (token, _) = net.tokens(bins).next().expect("a bin");
    net.nested_scope(bins, token, |nets| {
        wait(nets[0].1, "Work", sides[depth].carried);
    })
    .expect("free");
    if depth < 2 {
        let inside = net.place_named("Inside").expect("declared");
        net.subnet_scope(inside, |subnet| make_wait(subnet, sides, depth + 1))
            .expect("free");
    }
}

impl Scene {
    /// The depths a form is given to: the net loaded's, and each subnet's a
    /// form reaches. Of a marking alone, not `whole`, the outermost form's
    /// marking is given whatever the form leaves out.
    fn given(&self, whole: bool) -> usize {
        let marked = |at: usize| (at == 0 && !whole) || self.sides[at].left_out != LeftOut::Marking;
        let reached = |&at: &usize| {
            self.sides[at].saved && self.sides[at].inside == Entry::Form && marked(at)
        };
        1 + (0..2).take_while(reached).count()
    }

    /// The nets a form is given to, each as the turn of its `P` comes.
    fn in_turn(&self, whole: bool) -> Vec<(usize, &Side)> {
        let mut turns = Vec::new();
        for (depth, side) in self.sides[..self.given(whole)].iter().enumerate().rev() {
            let at = if side.inside_first { turns.len() } else { 0 };
            turns.insert(at, (depth, side));
        }
        turns
    }

    fn marking(&self, depth: usize) -> Value {
        let side = &self.sides[depth];
        let numbers: Vec<Value> = side
            .tokens
            .iter()
            .map(|number| match number {
                Number::Fits => json!(7),
                Number::Wrong => json!("x"),
                Number::BadKey => json!(BAD_KEY),
            })
            .collect();
        let bins: Vec<Value> = side
            .bins
            .iter()
            .map(|tight| {
                let name = if *tight { "Tight Bin" } else { "Plain Bin" };
                json!({
                    "template": name, "marking": {}, "params": {}, "switched_on": {"Work": true},
                    "autonomous": {},
                })
            })
            .collect();
        let mut marking = json!({"P": numbers, "Bins": bins});
        if !side.list {
            marking["P"] = json!(3);
        }
        if side.absent {
            marking["Attic"] = json!([]);
        }
        if depth < 2 {
            match side.inside {
                Entry::LeftOut => {}
                Entry::Form => marking["Inside"] = json!([self.form(depth + 1)]),
                Entry::Malformed => marking["Inside"] = json!([]),
                Entry::OtherTemplate => {
                    let mut other = self.form(depth + 1);
                    other["template"] = json!("Shed");
                    marking["Inside"] = json!([other]);
                }
            }
        }
        marking
    }

    fn form(&self, depth: usize) -> Value {
        let side = &self.sides[depth];
        let mut form = json!({
            "template": NAMES[depth],
            "marking": self.marking(depth),
            "params": match side.rate {
                Rate::LeftOut => json!({}),
                Rate::Fits => json!({"rate": 2.5}),
                Rate::Kind => json!({"rate": "fast"}),
                Rate::NoData => json!({"rate": 0.0}),
            },
            "switched_on": {
                "Wait": if side.switches { json!(true) } else { json!("no") }, "Tip": true,
            },
            "autonomous": {"Bins": if side.autonomous { json!(true) } else { json!("sideways") }},
            "counts": {"Wait": if side.counts { json!({"landed": 1, "failed": 0}) } else { json!(1) }},
        });
        if depth < 2 {
            form["autonomous"]["Inside"] = json!(true);
        }
        if side.absent {
            form["autonomous"]["Turns"] = json!(false);
            form["params"]["colour"] = json!(1);
            form["switched_on"]["Fly"] = json!(true);
            form["counts"]["Fly"] = json!({});
            form["swiched_on"] = json!({});
        }
        match side.built_with {
            BuiltWith::Fits => form["built_with"] = json!({"rate": 1.0}),
            BuiltWith::LeftOut => {}
            BuiltWith::Another => form["built_with"] = json!({"rate": 3.0}),
            BuiltWith::Empty => form["built_with"] = json!({}),
            BuiltWith::Kind => form["built_with"] = json!({"rate": "slow"}),
            BuiltWith::NoData => form["built_with"] = json!({"rate": 0.0}),
        }
        if side.absent && side.built_with != BuiltWith::LeftOut {
            form["built_with"]["hoses"] = json!(1);
        }
        let left_out = |of: &mut Value, name: &str| {
            of.as_object_mut().expect("an object").remove(name);
        };
        if side.left_out == LeftOut::Switch {
            left_out(&mut form["switched_on"], "Tip");
        }
        if side.left_out == LeftOut::Bins {
            left_out(&mut form["autonomous"], "Bins");
        }
        if let Some(key) = side.left_out.key(depth) {
            left_out(&mut form, key);
        }
        form
    }

    /// Every reason a load of a marking alone, or, `whole`, of a saved form,
    /// is refused for, by the rule's order, from what the scene says alone.
    pub fn reckoned(&self, whole: bool) -> Vec<Reason> {
        let given = self.sides[..self.given(whole)].iter().enumerate();
        let mut given: Vec<(usize, &Side)> = given.collect();
        let form = |depth: usize| whole || depth > 0;
        // Of a form of a net built otherwise, or saved from another template,
        // its keys alone are looked at, and no form inside it.
        let otherwise = given
            .iter()
            .position(|&(depth, side)| form(depth) && side.built_otherwise());
        let apart = match otherwise {
            Some(at) => {
                let (depth, side) = given[at];
                given.truncate(at);
                Some((depth, side, "built otherwise"))
            }
            None => given
                .iter()
                .find(|(depth, side)| {
                    let marked = !(form(*depth) && side.left_out == LeftOut::Marking);
                    *depth < 2 && side.saved && side.inside == Entry::OtherTemplate && marked
                })
                .map(|(depth, _)| (depth + 1, &self.sides[depth + 1], "template")),
        };
        let mut found: Vec<Reason> = Vec::new();
        let mut add = |depth: usize, what: &str| found.push((depth, what.to_owned()));
        if let Some((depth, _, what)) = apart {
            add(depth, what);
        }
        for &(depth, side) in given.iter().filter(|(_, side)| side.absent) {
            if form(depth) {
                add(depth, "absent key");
                if side.left_out != LeftOut::Params {
                    add(depth, "absent parameter");
                }
                if side.built_with != BuiltWith::LeftOut {
                    add(depth, "absent built_with");
                }
                // Its counts name the transition too.
                add(depth, "absent transition");
                if side.left_out != LeftOut::Autonomous {
                    add(depth, "absent autonomous");
                }
            }
            if !(form(depth) && side.left_out == LeftOut::Marking) {
                add(depth, "absent place");
            }
        }
        if let Some((depth, side, what)) = apart
            && side.absent
        {
            add(depth, "absent key");
            if what == "built otherwise" && side.built_with != BuiltWith::LeftOut {
                add(depth, "absent built_with");
            }
        }
        // What each leaves out: a key, and every name under it.
        for &(depth, side) in given.iter().filter(|(depth, _)| form(*depth)) {
            if side.left_out.key(depth).is_some() {
                add(depth, "left out keys");
            }
            if side.rate == Rate::LeftOut || side.left_out == LeftOut::Params {
                add(depth, "left out params");
            }
            if side.built_with == BuiltWith::Empty {
                add(depth, "left out built_with");
            }
            if matches!(side.left_out, LeftOut::Switch | LeftOut::Switches) {
                add(depth, "left out switched_on");
            }
            if matches!(side.left_out, LeftOut::Bins | LeftOut::Autonomous) {
                add(depth, "left out autonomous");
            }
            let unmarked = side.inside == Entry::LeftOut || side.left_out == LeftOut::Marking;
            if depth < 2 && side.saved && unmarked {
                add(depth, "left out marking");
            }
        }
        if let Some((depth, side, what)) = apart {
            let key = side.left_out.key(depth);
            if key.is_some_and(|key| (what, key) != ("template", "template")) {
                add(depth, "left out keys");
            }
        }
        if !found.is_empty() {
            return found;
        }
        let mut add = |depth: usize, what: &str| found.push((depth, what.to_owned()));
        let turns = self.in_turn(whole);
        for &(depth, side) in &turns {
            let entry = depth < 2 && side.saved && side.inside == Entry::Malformed;
            if entry && side.inside_first {
                add(depth, "entry");
            }
            let wrong = side.tokens.iter().filter(|each| **each == Number::Wrong);
            match side.list {
                true => wrong.for_each(|_| add(depth, "token")),
                false => add(depth, "list"),
            }
            if entry && !side.inside_first {
                add(depth, "entry");
            }
        }
        for &(depth, side) in turns.iter().filter(|(_, side)| side.list) {
            let bad = side.tokens.iter().filter(|each| **each == Number::BadKey);
            bad.for_each(|_| add(depth, "key"));
        }
        // `Bins` comes after the subnet.
        for &(depth, side) in given.iter().rev() {
            side.bins
                .iter()
                .filter(|tight| **tight)
                .for_each(|_| add(depth, "net"));
        }
        for &(depth, side) in given.iter().filter(|(depth, _)| form(*depth)) {
            match side.rate {
                Rate::Kind => add(depth, "kind"),
                Rate::NoData => add(depth, "no data"),
                _ => {}
            }
            match side.built_with {
                BuiltWith::Kind => add(depth, "kind built_with"),
                BuiltWith::NoData => add(depth, "no data built_with"),
                _ => {}
            }
        }
        for &(depth, side) in given.iter().filter(|(depth, _)| form(*depth)) {
            if !side.switches {
                add(depth, "switches");
            }
            if !side.autonomous && side.left_out != LeftOut::Bins {
                add(depth, "autonomous");
            }
            if !side.counts {
                add(depth, "counts");
            }
        }
        // Whether or not the form mentions it: in every net a template built
        // around it, unless what it is given there cannot be read.
        for (depth, side) in self.sides[..2].iter().enumerate() {
            if !side.saved {
                add(depth, "unsaved");
                break;
            }
            if side.inside == Entry::Malformed && depth < given.len() {
                break;
            }
        }
        if !whole {
            for (at, _) in self
                .around
                .iter()
                .enumerate()
                .filter(|(_, exposed)| !**exposed)
            {
                add(0, &format!("around {at}"));
            }
        }
        for &(depth, side) in turns.iter().filter(|(_, side)| side.list) {
            if side
                .capacity
                .is_some_and(|capacity| side.tokens.len() > capacity as usize)
            {
                add(depth, "full");
            }
        }
        // The net's own, then level by level: a subnet's own as its place's
        // turn comes, then what the tokens beside it carry.
        for (depth, side) in self.sides.iter().enumerate() {
            for firing in 1..=side.firings {
                add(depth, &format!("firing {firing}"));
            }
            if depth > 0 {
                for firing in 1..=self.sides[depth - 1].carried {
                    add(depth - 1, &format!("carried {firing}"));
                }
            }
        }
        for firing in 1..=self.sides[2].carried {
            add(2, &format!("carried {firing}"));
        }
        found
    }

    /// Does away with what `reason` says.
    fn remove(&mut self, (depth, what): &Reason) {
        let side = &mut self.sides[*depth];
        let mut fits = |bad: Number| {
            let at = side.tokens.iter().position(|each| *each == bad);
            side.tokens[at.expect("one")] = Number::Fits;
        };
        match what.as_str() {
            "token" => fits(Number::Wrong),
            "key" => fits(Number::BadKey),
            "list" => side.list = true,
            "entry" => side.inside = Entry::Form,
            "net" => {
                let at = side.bins.iter().position(|tight| *tight);
                side.bins[at.expect("one")] = false;
            }
            "kind" | "no data" => side.rate = Rate::Fits,
            "built otherwise"
            | "left out built_with"
            | "kind built_with"
            | "no data built_with" => side.built_with = BuiltWith::Fits,
            "switches" => side.switches = true,
            "autonomous" => side.autonomous = true,
            "counts" => side.counts = true,
            "unsaved" => side.saved = true,
            "full" => side.capacity = None,
            "template" => self.sides[*depth - 1].inside = Entry::Form,
            "left out params" if side.left_out != LeftOut::Params => side.rate = Rate::Fits,
            "left out marking" if side.left_out != LeftOut::Marking => side.inside = Entry::Form,
            what if what.starts_with("left out") => side.left_out = LeftOut::Nothing,
            what if what.starts_with("absent") => side.absent = false,
            what if what.starts_with("firing") => side.firings -= 1,
            what if what.starts_with("carried") => side.carried -= 1,
            what => {
                let at = what.strip_prefix("around ").and_then(|at| at.parse().ok());
                let at: usize = at.expect("a net around");
                self.around[at] = true;
            }
        }
    }

    /// The numbers the key functions are asked of: each that is one, once.
    fn numbers(&self) -> Vec<i64> {
        let given = self.sides[..self.given(false)]
            .iter()
            .filter(|side| side.list);
        let mut numbers: Vec<i64> = given
            .flat_map(|side| &side.tokens)
            .filter_map(|number| match number {
                Number::Fits => Some(7),
                Number::BadKey => Some(BAD_KEY),
                Number::Wrong => None,
            })
            .collect();
        numbers.sort_unstable();
        numbers
    }
}

/// A net with `inner` as its subnet, or, `carried`, in a token.
fn around(inner: Net, carried: bool, exposed: bool) -> Net {
    let mut b = NetBuilder::new();
    if exposed {
        b.exposed();
    }
    if carried {
        let nets = b.place_nested::<Net>("Net");
        b.autonomous(nets, false);
        b.seed(nets, [inner]);
    } else {
        b.subnet_place("Net", inner);
    }
    b.build().expect("a net around")
}

/// Calls `f` with the net `depth` nets inside `net`, lent from each around.
fn lent<R>(net: &mut Net, depth: usize, f: &mut dyn FnMut(&mut Net) -> R) -> R {
    if depth == 0 {
        return f(net);
    }
    let place = net.place_named("Net").expect("declared");
    let token = net.tokens(place).next().map(|(token, _)| token);
    match token {
        Some(token) => net
            .nested_scope(place, token, |nets| lent(nets[0].1, depth - 1, f))
            .expect("free"),
        None => net
            .subnet_scope(place, |inner| lent(inner, depth - 1, f))
            .expect("free"),
    }
}

/// Everything a refused load leaves as it was, at every depth.
fn standing(net: &Net) -> String {
    let mut seen = String::new();
    for (place, info) in net.places() {
        let ids: Vec<_> = net.tokens(place).map(|(id, _)| id).collect();
        seen += &format!("{} {ids:?} {:?};", info.name, info.autonomous);
        if let Some(subnet) = net.subnet(place) {
            seen += &standing(subnet);
        }
    }
    let switched_on: Vec<_> = net
        .transitions()
        .map(|(id, _)| net.is_switched_on(id))
        .collect();
    let rate = net.param::<Share>("rate").map(|share| share.0);
    seen + &format!(
        "{switched_on:?} {:?} {rate:?} {}",
        net.counts(),
        net.state_counter()
    )
}

/// A refusal's reasons as the reckoning writes them.
pub fn as_reckoned(refusal: &CommandError) -> Vec<Reason> {
    let mut around = 0;
    let mut each = |reason: &NetError| net_reason(reason, &mut around);
    match refusal {
        CommandError::Net(first) => first.reasons().map(&mut each).collect(),
        other => panic!("no reason of a load: {other:?}"),
    }
}

fn command_reason(reason: &CommandError) -> Reason {
    let what = match reason {
        CommandError::Net(reason) => return net_reason(reason, &mut 0),
        CommandError::InvalidParam { .. } => "kind",
        CommandError::InBuiltWith { source } => {
            let what = match command_reason(source).1.as_str() {
                "absent parameter" => "absent built_with".to_owned(),
                what => format!("{what} built_with"),
            };
            return (0, what);
        }
        CommandError::NoSuchParamName { .. } => "absent parameter",
        CommandError::NoSuchTransitionName { .. } => "absent transition",
        other => panic!("no reason of a load: {other:?}"),
    };
    (0, what.to_owned())
}

fn net_reason(reason: &NetError, around: &mut usize) -> Reason {
    let what = match reason {
        NetError::CannotLoadSubnet { source, .. } => {
            let (depth, what) = match source.downcast_ref::<CommandError>() {
                Some(reason) => command_reason(reason),
                None => (0, "template".to_owned()),
            };
            return (depth + 1, what);
        }
        NetError::MalformedSave { what, .. } => match what.as_str() {
            "P" => "list",
            "Inside" => "entry",
            "switched_on" => "switches",
            "swiched_on" => "absent key",
            other => other,
        },
        NetError::IncompleteSave { part, .. } => return (0, format!("left out {part}")),
        NetError::BuiltOtherwise { params, .. } if params == &["rate"] => "built otherwise",
        NetError::SavedFromAnotherTemplate { .. } => "template",
        NetError::UnknownPlace { .. } => "absent place",
        NetError::HoldsNoNets { .. } => "absent autonomous",
        NetError::InvalidToken { .. } => "token",
        NetError::KeyRefused { .. } => "key",
        NetError::ReachWithoutMost { .. } => "net",
        NetError::ParamNotSerializable { .. } => "no data",
        NetError::SubnetNotSaved { .. } => "unsaved",
        NetError::PlaceFull { .. } => "full",
        NetError::EncapsulatedNet { net, why, .. } => {
            // The encapsulated nets alone are told, by their ids.
            let _ = (net, why);
            *around += 1;
            return (0, format!("around #{}", *around - 1));
        }
        NetError::InFlight { firing, path, .. } => {
            let subnets = path
                .iter()
                .filter(|step| matches!(step, PathStep::Subnet { .. }))
                .count();
            let which = if subnets < path.len() {
                "carried"
            } else {
                "firing"
            };
            return (subnets, format!("{which} {firing}"));
        }
        other => panic!("no reason of a load: {other:?}"),
    };
    (0, what.to_owned())
}

/// `reasons` with each net around by which of those told it is, as a refusal
/// names it by its id alone.
fn numbered(reasons: Vec<Reason>) -> Vec<Reason> {
    let mut around = 0;
    reasons
        .into_iter()
        .map(|(depth, what)| {
            if !what.starts_with("around") {
                return (depth, what);
            }
            around += 1;
            (depth, format!("around #{}", around - 1))
        })
        .collect()
}

/// The reasons the library tells for the scene's load of a marking, none
/// where it lands.
pub fn told(scene: &Scene) -> Result<Vec<Reason>, TestCaseError> {
    let asked = Asked::default();
    let mut outer = net(&scene.sides, 0, &asked).expect("a net");
    for (at, exposed) in scene.around.iter().enumerate() {
        outer = around(outer, scene.carried && at == 0, *exposed);
    }
    let marking: Marking = serde_json::from_value(scene.marking(0)).unwrap_or_default();
    lent(&mut outer, scene.around.len(), &mut |net| {
        make_wait(net, &scene.sides, 0);
        asked.lock().unwrap().clear();
        let before = standing(net);
        let refused = net.import_marking(&marking);
        let mut numbers = std::mem::take(&mut *asked.lock().unwrap());
        numbers.sort_unstable();
        let Err(refusal) = refused else {
            prop_assert_eq!(numbers, scene.numbers());
            let numbers = net.place_named("P").expect("declared");
            prop_assert_eq!(net.count(numbers), scene.sides[0].tokens.len());
            return Ok(Vec::new());
        };
        prop_assert_eq!(standing(net), before, "a refused load changes nothing");
        let found = as_reckoned(&refusal);
        let alone = told_alone(&found[0].1);
        let expected = if alone { Vec::new() } else { scene.numbers() };
        prop_assert_eq!(numbers, expected, "each number is asked once, or none");
        prop_assert_eq!(
            said(&refusal.message_naming(None, None)),
            three_of_each(&found)
        );
        Ok(found)
    })
}

/// Whether the reason `what` is told alone, and each of its kind said.
fn told_alone(what: &str) -> bool {
    what.starts_with("absent")
        || what.starts_with("left out")
        || ["template", "built otherwise"].contains(&what)
}

/// The words of a restore of the scene's form, none where it lands.
fn restored(scene: &Scene) -> Option<String> {
    let asked = Asked::default();
    let sides = scene.sides.clone();
    let mut templates = Templates::new();
    templates.register(NAMES[0], move |_: &Params| {
        let mut net = net(&sides, 0, &asked)?;
        make_wait(&mut net, &sides, 0);
        Ok::<_, BuildError>(net)
    });
    let refused = templates.restore(scene.form(0)).err()?;
    Some(refused.to_string())
}

/// The reasons a message says, as the reckoning writes them but for the
/// number of a firing; how many more there are of a kind is left out.
fn said(words: &str) -> Vec<Reason> {
    let words = words.strip_prefix("template \"Yard\": ").unwrap_or(words);
    words
        .split("; also, ")
        .map(|each| {
            let mut depth = 0;
            let mut rest = each;
            while let Some(inside) = rest.strip_prefix("in subnet place \"Inside\": ") {
                (depth, rest) = (depth + 1, inside);
            }
            let has = |words: &str| rest.contains(words);
            let built_with = rest.starts_with("in \"built_with\": ");
            let what = match () {
                () if built_with && has("the net declares no parameter") => "absent built_with",
                () if built_with && has("gives no parameter") => "left out built_with",
                () if built_with && has("cannot be saved") => "no data built_with",
                () if built_with && has("value does not parse") => "kind built_with",
                // The second of a form that does not say what its net was
                // built with.
                () if has("was built with another value of parameter \"rate\"")
                    || has(
                        "gives parameter \"rate\" another value than this net was built with",
                    ) =>
                {
                    "built otherwise"
                }
                () if has("is encapsulated") => "around",
                () if has("token does not parse") => "token",
                () if has("the tokens of") => "list",
                () if has("the entry of") => "entry",
                () if has("its key function panicked") => "key",
                () if has("no most") => "net",
                () if has("cannot be saved") => "no data",
                () if has("value does not parse") => "kind",
                () if has("switched_on must") => "switches",
                () if has("autonomous must") => "autonomous",
                () if has("counts must") => "counts",
                () if has("no saved form") => "unsaved",
                () if has("has a capacity of 1 ") || has("has a capacity of 2 ") => "full",
                () if has("the saved net leaves out") => "left out keys",
                () if has("the saved net gives no parameter") => "left out params",
                () if has("the saved net gives no switch") => "left out switched_on",
                () if has("the saved net does not say whether nets are autonomous") => {
                    "left out autonomous"
                }
                () if has("the saved net gives no entry") => "left out marking",
                () if has("a saved net has no key") => "absent key",
                () if has("the net declares no parameter") => "absent parameter",
                () if has("no transition named") => "absent transition",
                () if has("the net holds no nets in place") => "absent autonomous",
                () if has("no place named") => "absent place",
                () if has("the saved net is a") => "template",
                () if has("transition \"Work\"") => "carried",
                () if has("transition \"Wait\"") => "firing",
                () => panic!("no reason of a load: {rest}"),
            };
            // The way to a firing's net is told by its own words.
            let at = if matches!(what, "carried" | "firing") {
                9
            } else {
                depth
            };
            (at, what.to_owned())
        })
        .collect()
}

/// `reasons` as a message says them ([`said`]): of one kind the first three,
/// but each that is told alone.
fn three_of_each(reasons: &[Reason]) -> Vec<Reason> {
    let kind = |what: &str| match what {
        what if what.starts_with("firing") || what.starts_with("carried") => "under way".to_owned(),
        "list" | "entry" => "part".to_owned(),
        what if what.starts_with("around") => "around".to_owned(),
        "kind built_with" => "kind".to_owned(),
        "no data built_with" => "no data".to_owned(),
        what => what.to_owned(),
    };
    reasons
        .iter()
        .enumerate()
        .filter(|(at, (_, what))| {
            let alike = |other: &&Reason| kind(&other.1) == kind(what);
            told_alone(what) || reasons[..*at].iter().filter(alike).count() < 3
        })
        .map(|(_, (depth, what))| {
            let first = what.split(' ').next().expect("a word");
            match first {
                "firing" | "carried" => (9, first.to_owned()),
                "around" => (0, "around".to_owned()),
                _ => (*depth, what.clone()),
            }
        })
        .collect()
}

pub fn scene() -> impl Strategy<Value = Scene> {
    let often = || prop::bool::weighted(0.8);
    let number = prop_oneof![
        2 => Just(Number::Fits), 1 => Just(Number::Wrong), 1 => Just(Number::BadKey),
    ];
    let rate = prop_oneof![
        1 => Just(Rate::LeftOut), 5 => Just(Rate::Fits), 5 => Just(Rate::Kind),
        5 => Just(Rate::NoData),
    ];
    let built_with = prop_oneof![
        8 => Just(BuiltWith::Fits), 1 => Just(BuiltWith::LeftOut), 1 => Just(BuiltWith::Another),
        1 => Just(BuiltWith::Empty), 2 => Just(BuiltWith::Kind), 2 => Just(BuiltWith::NoData),
    ];
    let left_out = prop_oneof![
        30 => Just(LeftOut::Nothing), 1 => Just(LeftOut::Switch), 1 => Just(LeftOut::Template),
        1 => Just(LeftOut::Marking), 1 => Just(LeftOut::Params), 1 => Just(LeftOut::Switches),
        1 => Just(LeftOut::Bins), 1 => Just(LeftOut::Autonomous),
    ];
    let entry = prop_oneof![
        1 => Just(Entry::LeftOut), 6 => Just(Entry::Form),
        1 => Just(Entry::Malformed), 1 => Just(Entry::OtherTemplate),
    ];
    let side = (
        (prop::collection::vec(number, 0..4), often()),
        prop::option::of(1..3_u32),
        (rate, built_with, often(), often(), often()),
        (prop::bool::weighted(0.08), left_out),
        prop::collection::vec(prop::bool::weighted(0.4), 0..3),
        (0..3_u64, 0..3_u64),
        (entry, prop::bool::weighted(0.9), any::<bool>()),
    )
        .prop_map(
            |((tokens, list), capacity, given, alone, bins, waits, inside)| {
                let (rate, built_with, switches, autonomous, counts) = given;
                Side {
                    tokens,
                    list,
                    capacity,
                    rate,
                    built_with,
                    switches,
                    autonomous,
                    counts,
                    absent: alone.0,
                    left_out: alone.1,
                    bins,
                    firings: waits.0,
                    carried: waits.1,
                    inside: inside.0,
                    saved: inside.1,
                    inside_first: inside.2,
                }
            },
        );
    let around = prop::collection::vec(any::<bool>(), 0..3);
    ([side.clone(), side.clone(), side], any::<bool>(), around).prop_map(
        |(mut sides, carried, around)| {
            // A `Marking` is typed: what it gives a place is a list.
            sides[0].list = true;
            Scene {
                sides,
                carried,
                around,
            }
        },
    )
}

/// Holds the scene to the reckoning, then again as each cause is removed, by
/// `order`.
fn check(mut scene: Scene, order: Vec<prop::sample::Index>) -> Result<(), TestCaseError> {
    let mut order = order.into_iter();
    loop {
        let reckoned = numbered(scene.reckoned(false));
        prop_assert_eq!(&told(&scene)?, &reckoned, "{:?}", scene);
        let whole = scene.reckoned(true);
        let words = restored(&scene);
        let expected = (!whole.is_empty()).then(|| three_of_each(&whole));
        prop_assert_eq!(
            words.as_deref().map(said),
            expected,
            "{:?}: {:?}",
            scene,
            words
        );
        if whole.is_empty() && reckoned.is_empty() {
            return Ok(());
        }
        let left = if whole.is_empty() {
            scene.reckoned(false)
        } else {
            whole
        };
        let cause = &left[order.next().expect("enough").index(left.len())];
        scene.remove(cause);
    }
}

proptest! {
    #![proptest_config(seeded(256))]

    #[test]
    fn the_reasons_told_are_those_reckoned_and_without_their_causes_the_load_lands(
        scene in scene(),
        order in prop::collection::vec(any::<prop::sample::Index>(), 120),
    ) {
        check(scene, order)?;
    }
}
