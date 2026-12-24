//! The traffic light net: cars wait at a light that cycles red, green and
//! amber, and all go when it turns green.
//!
//! This is the conformance net `traffic-light` of the shared protocol
//! (`../petritype/PROTOCOL.md` §11), the reset-arc half of the
//! arcs-on-empty-places example: its places, transitions, arcs, outputs,
//! controls and styles match its Python twin's,
//! `../petritype/examples/arcs_on_empty_places/traffic_light.py`, so that
//! both runners replay the transcript over it. It depends on `petritype` and `serde` only, so that a runner's
//! example binary can include this file as it is.
//!
//! Every place is serializable, and `Waiting` is the net's port: the net is
//! encapsulated, as every net not declared exposed is, so from outside it takes
//! tokens only there, the cars. The light is one place, `Light`, holding
//! one token, a [`Colour`]: red, green or amber, whose JSON form is the
//! plain string, `"red"`. It starts red. Cars are strings; they arrive in
//! `Waiting` from outside and go to `Passed`. The colours go round
//! red, green, amber and red again ([`next_colour`]). Three transitions, one
//! that moves the cars, one that changes the light and one that holds it,
//! declared in this order:
//!
//! - `Go`, guarded on green and someone waiting, *takes every car* in
//!   `Waiting` (a reset arc: oldest first, all consumed) and *reads* `Light`
//!   (a [`ReadArc`]: the colour is lent where it lies, not taken), and writes the
//!   cars, oldest first, to `Passed`. The light's token is untouched: it
//!   keeps its id.
//! - `Change`, unguarded, takes the light and writes the next colour back
//!   to `Light`. It is always enabled: the light cycles by itself and the
//!   net never quiesces, as a real junction does not.
//! - `Hold`, an officer holding the light at its colour, *reads* `Light` and
//!   [waits for its launch](petritype::TransitionBuilder::waits_for_launch):
//!   a firing chosen for it is reserved, not launched, and holds the light it
//!   reads, so `Change`, which takes the light, waits for a free token and
//!   the light stays as it is. A launch lets it go: only then does [`hold`]
//!   run, reading the reason the launch handed it, and note the hold in
//!   `Holds`, `"held at red for the parade"`, and in the firing's note,
//!   `"held for the parade"`. Declared last, it is the net's
//!   choice for one firing only when nothing declared before it can fire; a
//!   step, which fires every transition it can, reserves it beside `Go`.
//!
//! `Go` needs "someone waiting" in its guard because a [`ResetArc`]
//! accepts an empty place, and the net's own choice, under the default
//! tie-break, is the first declared: without it `Go` would fire at every
//! green taking nothing, and `Change` would never fire. The guard leaves the
//! choice to `Change` when the queue is empty, so this example never fires a
//! reset arc on an empty queue (the shop's survey shows the zero case).
//! `Go`'s only consuming arc is the reset arc, which is what
//! `assert_no_source_transitions` flags, and `Hold` only reads; `Go`'s guard
//! makes it safe, and `Hold` fires no more often than it is launched, so this
//! net does not ask for that check. `Change` takes from `Light` and
//! writes back to it, a loop that `assert_acyclic` would refuse, so this
//! net does not ask for that one either.
//!
//! What the net declares beside its shape, which a viewer draws without
//! knowing the net:
//!
//! - The light's token has the fill of the lamp it lights ([`TokenStyle`]:
//!   red `#ff6347`, green `#32cd32`, amber `#ffa500`), and `Light` is
//!   filled with its token's fill ([`PlaceStyle::fill_token`]).
//! - Four controls, in this order: `car` (`+ Car`), an inject into
//!   `Waiting` given a text box, which adds a car named as typed, or `Car N`
//!   when nothing is typed ([`car_name`], read off the marking its `make` is
//!   handed); `change` (`Change`), a button that fires `Change`; `hold`
//!   (`Hold`), a button that fires `Hold`, which reserves it; and `release`
//!   (`Release`), a select of [`REASONS`], at `parade`, that launches
//!   `Hold`'s oldest reservation with the reason chosen.

