//! What the tests of nets of amounts share: a runner that serves one net,
//! asked by request, each line it answers decoded from its text.

use std::time::Duration;

use petritype::{Net, NetBuilder, TransitionBuilder};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, LoadError, NetEntry, Outgoing, Owner, Params};
use serde_json::{Value, json};

/// A runner with its net, `net`, loaded.
pub struct Served {
    owner: Owner,
}

impl Served {
    /// Serves the net `build` makes, on the real clock.
    pub fn new(build: impl Fn() -> Net + Send + Sync + 'static) -> Served {
        Served::on(build, json!({"kind": "real"}))
    }

    /// The same, on `clock`.
    pub fn on(build: impl Fn() -> Net + Send + Sync + 'static, clock: Value) -> Served {
        let entry = NetEntry::new("net", move |_: &Params| Ok::<_, LoadError>(build()));
        let owner = Owner::new(vec![entry], Default::default(), Duration::from_secs(30));
        let mut served = Served { owner };
        let lines = served.ask("load", json!({"net": "net", "clock": clock}));
        result(&lines);
        served
    }

    /// The lines `method` is answered with, those of the turns a run then
    /// takes among them.
    pub fn ask(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.answer(Request {
            id: "1".into(),
            method: method.into(),
            params,
        })
    }

    /// The lines the request `line`, as its text, is answered with.
    pub fn line(&mut self, line: &str) -> Vec<Value> {
        self.answer(Request::parse(line).expect("a request"))
    }

    fn answer(&mut self, request: Request) -> Vec<Value> {
        let mut lines = Vec::new();
        let mut next = Some(Input::Request(request));
        while let Some(input) = next.take() {
            for outgoing in self.owner.handle(input) {
                if let Outgoing::Line(line) = outgoing {
                    lines.push(petritype::json_from_text(&line).expect("a JSON line"));
                }
            }
            next = self.owner.wants_tick().then_some(Input::Tick);
        }
        lines
    }

    pub fn fire(&mut self, transition: &str) -> Vec<Value> {
        self.ask("fire", json!({"transition": transition}))
    }

    /// The state of the loaded net, which a reader takes back as it was sent.
    pub fn state(&mut self) -> Value {
        self.state_of(json!({}))
    }

    /// The state of the net `address` names.
    pub fn state_of(&mut self, address: Value) -> Value {
        let state = result(&self.ask("get_state", address)).clone();
        let read: petritype_runner::protocol::State =
            serde_json::from_value(state.clone()).expect("a state");
        assert_eq!(serde_json::to_value(&read).expect("JSON"), state);
        state
    }
}

/// The result among `lines`.
#[track_caller]
pub fn result(lines: &[Value]) -> &Value {
    let mut found = lines.iter().filter_map(|line| line.get("result"));
    found
        .next()
        .unwrap_or_else(|| panic!("no result: {lines:?}"))
}

/// The error among `lines`.
#[track_caller]
pub fn error(lines: &[Value]) -> &Value {
    let mut found = lines.iter().filter_map(|line| line.get("error"));
    found
        .next()
        .unwrap_or_else(|| panic!("no error: {lines:?}"))
}

/// What each line of `method` among `lines` tells.
pub fn told<'a>(lines: &'a [Value], method: &str) -> Vec<&'a Value> {
    let of_it = lines.iter().filter(|line| line["method"] == method);
    of_it.map(|line| &line["params"]).collect()
}

/// A transition whose function does nothing, inline, up to 9 at once.
pub fn moves<'b>(b: &'b mut NetBuilder, name: &str) -> TransitionBuilder<'b> {
    let mut transition = b.transition(name, (), (), || ());
    transition.inline().auto_concurrency(9);
    transition
}

/// One whose firings wait for their launch.
pub fn waits<'b>(b: &'b mut NetBuilder, name: &str) -> TransitionBuilder<'b> {
    let mut transition = moves(b, name);
    transition.waits_for_launch();
    transition
}
