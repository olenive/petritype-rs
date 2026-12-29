//! Traffic light: a reset arc, which takes every token of a place that may
//! be empty, and a read arc (DESIGN §4.4).
//!
//! The reset-arc half of the arcs-on-empty-places example, built as the
//! conformance net `traffic-light` of the shared protocol (`PROTOCOL.md`
//! §11), which lives in [`net`] so that a runner can carry the same file.
//! Cars wait at a light that cycles red, green and amber, and all go when
//! it turns green. The light is one place, `Light`, and its one token is the
//! colour. Three transitions: `Go` moves the cars, `Change` changes the
//! light, and `Hold`, an officer, holds it.
//!
//! `Go` takes from `Waiting` through a [`ResetArc`]: every car waiting, all
//! consumed in one firing. It reads `Light` through a [`ReadArc`]: the
//! colour is lent where it lies, not taken, and the light keeps its token. A reset
//! arc with no least accepts an empty place, so `Go`'s guard asks for
//! someone waiting as well as for green: without it `Go`, declared first,
//! would fire at every green taking nothing and the light would never
//! change. `Change`, unguarded, takes the light and writes the next colour
//! back, and is enabled whenever the light is there.
//!
//! `Hold` reads `Light` and waits for its launch: a firing chosen for it is
//! reserved, not launched, and holds the light it reads, so `Change`, which
//! takes the light, waits for a free token and the light stays as it is. A
//! launch lets it go, handing it a reason: only then does its transition
//! function run, reading the reason as its firing's launch value, and note
//! the hold in `Holds`, `"held at red for the parade"`, and as its firing's
//! note, `"held for the parade"`.
//!
//! The net also declares, as data a viewer draws without knowing it, how
//! the light looks (its token a [`Colour`](net::Colour) drawn as the lamp
//! it lights, its place filled with that colour) and four controls, `car`
//! (`+ Car`, a text box), `change` (`Change`, a button that fires it), `hold`
//! (`Hold`, a button that fires it, which reserves it) and `release`
//! (`Release`, a select of reasons that launches `Hold`'s reservation with
//! the reason chosen), each giving the net one command when pressed.
//!
//! `main` runs the script of the shared transcript `08_traffic_light.json`
//! (the light changes to green and to amber with nobody waiting, two cars
//! arrive at amber and wait through red, both go in one firing when it
//! turns green, a third arrives at green and goes straight through, the
//! light changes to amber, and then the controls are pressed: `change` turns
//! it red, `car` with nothing typed adds `Car 4`, and with `Taxi` a taxi;
//! `hold` holds the light at red, so that nothing fires, `release` lets it go
//! for the parade, and the light changes to green) and prints `Light`,
//! `Waiting`, `Passed` and `Holds` after each firing, arrival and press,
//! checking what fired and what is enabled as the transcript does, each
//! firing the net's own choice and waited for, then the controls as a legend
//! lists them and the light's colour. The light never stops while nobody
//! holds it: `Change` is enabled whenever the light is there. The tests
//! below hold the table, the net's shape, its controls and its colours, what
//! the reset arc does to the event log, what `Go`'s guard holds back and
//! what it would let through without it, that the light goes round by
//! itself, and what a hold holds back until its release.
//!
//! [`ResetArc`]: petritype::ResetArc
//! [`ReadArc`]: petritype::ReadArc

// A crate root's `mod` looks beside it, so the path is spelled out: the net
// lives in `traffic_light/net.rs`, the file a runner's example can include
// too.
#[path = "traffic_light/net.rs"]
mod net;

use std::error::Error;

use petritype::control::{Action, ControlKind, Node, Pressed, Value};
use petritype::{Launch, Net, Outcome, PlaceRef, TransitionId};

use net::{Colour, TrafficLight, build_traffic_light, colour};

/// One row of the table: what happened, and `Light`, `Waiting`, `Passed`
/// and `Holds` after it.
type Row = (&'static str, [Vec<String>; 4]);

/// The strings in a place, in queue order.
fn strings(net: &Net, place: PlaceRef<String>) -> Vec<String> {
    net.tokens(place.id())
        .filter_map(|(token, _)| net.token::<String>(place.id(), token).cloned())
        .collect()
}

/// The colours in `Light`, in queue order, as their names: one, always.
fn colours(net: &Net, place: PlaceRef<Colour>) -> Vec<String> {
    net.tokens(place.id())
        .filter_map(|(token, _)| net.token::<Colour>(place.id(), token))
        .map(Colour::to_string)
        .collect()
}

/// The four places as they stand.
fn row(after: &'static str, light: &TrafficLight) -> Row {
    (
        after,
        [
            colours(&light.net, light.light),
            strings(&light.net, light.waiting),
            strings(&light.net, light.passed),
            strings(&light.net, light.holds),
        ],
    )
}

/// Transitions' names, in the order given.
fn names<'a>(net: &'a Net, transitions: &[TransitionId]) -> Vec<&'a str> {
    transitions
        .iter()
        .filter_map(|id| {
            net.transitions()
                .find(|(transition, _)| transition == id)
                .map(|(_, info)| info.name)
        })
        .collect()
}

/// Checks that what is enabled now is `expected`, in declaration order.
fn enabled(light: &TrafficLight, expected: &[TransitionId]) -> Result<(), Box<dyn Error>> {
    let now = light.net.enabled();
    if now == expected {
        Ok(())
    } else {
        Err(format!(
            "expected {:?} enabled, got {:?}",
            names(&light.net, expected),
            names(&light.net, &now)
        )
        .into())
    }
}