use petritype::control::{Control, ControlKind, Value};
use petritype::style::{PlaceStyle, Rgb, Style, TokenStyle};
use petritype::{
    AskFiring, BuildError, FiringInfo, Guard, Lent, Net, NetBuilder, PassOn, PlaceRef, ReadArc,
    ResetArc, TakeArc, TransitionId,
};
use serde::{Deserialize, Serialize};

/// The light's colour: the one token of `Light`. Written in JSON as the
/// lower-case string, `"red"`, `"green"` or `"amber"`, and shown as that
/// too: `Display` is the name, and `Debug`, which is the token's label on
/// the wire, the name as a string's `Debug` writes it, `"red"` (as Python's
/// `'red'` reads).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Colour {
    /// Stop.
    Red,
    /// Go.
    Green,
    /// Stop, if you can.
    Amber,
}

impl Colour {
    /// The colour's name, as JSON writes it.
    fn name(self) -> &'static str {
        match self {
            Colour::Red => "red",
            Colour::Green => "green",
            Colour::Amber => "amber",
        }
    }
}

impl std::fmt::Display for Colour {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

impl std::fmt::Debug for Colour {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(self.name(), f)
    }
}

/// The lamp each colour lights, the fill a viewer draws the token in (the
/// junction notebook's tomato, lime green and orange).
impl TokenStyle for Colour {
    fn style(&self) -> Style {
        Style::default().with_fill(match self {
            Colour::Red => Rgb(0xff, 0x63, 0x47),
            Colour::Green => Rgb(0x32, 0xcd, 0x32),
            Colour::Amber => Rgb(0xff, 0xa5, 0x00),
        })
    }
}

/// The net, its places and its transitions. Its controls are on the net
/// ([`Net::controls`]).
pub struct TrafficLight {
    pub net: Net,
    /// The light: one token, its [`Colour`].
    pub light: PlaceRef<Colour>,
    /// Cars waiting at the light, oldest first.
    pub waiting: PlaceRef<String>,
    /// Every car that has gone past the light, in the order they went.
    pub passed: PlaceRef<String>,
    /// Every hold of the light, noted when it was let go.
    pub holds: PlaceRef<String>,
    /// `Go`: everyone waiting goes, while the light is green.
    pub go: TransitionId,
    /// `Change`: the light to its next colour.
    pub change: TransitionId,
    /// `Hold`: an officer holds the light until a launch lets it go.
    pub hold: TransitionId,
}

/// Why an officer holds the light: the options of the `release` control.
pub const REASONS: [&str; 3] = ["ambulance", "parade", "roadworks"];

/// The colour after `colour`: red to green, green to amber, amber to red.
pub fn next_colour(colour: Colour) -> Colour {
    match colour {
        Colour::Red => Colour::Green,
        Colour::Green => Colour::Amber,
        Colour::Amber => Colour::Red,
    }
}

/// The light's colour: the front token of `light`, or `None` while the
/// place is empty.
pub fn colour(net: &Net, light: PlaceRef<Colour>) -> Option<Colour> {
    let (token, _) = net.tokens(light.id()).next()?;
    net.token::<Colour>(light.id(), token).copied()
}

/// The car a press of `+ Car` adds to `Waiting`: `typed` when something was
/// typed, else `Car N`, `N` one more than the cars in `Waiting` and `Passed`
/// together. Read off the marking, with no counter of its own, so that
/// every runtime names it alike.
pub fn car_name(
    net: &Net,
    waiting: PlaceRef<String>,
    passed: PlaceRef<String>,
    typed: &str,
) -> String {
    if typed.is_empty() {
        format!(
            "Car {}",
            net.count(waiting.id()) + net.count(passed.id()) + 1
        )
    } else {
        typed.to_owned()
    }
}

/// `Go`'s transition function: every car that waited, oldest first, for
/// `Passed`; the light was only read.
pub fn go(cars: Vec<Lent<'_, String>>, _light: &Colour) -> (Vec<PassOn<String>>,) {
    (cars.into_iter().map(Lent::pass_on).collect(),)
}

/// `Go`'s guard, asking for the light it reads and the cars it would take:
/// the light is green and a car is waiting. Without the second half the
/// reset arc, which accepts an empty place, would let `Go` fire at every
/// green taking nothing.
pub fn green_and_waiting(light: &Colour, cars: &[&String]) -> bool {
    *light == Colour::Green && !cars.is_empty()
}

/// `Change`'s transition function: the next colour, for `Light`.
pub fn change(light: Lent<'_, Colour>) -> (Colour,) {
    (next_colour(*light),)
}

/// `Hold`'s transition function, run when its launch lets the light go: the
/// hold noted, for `Holds`, with the reason the launch handed it, `"held at
/// red for the parade"`, or `"held at red"` for none; and for a reason, the
/// firing's note, `"held for the parade"`.
pub fn hold(light: &Colour, firing: FiringInfo) -> (String,) {
    let reason = match firing.launch_value() {
        Value::Text(reason) => Some(reason.clone()),
        Value::Bool(reason) => Some(reason.to_string()),
        Value::Number(reason) => Some(reason.to_string()),
        _ => None,
    };
    match reason {
        Some(reason) => {
            firing.note(&format!("held for the {reason}"));
            (format!("held at {light} for the {reason}"),)
        }
        None => (format!("held at {light}"),),
    }
}

/// The traffic light: red in `Light`, every other place
/// empty, every transition switched on, no parameters, `Waiting` its port;
/// the light styled, and the four controls.
pub fn build_traffic_light() -> Result<TrafficLight, BuildError> {
    let mut b = NetBuilder::new();
    b.resettable();
    let light = b.place::<Colour>("Light");
    let waiting = b.place::<String>("Waiting");
    let passed = b.place::<String>("Passed");
    let holds = b.place::<String>("Holds");
    // Every place's tokens go over the wire as JSON, and cars come in from
    // outside at `Waiting`.
    b.serializable(light);
    b.serializable(waiting);
    b.serializable(passed);
    b.serializable(holds);
    b.port(waiting);
    b.seed(light, [Colour::Red]);
    // The token as the lamp it lights, and the place filled with it.
    b.styled(light);
    b.place_style(light, PlaceStyle::fill_token());

    let go = b
        .transition(
            "Go",
            (
                ResetArc::new(waiting).named("cars"),
                ReadArc::new(light).named("light"),
            ),
            (passed.named("passed").passing_on("cars"),),
            go,
        )
        .guard(Guard::function(
            "green_and_waiting",
            ("light", "cars"),
            green_and_waiting,
        ))
        .id();
    let change = b
        .transition(
            "Change",
            (TakeArc::new(light).named("light"),),
            (light.named("light"),),
            change,
        )
        .id();
    let hold = b
        .transition(
            "Hold",
            (ReadArc::new(light).named("light"), AskFiring),
            (holds.named("note"),),
            hold,
        )
        .waits_for_launch()
        .id();

    // An inject into `Waiting` given a text box: `make` is handed the net,
    // so the name of an untyped car is read off the marking. A text control
    // is only ever pressed with text.
    let car = Control::inject("car", "+ Car", waiting, move |value, net| {
        let typed = match value {
            Value::Text(typed) => typed,
            _ => String::new(),
        };
        car_name(net, waiting, passed, &typed)
    })
    .with_kind(ControlKind::Text {
        placeholder: Some("name".to_owned()),
    })?;
    // `release` launches `Hold`'s reservation with the reason chosen.
    let release = Control::launch("release", "Release", hold)
        .with_kind(ControlKind::Select {
            options: REASONS.map(str::to_owned).to_vec(),
        })?
        .with_initial(Value::Text("parade".to_owned()))?;
    b.control(car)
        .control(Control::fire("change", "Change", change))
        .control(Control::fire("hold", "Hold", hold))
        .control(release);

    Ok(TrafficLight {
        net: b.build()?,
        light,
        waiting,
        passed,
        holds,
        go,
        change,
        hold,
    })
}