/// Fires the net's own choice, by the default selector, and waits for it to
/// land: the transition that fired, or `None` when nothing could. A firing
/// that failed is the error.
fn fire_choice(net: &mut Net) -> Result<Option<TransitionId>, Box<dyn Error>> {
    let Some(firing) = net.fire_with(None, Launch::WAIT)? else {
        return Ok(None);
    };
    if let Some(failed) = firing.outcome().and_then(Outcome::failure) {
        return Err(failed.clone().into());
    }
    Ok(Some(firing.transition()))
}

/// Fires the net's own choice, checks that `expected` is what fired, and
/// that `then` is enabled after it.
fn fire_next(
    light: &mut TrafficLight,
    expected: TransitionId,
    then: &[TransitionId],
) -> Result<(), Box<dyn Error>> {
    match fire_choice(&mut light.net)? {
        Some(fired) if fired == expected => enabled(light, then),
        other => Err(format!("expected {expected:?} to fire, got {other:?}").into()),
    }
}

/// Puts cars into `Waiting`, as the wire's `inject` does, and checks that
/// `then` is enabled after it.
fn arrive(
    light: &mut TrafficLight,
    cars: &[&str],
    then: &[TransitionId],
) -> Result<(), Box<dyn Error>> {
    light
        .net
        .extend(light.waiting, cars.iter().map(|&car| car.to_owned()));
    enabled(light, then)
}

/// The transcript's script on a fresh light, one row per firing, per
/// arrival and per press. `Hold` is enabled whenever the light is free.
fn script(light: &mut TrafficLight) -> Result<Vec<Row>, Box<dyn Error>> {
    let (go, change, hold) = (light.go, light.change, light.hold);
    let mut rows = Vec::new();

    // Green with nobody waiting: `Go` is held by its guard, and the light
    // changes on.
    fire_next(light, change, &[change, hold])?;
    rows.push(row("Change", light));
    fire_next(light, change, &[change, hold])?;
    rows.push(row("Change", light));

    // At amber and at red the cars wait: `Go` is held by its guard.
    arrive(light, &["Car 1", "Car 2"], &[change, hold])?;
    rows.push(row("Car 1 and Car 2 arrive", light));
    fire_next(light, change, &[change, hold])?;
    rows.push(row("Change", light));

    // Green with cars waiting: `Go`, `Change` and `Hold` are enabled, and
    // `Go`, the first declared, fires, taking both.
    fire_next(light, change, &[go, change, hold])?;
    rows.push(row("Change", light));
    fire_next(light, go, &[change, hold])?;
    rows.push(row("Go (two waiting)", light));

    arrive(light, &["Car 3"], &[go, change, hold])?;
    rows.push(row("Car 3 arrives", light));
    fire_next(light, go, &[change, hold])?;
    rows.push(row("Go (one waiting)", light));
    fire_next(light, change, &[change, hold])?;
    rows.push(row("Change", light));

    // The net's own controls, as a viewer presses them: `change` fires
    // `Change`, and `car` adds a car, named `Car N` when nothing is typed.
    press(light, "change", Value::None, &[change, hold])?;
    rows.push(row("press change", light));
    press(light, "car", Value::Text(String::new()), &[change, hold])?;
    rows.push(row("press car \"\"", light));
    press(
        light,
        "car",
        Value::Text("Taxi".to_owned()),
        &[change, hold],
    )?;
    rows.push(row("press car \"Taxi\"", light));

    // An officer holds the light: `hold` fires `Hold`, which reserves it.
    // Its reservation reads the light and holds it, so `Change`, enabled,
    // waits for a free token, and the net's own choice fires nothing.
    press(light, "hold", Value::None, &[change])?;
    rows.push(row("press hold", light));
    if let Some(fired) = fire_choice(&mut light.net)? {
        return Err(
            format!("expected nothing to fire while the light is held, got {fired:?}").into(),
        );
    }
    // `release` launches the reservation with the reason chosen: `Hold`'s
    // transition function notes the hold, and the light is free to change.
    press(
        light,
        "release",
        Value::Text("parade".to_owned()),
        &[change, hold],
    )?;
    rows.push(row("press release \"parade\"", light));
    fire_next(light, change, &[go, change, hold])?;
    rows.push(row("Change", light));
    Ok(rows)
}

/// Presses a control of the net with `value`, checks that it applied
/// something, reserved a firing or launched one, waits for a firing
/// launched to land, and checks that `then` is enabled after it.
fn press(
    light: &mut TrafficLight,
    control: &str,
    value: Value,
    then: &[TransitionId],
) -> Result<(), Box<dyn Error>> {
    match light.net.press(control, value)? {
        Pressed::Applied => {}
        // A fire control returns at launch, as `fire` does, and a launch
        // control as `launch` does; a firing reserved is not waited for.
        Pressed::Fired(firing) | Pressed::Launched(firing) => {
            for waited in light.net.wait(&[firing])? {
                if let Some(outcome) = waited.into_outcome() {
                    outcome.into_result()?;
                }
            }
        }
        other => return Err(format!("expected {control} to apply, got {other:?}").into()),
    }
    enabled(light, then)
}

/// A node by name, as a legend would show it.
fn node_name(net: &Net, node: Option<Node>) -> String {
    match node {
        Some(Node::Place(place)) => net
            .places()
            .find(|(id, _)| *id == place)
            .map_or_else(String::new, |(_, info)| info.name.to_owned()),
        Some(Node::Transition(transition)) => names(net, &[transition]).concat(),
        None => String::new(),
    }
}

/// A list as the table writes it: `[Car 1, Car 2]`.
fn list(items: &[String]) -> String {
    format!("[{}]", items.join(", "))
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut light = build_traffic_light()?;
    // Left to right, like the road: the cars flowing from `Waiting` to
    // `Passed`, the light's loop beside them.
    let road = petritype_dot::Style {
        rankdir: petritype_dot::RankDir::LR,
        ..petritype_dot::Style::default()
    };
    println!("{}", petritype_dot::dot_with(&light.net, &road));

    println!("| After | Light | Waiting | Passed | Holds |");
    println!("|---|---|---|---|---|");
    for (after, [colour, waiting, passed, holds]) in script(&mut light)? {
        println!(
            "| {after} | {} | {} | {} | {} |",
            list(&colour),
            list(&waiting),
            list(&passed),
            list(&holds)
        );
    }
    let net = &light.net;
    println!("\nControls, as a viewer's legend lists them:");
    for control in net.controls() {
        let hint = match control.kind() {
            ControlKind::Text {
                placeholder: Some(hint),
            } => format!(", hint {hint:?}"),
            ControlKind::Select { options } => format!(" of {}", options.join(", ")),
            _ => String::new(),
        };
        let at = match control.initial() {
            Some(Value::Text(initial)) => format!(" at {initial}"),
            _ => String::new(),
        };
        let widget = match control.kind().name() {
            "text" => "text box",
            other => other,
        };
        let action = match control.action() {
            Some(Action::Inject) => "inject into",
            Some(action) => action.name(),
            None => "act on",
        };
        println!(
            "- {} ({}): a {widget}{hint}{at}, to {action} {}",
            control.name(),
            control.label(),
            node_name(net, control.node()),
        );
    }
    if let Err(refused) = light.net.press("car", Value::Number(7.0)) {
        println!("A number for car is refused: {refused}");
    }
    let net = &light.net;
    let lamp = colour(net, light.light).expect("the light holds its colour");
    let (token, _) = net.tokens(light.light.id()).next().expect("one token");
    let hex = net
        .style(light.light.id(), token)
        .and_then(|style| style.fill)
        .map_or_else(|| "nothing".to_owned(), |rgb| rgb.to_string());
    let filled = net
        .places()
        .any(|(place, info)| place == light.light.id() && info.style.is_some());
    println!(
        "The light is {lamp}, drawn {hex}{}.",
        if filled {
            ", and `Light` is filled with it"
        } else {
            ""
        }
    );
    println!(
        "Never quiescent while nobody holds the light: enabled now {:?}",
        names(net, &net.enabled())
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use net::{car_name, next_colour};
    use petritype::serde_json::{self, json};
    use petritype::style::{PlaceStyle, Rgb, TokenStyle};
    use petritype::{
        ArcKind, BuildError, CommandError, Counts, Event, InputToken, JsonCommand, NetBuilder,
        NetError, PlaceId, PressError, ReadArc, ResetArc, TakeArc, TokenId,
    };
    use petritype::{Count, Does};

    /// A token a firing took by its input arc `arc`.
    fn take(arc: usize, place: PlaceId, id: TokenId) -> InputToken {
        InputToken {
            arc,
            place,
            id,
            does: Does::Take,
        }
    }

    /// A token a firing read by its input arc `arc`, where it lies.
    fn read(arc: usize, place: PlaceId, id: TokenId) -> InputToken {
        InputToken {
            arc,
            place,
            id,
            does: Does::Read,
        }
    }

    /// A read arc of one token.
    const READ: ArcKind = ArcKind {
        does: Does::Read,
        count: Count::One,
    };

    /// A reset arc with no least.
    const RESET: ArcKind = ArcKind {
        does: Does::Take,
        count: Count::All {
            at_least: 0,
            at_most: None,
        },
    };

    /// A take arc of one token.
    const TAKE: ArcKind = ArcKind {
        does: Does::Take,
        count: Count::One,
    };

    /// The table: after each firing, each arrival and each press, `Light`,
    /// `Waiting`, `Passed` and `Holds`.
    const TABLE: [(&str, [&[&str]; 4]); 15] = [
        ("Change", [&["green"], &[], &[], &[]]),
        ("Change", [&["amber"], &[], &[], &[]]),
        (
            "Car 1 and Car 2 arrive",
            [&["amber"], &["Car 1", "Car 2"], &[], &[]],
        ),
        ("Change", [&["red"], &["Car 1", "Car 2"], &[], &[]]),
        ("Change", [&["green"], &["Car 1", "Car 2"], &[], &[]]),
        (
            "Go (two waiting)",
            [&["green"], &[], &["Car 1", "Car 2"], &[]],
        ),
        (
            "Car 3 arrives",
            [&["green"], &["Car 3"], &["Car 1", "Car 2"], &[]],
        ),
        (
            "Go (one waiting)",
            [&["green"], &[], &["Car 1", "Car 2", "Car 3"], &[]],
        ),
        (
            "Change",
            [&["amber"], &[], &["Car 1", "Car 2", "Car 3"], &[]],
        ),
        (
            "press change",
            [&["red"], &[], &["Car 1", "Car 2", "Car 3"], &[]],
        ),
        (
            "press car \"\"",
            [&["red"], &["Car 4"], &["Car 1", "Car 2", "Car 3"], &[]],
        ),
        (
            "press car \"Taxi\"",
            [
                &["red"],
                &["Car 4", "Taxi"],
                &["Car 1", "Car 2", "Car 3"],
                &[],
            ],
        ),
        (
            "press hold",
            [
                &["red"],
                &["Car 4", "Taxi"],
                &["Car 1", "Car 2", "Car 3"],
                &[],
            ],
        ),
        (
            "press release \"parade\"",
            [
                &["red"],
                &["Car 4", "Taxi"],
                &["Car 1", "Car 2", "Car 3"],
                &["held at red for the parade"],
            ],
        ),
        (
            "Change",
            [
                &["green"],
                &["Car 4", "Taxi"],
                &["Car 1", "Car 2", "Car 3"],
                &["held at red for the parade"],
            ],
        ),
    ];

    /// The ids of the tokens in `Light`, in queue order: one, always.
    fn lamps(light: &TrafficLight) -> Vec<petritype::TokenId> {
        light
            .net
            .tokens(light.light.id())
            .map(|(id, _)| id)
            .collect()
    }

    /// The light brought round to `colour` by `Change`, fired by name, as
    /// the `change` control fires it: `Light` is no port, so nothing from
    /// outside the net puts a colour there.
    fn set_colour(light: &mut TrafficLight, to: Colour) {
        while colour(&light.net, light.light) != Some(to) {
            let firing = light
                .net
                .fire_with(light.change, Launch::WAIT)
                .expect("Change always fires")
                .expect("a named fire launches or is refused");
            assert!(firing.outcome().is_some_and(Outcome::landed));
        }
    }

    /// The fill the light's token is drawn in, as `#rrggbb`.
    fn drawn(light: &TrafficLight) -> Option<String> {
        let (token, _) = light.net.tokens(light.light.id()).next()?;
        let style = light.net.style(light.light.id(), token)?;
        style.fill.map(|rgb| rgb.to_string())
    }

    #[test]
    fn the_net_is_the_conformance_net_of_protocol_section_11() {
        let light = build_traffic_light().expect("the net builds");
        let net = &light.net;
        let places: Vec<(&str, bool, usize, Option<PlaceStyle>)> = net
            .places()
            .map(|(place, info)| (info.name, info.serializable, net.count(place), info.style))
            .collect();
        assert_eq!(
            places,
            [
                ("Light", true, 1, Some(PlaceStyle::fill_token())),
                ("Waiting", true, 0, None),
                ("Passed", true, 0, None),
                ("Holds", true, 0, None),
            ]
        );
        assert_eq!(colours(net, light.light), ["red"]);
        let ports: Vec<&str> = net
            .places()
            .filter(|(_, info)| info.port)
            .map(|(_, info)| info.name)
            .collect();
        assert_eq!(ports, ["Waiting"], "where cars come in");
        assert!(net.is_encapsulated());

        let transitions: Vec<(&str, &[_], &[_], bool, bool)> = net
            .transitions()
            .map(|(_, info)| {
                (
                    info.name,
                    info.inputs,
                    info.outputs,
                    info.switched_on,
                    info.waits_for_launch,
                )
            })
            .collect();
        assert_eq!(
            transitions,
            [
                (
                    "Go",
                    &[(light.waiting.id(), RESET), (light.light.id(), READ)][..],
                    &[light.passed.id()][..],
                    true,
                    false
                ),
                (
                    "Change",
                    &[(light.light.id(), TAKE)][..],
                    &[light.light.id()][..],
                    true,
                    false
                ),
                (
                    "Hold",
                    &[(light.light.id(), READ)][..],
                    &[light.holds.id()][..],
                    true,
                    true
                ),
            ]
        );
        assert!(
            net.transitions().all(|(_, info)| info.params.is_empty()),
            "no parameters"
        );
        assert_eq!(
            net.enabled(),
            [light.change, light.hold],
            "red, nobody waiting"
        );

        // The input arcs on the core's own serialised arcs, each by its
        // name with what it does and its list, none for one token, and the
        // light's style.
        let topology = serde_json::to_value(net.topology()).unwrap();
        let inputs: Vec<_> = topology["arcs"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|arc| arc["arc"] == "input")
            .map(|arc| {
                (
                    arc["name"].clone(),
                    arc["does"].clone(),
                    arc["list_of"].clone(),
                )
            })
            .collect();
        assert_eq!(
            inputs,
            [
                (json!("cars"), json!("take"), json!("all")),
                (json!("light"), json!("read"), json!(null)),
                (json!("light"), json!("take"), json!(null)),
                (json!("light"), json!("read"), json!(null))
            ]
        );
        assert_eq!(topology["places"][0]["style"], json!({"fill": "token"}));
        assert!(topology["places"][1].get("style").is_none());
    }

    /// The four controls, in order: `car`, a text box on `Waiting` that
    /// injects, hinted `name`; `change`, a button that fires `Change`;
    /// `hold`, a button that fires `Hold`; and `release`, a select of the
    /// reasons at `parade`, that launches `Hold`.
    #[test]
    fn the_net_declares_its_four_controls() {
        let light = build_traffic_light().expect("the net builds");
        let controls: Vec<_> = light
            .net
            .controls()
            .iter()
            .map(|c| (c.name(), c.label(), c.kind().clone(), c.node(), c.action()))
            .collect();
        assert_eq!(
            controls,
            [
                (
                    "car",
                    "+ Car",
                    ControlKind::Text {
                        placeholder: Some("name".to_owned())
                    },
                    Some(Node::Place(light.waiting.id())),
                    Some(Action::Inject),
                ),
                (
                    "change",
                    "Change",
                    ControlKind::Button,
                    Some(Node::Transition(light.change)),
                    Some(Action::Fire),
                ),
                (
                    "hold",
                    "Hold",
                    ControlKind::Button,
                    Some(Node::Transition(light.hold)),
                    Some(Action::Fire),
                ),
                (
                    "release",
                    "Release",
                    ControlKind::Select {
                        options: vec![
                            "ambulance".to_owned(),
                            "parade".to_owned(),
                            "roadworks".to_owned()
                        ]
                    },
                    Some(Node::Transition(light.hold)),
                    Some(Action::Launch),
                ),
            ]
        );
        let initial: Vec<_> = light.net.controls().iter().map(|c| c.initial()).collect();
        assert_eq!(
            initial,
            [None, None, None, Some(&Value::Text("parade".to_owned()))]
        );
    }

    /// The light's token is drawn as the lamp it lights, whatever the
    /// colour, and follows it round.
    #[test]
    fn the_light_is_drawn_in_its_lamp_s_colour() {
        assert_eq!(
            [Colour::Red, Colour::Green, Colour::Amber].map(|c| c.style().fill),
            [
                Some(Rgb(0xff, 0x63, 0x47)),
                Some(Rgb(0x32, 0xcd, 0x32)),
                Some(Rgb(0xff, 0xa5, 0x00)),
            ]
        );
        let mut light = build_traffic_light().expect("the net builds");
        let mut seen = vec![drawn(&light)];
        for _ in 0..3 {
            fire_choice(&mut light.net).unwrap();
            seen.push(drawn(&light));
        }
        assert_eq!(
            seen,
            ["#ff6347", "#32cd32", "#ffa500", "#ff6347"].map(|hex| Some(hex.to_owned()))
        );
        let (car, _) = {
            light.net.put(light.waiting, "Car 1".to_owned());
            light.net.tokens(light.waiting.id()).next().unwrap()
        };
        assert_eq!(
            light.net.style(light.waiting.id(), car),
            None,
            "cars have no style"
        );
    }

    /// A colour's JSON is the plain lower-case string. It comes in through a
    /// port of colours, since `Light` is the light's own place and no port: a
    /// write there from outside is refused, and only `Change` changes the
    /// light. It is read out of `Light` as out of any place.
    #[test]
    fn a_colour_is_its_name_in_json() {
        for (colour, name) in [
            (Colour::Red, "red"),
            (Colour::Green, "green"),
            (Colour::Amber, "amber"),
        ] {
            assert_eq!(serde_json::to_value(colour).unwrap(), json!(name));
            assert_eq!(
                serde_json::from_value::<Colour>(json!(name)).unwrap(),
                colour
            );
            assert_eq!(colour.to_string(), name);
            assert_eq!(
                format!("{colour:?}"),
                format!("{name:?}"),
                "the label as a string's"
            );
        }
        assert!(serde_json::from_value::<Colour>(json!("blue")).is_err());

        // Spare lamps, brought in from outside at their port.
        let mut b = NetBuilder::new();
        let spares = b.place::<Colour>("Spares");
        b.serializable(spares);
        b.port(spares);
        let mut lamps = b.build().expect("the net builds");
        lamps
            .apply_json(JsonCommand::Extend {
                place: "Spares".to_owned(),
                tokens: vec![json!("green")],
            })
            .expect("a port takes a colour by name");
        assert_eq!(colour(&lamps, spares), Some(Colour::Green));
        let (token, _) = lamps.tokens(spares.id()).next().unwrap();
        assert_eq!(lamps.json(spares.id(), token), Some(Ok(json!("green"))));

        let mut light = build_traffic_light().expect("the net builds");
        let refused = light.net.apply_json(JsonCommand::SetTokens {
            place: "Light".to_owned(),
            tokens: vec![json!("green")],
        });
        assert!(
            matches!(
                refused,
                Err(CommandError::Net(NetError::EncapsulatedNet { .. }))
            ),
            "{refused:?}"
        );
        assert_eq!(colour(&light.net, light.light), Some(Colour::Red));
        let (token, _) = light.net.tokens(light.light.id()).next().unwrap();
        assert_eq!(
            light.net.json(light.light.id(), token),
            Some(Ok(json!("red")))
        );
    }

    #[test]
    fn the_script_gives_the_table() {
        let mut light = build_traffic_light().expect("the net builds");
        let rows = script(&mut light).expect("every firing is what it should be");
        assert_eq!(rows.len(), TABLE.len());
        for ((after, columns), (expected_after, expected)) in rows.iter().zip(TABLE) {
            assert_eq!(*after, expected_after);
            assert_eq!(*columns, expected, "after {after}");
        }
        assert_eq!(
            light.net.counts(),
            Counts {
                reserved: 10,
                launched: 10,
                landed: 10,
                failed: 0
            },
            "eight firings and the presses of change and release, hold's reserving"
        );
        assert_eq!(colour(&light.net, light.light), Some(Colour::Green));
        assert_eq!(
            light.net.enabled(),
            [light.go, light.change, light.hold],
            "never quiescent while nobody holds the light"
        );
    }

    /// `+ Car` names an untyped car one more than the cars there are,
    /// waiting and passed, and a typed one as typed; each press is an
    /// ordinary `Added` in `Waiting`.
    #[test]
    fn car_names_a_car_from_the_marking_or_as_typed() {
        let mut light = build_traffic_light().expect("the net builds");
        light.net.record_events(true);
        assert_eq!(
            car_name(&light.net, light.waiting, light.passed, ""),
            "Car 1"
        );
        for typed in ["", "", "Taxi"] {
            assert!(matches!(
                light.net.press("car", Value::Text(typed.to_owned())),
                Ok(Pressed::Applied)
            ));
        }
        assert_eq!(
            strings(&light.net, light.waiting),
            ["Car 1", "Car 2", "Taxi"]
        );
        let events: Vec<Event> = light.net.drain_events().collect();
        assert_eq!(events.len(), 3);
        assert!(
            events.iter().all(
                |event| matches!(event, Event::Added { place, .. } if *place == light.waiting.id())
            ),
            "{events:?}"
        );

        // Passed counts too: the three went at green and Bus waits, so the
        // next is Car 5.
        set_colour(&mut light, Colour::Green);
        assert_eq!(fire_choice(&mut light.net).unwrap(), Some(light.go));
        light
            .net
            .press("car", Value::Text("Bus".to_owned()))
            .unwrap();
        light.net.press("car", Value::Text(String::new())).unwrap();
        assert_eq!(strings(&light.net, light.waiting), ["Bus", "Car 5"]);
    }

    /// `change` fires `Change`, an ordinary firing: the press returns at
    /// launch with it, the light taken and nothing landed yet, and a wait
    /// lands it. `car` takes text and nothing else, and the net stays as it
    /// was when it is refused.
    #[test]
    fn change_fires_change_and_car_takes_only_text() {
        let mut light = build_traffic_light().expect("the net builds");
        light.net.record_events(true);
        light.net.drain_events().for_each(drop);
        let Ok(Pressed::Fired(firing)) = light.net.press("change", Value::None) else {
            panic!("a fire control launches its transition");
        };
        assert_eq!(firing.transition(), light.change);
        assert_eq!(light.net.in_flight(), [light.change]);
        assert_eq!(light.net.count(light.light.id()), 0, "the light is taken");
        assert!(firing.outcome().is_none(), "nothing lands until a call");
        let launched: Vec<Event> = light.net.drain_events().collect();
        assert!(
            matches!(&launched[..], [Event::Launched { firing: a, transition: t, .. }]
                if *a == firing.id() && *t == light.change),
            "{launched:?}"
        );

        // A clone is the same firing, and sees it end.
        let kept = firing.clone();
        let outcomes = light.net.wait(&[firing]).expect("a firing of this net");
        assert!(
            outcomes.iter().all(petritype::Waited::landed),
            "{outcomes:?}"
        );
        assert!(kept.outcome().is_some_and(Outcome::landed));
        assert_eq!(colour(&light.net, light.light), Some(Colour::Green));
        let landed: Vec<Event> = light.net.drain_events().collect();
        assert!(
            matches!(&landed[..], [Event::Landed { firing: b, transition: u, .. }]
                if *b == kept.id() && *u == light.change),
            "{landed:?}"
        );

        for value in [Value::Number(7.0), Value::None, Value::Bool(true)] {
            assert!(
                matches!(
                    light.net.press("car", value.clone()),
                    Err(PressError::WrongKind { .. })
                ),
                "{value:?}"
            );
        }
        assert!(matches!(
            light.net.press("change", Value::Bool(true)),
            Err(PressError::WrongKind { .. })
        ));
        assert!(matches!(
            light.net.press("nope", Value::None),
            Err(PressError::UnknownControl { .. })
        ));
        assert_eq!(light.net.drain_events().count(), 0, "nothing happened");
    }

    /// At green with cars waiting both transitions are enabled, and `Go`,
    /// the first declared, fires: its `Launched` lists the cars taken,
    /// oldest first, and the light read, and they come out in `Passed` in
    /// that order, one token each, in one firing.
    #[test]
    fn at_green_with_cars_waiting_both_are_enabled_and_go_fires() {
        let mut light = build_traffic_light().expect("the net builds");
        light.net.record_events(true);
        assert_eq!(fire_choice(&mut light.net).unwrap(), Some(light.change));
        assert_eq!(colour(&light.net, light.light), Some(Colour::Green));
        let cars = light
            .net
            .extend(light.waiting, ["Car 1".to_owned(), "Car 2".to_owned()]);
        let (lamp, _) = light.net.tokens(light.light.id()).next().unwrap();
        assert_eq!(light.net.enabled(), [light.go, light.change, light.hold]);
        light.net.drain_events().for_each(drop);

        assert_eq!(fire_choice(&mut light.net).unwrap(), Some(light.go));
        let events: Vec<Event> = light.net.drain_events().collect();
        let expected = [
            take(0, light.waiting.id(), cars[0]),
            take(0, light.waiting.id(), cars[1]),
            read(1, light.light.id(), lamp),
        ];
        assert!(
            matches!(&events[..], [
                Event::Launched { transition, tokens: Some(tokens), .. },
                Event::Landed { transition: landed, produced, .. },
            ] if *transition == light.go
                && *landed == light.go
                && tokens == &expected
                && produced.len() == 2
                && produced.iter().all(|token| token.arc == 0 && token.place == light.passed.id())),
            "the cars taken, oldest first, and the light only read: {events:?}"
        );
        assert_eq!(light.net.count(light.waiting.id()), 0, "everyone went");
        assert_eq!(strings(&light.net, light.passed), ["Car 1", "Car 2"]);
        assert_eq!(light.net.enabled(), [light.change, light.hold]);
    }

    /// A car waiting is not enough for `Go`: the light must be green. And
    /// green is not enough: someone must be waiting. `Light` always holds
    /// the colour, so the read is satisfied at every colour, and the reset
    /// arc on an empty place too; the guard is what holds `Go` back, and
    /// `Change` is the first declared of what is left to fire.
    #[test]
    fn go_is_held_at_red_and_amber_and_with_nobody_waiting() {
        for colour in [Colour::Red, Colour::Amber] {
            let mut light = build_traffic_light().expect("the net builds");
            set_colour(&mut light, colour);
            light.net.put(light.waiting, "Car 1".to_owned());
            assert_eq!(light.net.count(light.light.id()), 1, "a light to read");
            assert!(
                !light.net.transition_status(light.go).unwrap().enabled,
                "a car waiting at {colour}"
            );
            assert_eq!(
                light.net.enabled(),
                [light.change, light.hold],
                "at {colour}"
            );
            assert_eq!(fire_choice(&mut light.net).unwrap(), Some(light.change));
            assert_eq!(strings(&light.net, light.waiting), ["Car 1"], "it waits");
        }

        let mut light = build_traffic_light().expect("the net builds");
        set_colour(&mut light, Colour::Green);
        assert!(
            !light.net.transition_status(light.go).unwrap().enabled,
            "green, nobody waiting"
        );
        assert_eq!(light.net.enabled(), [light.change, light.hold]);
        assert_eq!(fire_choice(&mut light.net).unwrap(), Some(light.change));
        assert_eq!(colour(&light.net, light.light), Some(Colour::Amber));
    }

    /// What `Go`'s guard prevents. Without it `Go` is enabled at green with
    /// nobody waiting, ahead of `Change`, and fires taking nothing, the
    /// reset arc's zero case: no token taken, none produced, the light
    /// read and left as it was. Left to the net's own choice, it fires
    /// again and again, and the light sticks on green.
    /// `assert_no_source_transitions` names it: its only consuming arc is
    /// the reset arc, which may take nothing.
    #[test]
    fn without_its_guard_go_fires_at_green_with_nobody_waiting_and_takes_nothing() {
        let declare = |b: &mut NetBuilder| {
            let light = b.place::<Colour>("Light");
            let waiting = b.place::<String>("Waiting");
            let passed = b.place::<String>("Passed");
            b.seed(light, [Colour::Green]);
            let go = b
                .transition(
                    "Go",
                    (
                        ResetArc::new(waiting).named("cars"),
                        ReadArc::new(light).named("light"),
                    ),
                    (passed.named("passed").passing_on("cars"),),
                    net::go,
                )
                .id();
            let change = b
                .transition(
                    "Change",
                    (TakeArc::new(light).named("light"),),
                    (light.named("light"),),
                    net::change,
                )
                .id();
            (light, waiting, passed, go, change)
        };

        let mut b = NetBuilder::new();
        let (light, waiting, passed, go, change) = declare(&mut b);
        let mut net = b.build().expect("the unguarded light builds");
        net.record_events(true);
        let lamp: Vec<_> = net.tokens(light.id()).map(|(id, _)| id).collect();
        assert_eq!(net.count(waiting.id()), 0, "nobody waiting");
        assert_eq!(net.enabled(), [go, change], "and still enabled");
        net.drain_events().for_each(drop);

        assert_eq!(fire_choice(&mut net).unwrap(), Some(go));
        let events: Vec<Event> = net.drain_events().collect();
        assert!(
            matches!(&events[..], [
                Event::Launched { transition, tokens: Some(tokens), .. },
                Event::Landed { transition: landed, produced, .. },
            ] if *transition == go
                && *landed == go
                && tokens == &[read(1, light.id(), lamp[0])]
                && produced.is_empty()),
            "took nothing, read the light, gave nothing: {events:?}"
        );
        assert_eq!(net.count(passed.id()), 0);
        for _ in 0..5 {
            assert_eq!(
                fire_choice(&mut net).unwrap(),
                Some(go),
                "the light sticks on green"
            );
        }
        let still: Vec<_> = net.tokens(light.id()).map(|(id, _)| id).collect();
        assert_eq!(still, lamp, "read, never taken");

        let mut b = NetBuilder::new();
        b.assert_no_source_transitions();
        declare(&mut b);
        let error = b.build().unwrap_err();
        assert!(
            matches!(error, BuildError::SourceTransition { ref transition, .. } if transition == "Go"),
            "{error:?}"
        );
    }

    /// `Go` reads the light and does not take it: the light's token keeps
    /// its id through every `Go`, and only `Change` replaces it.
    #[test]
    fn go_leaves_the_lights_token_unchanged() {
        let mut light = build_traffic_light().expect("the net builds");
        assert_eq!(fire_choice(&mut light.net).unwrap(), Some(light.change));
        let lamp = lamps(&light);
        assert_eq!(lamp.len(), 1);

        for cars in [&["Car 1", "Car 2"][..], &["Car 3"][..]] {
            light
                .net
                .extend(light.waiting, cars.iter().map(|&car| car.to_owned()));
            assert_eq!(fire_choice(&mut light.net).unwrap(), Some(light.go));
            assert_eq!(lamps(&light), lamp, "read, not taken");
            assert_eq!(colour(&light.net, light.light), Some(Colour::Green));
        }

        // `Go` is in flight from its launch until a call lands it, its
        // firing holding a share of the light, which stays in its place
        // meanwhile.
        light.net.extend(light.waiting, ["Car 4".to_owned()]);
        let go = light
            .net
            .fire(light.go)
            .unwrap()
            .expect("a named fire launches or is refused");
        assert_eq!(light.net.in_flight(), [light.go]);
        assert_eq!(
            lamps(&light),
            lamp,
            "read, and in its place while Go is in flight"
        );
        let outcomes = light.net.wait(&[go]).unwrap();
        assert!(
            outcomes.iter().all(petritype::Waited::landed),
            "{outcomes:?}"
        );
        assert_eq!(lamps(&light), lamp);

        assert_eq!(fire_choice(&mut light.net).unwrap(), Some(light.change));
        assert_ne!(lamps(&light), lamp, "Change takes it and writes a new one");
    }

    /// `hold` reserves `Hold`, whose reservation reads the light and holds
    /// it: `Change`, which would take it, is refused, and the light stays.
    /// `release` launches the reservation with the reason chosen, which
    /// `Hold`'s transition function notes, in `Holds` and as its firing's
    /// note; a launch with no value, or one that is no text, notes the hold
    /// alone, with no firing's note, and a release with nothing reserved is refused.
    #[test]
    fn a_hold_keeps_the_light_until_its_release_launches_it() {
        let mut light = build_traffic_light().expect("the net builds");
        let Ok(Pressed::Fired(held)) = light.net.press("hold", Value::None) else {
            panic!("hold fires Hold");
        };
        assert!(held.is_reserved() && held.transition() == light.hold);
        assert!(matches!(
            light.net.fire(light.change),
            Err(NetError::TokensBeingRead { .. })
        ));
        assert_eq!(
            fire_choice(&mut light.net).unwrap(),
            None,
            "the light is held"
        );
        assert_eq!(colour(&light.net, light.light), Some(Colour::Red));

        let Ok(Pressed::Launched(released)) = light
            .net
            .press("release", Value::Text("ambulance".to_owned()))
        else {
            panic!("release launches Hold");
        };
        assert_eq!(released.id(), held.id(), "the reservation, launched");
        let waited = light.net.wait(&[released]).unwrap();
        assert!(
            matches!(waited[0].outcome(), Some(Outcome::Landed { note: Some(note), .. })
                if note == "held for the ambulance"),
            "the firing's note: {waited:?}"
        );
        assert_eq!(
            strings(&light.net, light.holds),
            ["held at red for the ambulance"]
        );
        assert!(matches!(
            light.net.press("release", Value::Text("parade".to_owned())),
            Err(PressError::Launch(_))
        ));

        // Only a text is a reason.
        for value in [Value::None, Value::Number(7.0), Value::Bool(true)] {
            light.net.fire(light.hold).unwrap().expect("named");
            let firing = light
                .net
                .launch_with(light.hold, value, Launch::WAIT)
                .unwrap();
            assert!(
                matches!(firing.outcome(), Some(Outcome::Landed { note: None, .. })),
                "no reason, no note"
            );
        }
        assert_eq!(
            strings(&light.net, light.holds),
            [
                "held at red for the ambulance",
                "held at red",
                "held at red",
                "held at red"
            ]
        );
        assert_eq!(fire_choice(&mut light.net).unwrap(), Some(light.change));
    }

    /// Left to itself the light goes round for ever, green, amber, red, by
    /// `Change` alone, and `Light` holds exactly one token after every
    /// firing.
    #[test]
    fn the_light_goes_round_by_itself() {
        let mut light = build_traffic_light().expect("the net builds");
        let round = [Colour::Green, Colour::Amber, Colour::Red];
        for after in round.iter().cycle().take(30) {
            assert_eq!(fire_choice(&mut light.net).unwrap(), Some(light.change));
            assert_eq!(light.net.count(light.light.id()), 1);
            assert_eq!(colour(&light.net, light.light), Some(*after));
        }
        assert_eq!(light.net.counts().landed, 30);
        assert_eq!(
            [Colour::Red, Colour::Green, Colour::Amber].map(next_colour),
            round
        );
    }

    /// The wire's `inject` is a JSON `extend` of one string into a place,
    /// here `Waiting`, the net's port; the script driven that way ends as
    /// the table does before the presses.
    #[test]
    fn the_script_through_json_commands() {
        let mut light = build_traffic_light().expect("the net builds");
        let inject = |light: &mut TrafficLight, token: &str| {
            light
                .net
                .apply_json(JsonCommand::Extend {
                    place: "Waiting".to_owned(),
                    tokens: vec![json!(token)],
                })
                .expect("Waiting is a serializable port");
        };
        fire_choice(&mut light.net).unwrap();
        fire_choice(&mut light.net).unwrap();
        inject(&mut light, "Car 1");
        inject(&mut light, "Car 2");
        assert_eq!(light.net.enabled(), [light.change, light.hold]);
        fire_choice(&mut light.net).unwrap();
        fire_choice(&mut light.net).unwrap();
        assert_eq!(light.net.enabled(), [light.go, light.change, light.hold]);
        fire_choice(&mut light.net).unwrap();
        inject(&mut light, "Car 3");
        fire_choice(&mut light.net).unwrap();
        fire_choice(&mut light.net).unwrap();
        let (after, columns) = row("end", &light);
        assert_eq!(after, "end");
        assert_eq!(columns, TABLE[8].1);
    }
}
