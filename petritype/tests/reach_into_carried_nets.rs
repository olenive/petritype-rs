//! A transition function's reach into a net its token carries: an input arc
//! names every place of the carried nets its function changes, each entry
//! with what the function puts there in an output arc's words; the build
//! refuses what no firing can keep to; a function's changes are checked as
//! they are made and as the firing lands; a firing reserves room in the
//! nets it takes for the most an entry puts at a place with a capacity, and
//! a token whose net has not the room is passed over; and a net that
//! arrives where an arc would reach a place with a capacity with no most is
//! refused, by every path.

use std::sync::{Arc, Mutex};

use petritype::control::Value;
use petritype::{
    ArcInfo, AtMost, BuildError, Command, CommandError, EncapsulatedRefusal, Event, FailureKind,
    Filter, Firing, FiringFailed, Launch, LeftBehind, Lent, Limit, Nested, Net, NetBuilder,
    NetError, NotEnabledReason, Outcome, OutputCount, OutputFault, OutputRefused, PassOn, PathStep,
    PlaceId, PlaceRef, Reach, ReachRefused, ReadArc, Removal, ResetArc, TakeArc, TokenId,
    TransitionId,
};

/// A bus: `Seats` and `Notes`, both ports, and `Spare`, which is not;
/// `Seats` with `capacity` where given and `seated` riders in it.
fn bus(capacity: Option<u32>, seated: usize, exposed: bool) -> Net {
    let mut b = NetBuilder::new();
    let seats = b.place::<String>("Seats");
    let notes = b.place::<String>("Notes");
    b.place::<String>("Spare");
    b.port(seats);
    b.port(notes);
    if let Some(capacity) = capacity {
        b.capacity(seats, capacity);
    }
    if exposed {
        b.exposed();
    }
    b.seed(seats, (0..seated).map(|at| format!("seated {at}")));
    b.build().unwrap()
}

/// The riders in `place` of the net `net`.
fn strings(net: &Net, place: &str) -> Vec<String> {
    let place = net.place_named(place).expect("a place of the bus");
    net.tokens(place)
        .map(|(_, value)| value.downcast_ref::<String>().unwrap().clone())
        .collect()
}

/// The tokens of `place`, oldest first.
fn tokens(net: &Net, place: PlaceId) -> Vec<TokenId> {
    net.tokens(place).map(|(token, _)| token).collect()
}

/// The net of the token `token` in `place`.
fn inner(net: &Net, place: PlaceId, token: TokenId) -> &Net {
    net.nested(place, token).expect("a nested place")[0].1
}

fn failure(firing: &Firing) -> &FiringFailed {
    match firing.outcome() {
        Some(Outcome::Failed(failed)) => failed,
        other => panic!("failed, not {other:?}"),
    }
}

fn landed(firing: &Firing) {
    assert!(
        matches!(firing.outcome(), Some(Outcome::Landed { .. })),
        "{:?}",
        firing.outcome()
    );
}

/// The library's error a failed firing carries.
fn net_error(failed: &FiringFailed) -> &NetError {
    failed
        .error
        .downcast_ref::<NetError>()
        .unwrap_or_else(|| panic!("a library error, not {}", failed.error))
}

fn reach_refused(failed: &FiringFailed) -> &ReachRefused {
    failed
        .error
        .downcast_ref::<ReachRefused>()
        .unwrap_or_else(|| panic!("a reach refused, not {}", failed.error))
}

/// A stop: riders in `Queue`, buses in `Stop`, and `Board`, which takes a
/// rider and a bus that `reach` reaches into, runs `function`, and passes
/// the bus on to `Gone`.
struct Stop {
    net: Net,
    queue: PlaceRef<String>,
    stop: PlaceRef<Net>,
    gone: PlaceRef<Net>,
    board: TransitionId,
}

type Function = fn(Lent<String>, Lent<Net>) -> Result<(PassOn<Net>,), NetError>;

fn stop(reach: Vec<Reach>, buses: Vec<Net>, riders: &[&str], function: Function) -> Stop {
    let mut b = NetBuilder::new();
    let queue = b.place::<String>("Queue");
    let stop = b.place_nested::<Net>("Stop");
    let gone = b.place_nested::<Net>("Gone");
    b.exposed();
    b.seed(queue, riders.iter().map(|rider| (*rider).to_owned()));
    b.seed(stop, buses);
    let board = b
        .transition(
            "Board",
            (
                TakeArc::new(queue).named("rider"),
                TakeArc::new(stop).reaching(reach).named("bus"),
            ),
            (gone.named("bus").passing_on("bus"),),
            function,
        )
        .id();
    Stop {
        net: b.build().unwrap(),
        queue,
        stop,
        gone,
        board,
    }
}

/// The rider steps into `Seats`.
fn seat(rider: Lent<String>, bus: Lent<Net>) -> Result<(PassOn<Net>,), NetError> {
    let seats = bus.place_ref::<String>("Seats").expect("seats");
    bus.net().put_lent(seats, rider)?;
    Ok((bus.pass_on(),))
}

fn fire(stop: &mut Stop) -> Firing {
    stop.net
        .fire_with(stop.board, Launch::WAIT)
        .unwrap()
        .expect("named")
}

// ----- A: what a reach declares ----------------------------------------------------

/// An entry is a name, or a name with what the transition function puts there in an output
/// arc's words, read as an output arc's count is read, on every reader of
/// the net's wiring.
#[test]
fn a_reach_declares_what_its_transition_function_puts_in_an_output_arc_s_words() {
    let net = stop(
        vec![
            Reach::new("Seats").passing_on("rider"),
            "Notes".into(),
            Reach::new("Spare").at_most(4),
            Reach::new("Log").at_least(1),
            Reach::new("Bins").count(2),
        ],
        vec![],
        &[],
        seat,
    )
    .net;
    let (_, board) = net.transitions().next().unwrap();
    let declared = &board.reaches[1];
    assert!(board.reaches[0].is_empty());
    let read: Vec<(&str, Option<OutputCount>, Option<&str>)> = declared
        .iter()
        .map(|reach| {
            (
                reach.place.as_str(),
                reach.count.clone(),
                reach.passes_on.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        read,
        [
            (
                "Seats",
                Some(OutputCount::AsManyAs("rider".into())),
                Some("rider")
            ),
            ("Notes", None, None),
            (
                "Spare",
                Some(OutputCount::Range {
                    at_least: 0,
                    at_most: AtMost::Number(4)
                }),
                None
            ),
            (
                "Log",
                Some(OutputCount::Range {
                    at_least: 1,
                    at_most: AtMost::Any
                }),
                None
            ),
            ("Bins", Some(OutputCount::Exactly(2)), None),
        ]
    );
    let allows: Vec<(u32, Option<u32>)> = declared.iter().map(|reach| reach.allows(1)).collect();
    assert_eq!(
        allows,
        [
            (1, Some(1)),
            (0, None),
            (0, Some(4)),
            (1, None),
            (2, Some(2))
        ]
    );
    // The arc's description holds the same.
    let arc = net
        .arcs()
        .find_map(|arc| match arc {
            ArcInfo::Input { name, reaches, .. } if name == "bus" => Some(reaches),
            _ => None,
        })
        .unwrap();
    assert_eq!(&arc, declared);
    assert_eq!(&net.topology().transitions[0].reaches[1], declared);
}

/// With serde, an entry that declares nothing is its name, and one that
/// declares a number its fields by name.
#[cfg(feature = "serde")]
#[test]
fn a_reach_is_written_by_name_alone_where_it_declares_nothing() {
    let written = serde_json::to_value([
        Reach::from("Notes"),
        Reach::new("Spare").at_most(4),
        Reach::new("Seats").passing_on("rider"),
    ])
    .unwrap();
    assert_eq!(
        written,
        serde_json::json!([
            "Notes",
            {"place": "Spare", "count": {"at_least": 0, "at_most": 4}},
            {"place": "Seats", "count": {"as_many_as": "rider"}, "passes_on": "rider"},
        ])
    );
}

// ----- B: refused when the net is built --------------------------------------------

/// What the build says of a stop whose arc `bus` reaches with `reach`: the
/// bus arc takes `bus_count` tokens, or every token for 0; beside it, `rider`
/// takes one, `pair` two, and `look` reads one.
fn built(reach: Vec<Reach>, bus_count: u32) -> Result<Net, BuildError> {
    let mut b = NetBuilder::new();
    let queue = b.place::<String>("Queue");
    let pairs = b.place::<String>("Pairs");
    let looks = b.place::<String>("Looks");
    let stop = b.place_nested::<Net>("Stop");
    let gone = b.place_nested::<Net>("Gone");
    let inputs = (
        TakeArc::new(queue).named("rider"),
        TakeArc::new(pairs).list_of(2).named("pair"),
        ReadArc::new(looks).named("look"),
    );
    match bus_count {
        0 => {
            b.transition(
                "Board",
                (
                    inputs.0,
                    inputs.1,
                    inputs.2,
                    ResetArc::new(stop).reaching(reach).named("bus"),
                ),
                (gone.named("bus").passing_on("bus"),),
                |_: Lent<String>, _: Vec<Lent<String>>, _: &String, bus: Vec<Lent<Net>>| {
                    (bus.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),)
                },
            );
        }
        1 => {
            b.transition(
                "Board",
                (
                    inputs.0,
                    inputs.1,
                    inputs.2,
                    TakeArc::new(stop).reaching(reach).named("bus"),
                ),
                (gone.named("bus").passing_on("bus"),),
                |_: Lent<String>, _: Vec<Lent<String>>, _: &String, bus: Lent<Net>| {
                    (bus.pass_on(),)
                },
            );
        }
        count => {
            b.transition(
                "Board",
                (
                    inputs.0,
                    inputs.1,
                    inputs.2,
                    TakeArc::new(stop)
                        .list_of(count)
                        .reaching(reach)
                        .named("bus"),
                ),
                (gone.named("bus").passing_on("bus"),),
                |_: Lent<String>, _: Vec<Lent<String>>, _: &String, bus: Vec<Lent<Net>>| {
                    (bus.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),)
                },
            );
        }
    }
    b.build()
}

/// The refusal of a reach, in words.
fn refusal(reach: Vec<Reach>, bus_count: u32) -> String {
    match built(reach, bus_count) {
        Err(error @ BuildError::InvalidReach { .. }) => error.to_string(),
        other => panic!("an invalid reach, not {other:?}"),
    }
}

/// Everything an output arc's declaration is refused for, a reach entry is,
/// but a least alone; a most of 0 too, with what to write instead, for an
/// entry whose transition function puts nothing there states its removal
/// alone; and so is an entry that follows an input arc or passes on where
/// its own arc takes other than one token, and a place named twice. What it
/// removes is checked in
/// `a_reach_s_removal_is_refused_at_build_where_no_firing_can_keep_to_it`.
#[test]
fn a_reach_entry_no_firing_can_keep_to_is_refused_at_build() {
    let at = "arc \"bus\" of transition \"Board\" reaches \"Seats\" and";
    let most_of_0 = format!(
        "{at} declares a most of 0 for what the transition function puts: an entry where it puts \
         no token states only what it removes, with removes, removes_at_least or removes_at_most"
    );
    let cases: [(Reach, u32, String); 17] = [
        (
            Reach::new("Seats").count(0),
            1,
            format!(
                "{at} declares a count of 0: a count is 1 or more, and a reach that puts no token \
                 states only what the transition function removes there, and one that may put no \
                 token declares a range, at_least(0) with at_most, at_most_any or \
                 at_most_as_many_as"
            ),
        ),
        (Reach::new("Seats").at_most(0), 1, most_of_0.clone()),
        (
            Reach::new("Seats").at_least(0).at_most(0),
            0,
            most_of_0.clone(),
        ),
        (
            Reach::new("Seats").at_most(0).removes(1),
            1,
            most_of_0.clone(),
        ),
        (
            Reach::new("Seats").passing_on("rider").at_most(0),
            1,
            most_of_0.clone(),
        ),
        (Reach::new("Seats").at_least(1).at_most(0), 1, most_of_0),
        (
            Reach::new("Seats").count(2).at_least(1),
            1,
            format!(
                "{at} declares an exact count with a least or a most: declare count or \
                 as_many_as alone for an exact number, or a range with at_least and a most"
            ),
        ),
        (
            Reach::new("Seats").at_least(3).at_most(2),
            1,
            format!("{at} declares 3..2, a least above its most: no firing can keep to it"),
        ),
        (
            Reach::new("Seats").at_least(2).at_most_as_many_as("rider"),
            1,
            format!(
                "{at} declares 2..as many as rider, a least above its most: no firing can keep \
                 to it"
            ),
        ),
        (
            Reach::new("Seats").as_many_as("nobody"),
            1,
            format!("{at} names \"nobody\", which is no input arc of its transition"),
        ),
        (
            Reach::new("Seats").at_most_as_many_as("look"),
            1,
            format!(
                "{at} names \"look\", a ReadArc, which takes no token: only an arc that takes, a \
                 TakeArc or a ResetArc, is named"
            ),
        ),
        (
            Reach::new("Seats").passing_on("rider").as_many_as("pair"),
            1,
            format!(
                "{at} passes on rider and declares as many as pair: a passed-on arc's number can \
                 follow only the arc it passes on, rider"
            ),
        ),
        (
            Reach::new("Seats").passing_on("rider").count(2),
            1,
            format!(
                "{at} passes on rider, which takes 1, and declares 2: it cannot pass on more than \
                 that arc took. Declare 1 or fewer, or leave the number out to pass on all it took"
            ),
        ),
        (
            Reach::new("Seats").passing_on("rider").at_least(2),
            1,
            format!(
                "{at} passes on rider, which takes 1, and declares 2..as many as rider: it cannot \
                 pass on more than that arc took. Declare 1 or fewer, or leave the number out to \
                 pass on all it took"
            ),
        ),
        (
            Reach::new("Seats").as_many_as("rider"),
            2,
            format!(
                "{at} declares as many as rider: a reach's number follows an input arc, or passes \
                 on, only where its own arc takes exactly one token, and \"bus\" takes 2 tokens"
            ),
        ),
        (
            Reach::new("Seats").passing_on("pair"),
            0,
            format!(
                "{at} passes on pair: a reach's number follows an input arc, or passes on, only \
                 where its own arc takes exactly one token, and \"bus\" takes every token its \
                 filter accepts"
            ),
        ),
        (
            Reach::new("Seats").at_most_as_many_as("pair").at_least(1),
            2,
            format!(
                "{at} declares 1..as many as pair: a reach's number follows an input arc, or \
                 passes on, only where its own arc takes exactly one token, and \"bus\" takes 2 \
                 tokens"
            ),
        ),
    ];
    for (reach, bus_count, words) in cases {
        assert_eq!(refusal(vec![reach.clone()], bus_count), words, "{reach:?}");
    }
    assert_eq!(
        refusal(vec!["Seats".into(), Reach::new("Seats").at_most(2)], 1),
        format!(
            "{at} names it twice: a reach names each place once, with what the transition function \
             puts there"
        )
    );
    // What is allowed: a least alone, a removal alone, a number that follows
    // an arc of the arc of one that reaches, and a fixed number on any arc.
    for (reach, bus_count) in [
        (Reach::new("Seats").at_least(2), 1),
        (Reach::new("Seats").removes(1), 1),
        (Reach::new("Seats").removes_at_most_any(), 0),
        (Reach::new("Seats").removes_at_least(1), 2),
        (Reach::new("Seats").passing_on("rider").removes(1), 1),
        (Reach::new("Seats").as_many_as("pair"), 1),
        (Reach::new("Seats").passing_on("bus"), 1),
        (Reach::new("Seats").at_most(3), 0),
        (Reach::new("Seats").count(2), 2),
        (Reach::from("Seats"), 0),
    ] {
        assert!(built(vec![reach.clone()], bus_count).is_ok(), "{reach:?}");
    }
}

/// A reach follows, or passes on, an arc that declares a list of 1 as it
/// does the arc of one token: what only counts tokens reads the number.
#[test]
fn a_reach_follows_an_arc_of_a_list_of_1() {
    for reach in [
        Reach::new("Seats").as_many_as("rider"),
        Reach::new("Seats").passing_on("rider"),
        Reach::new("Seats").at_most_as_many_as("rider").at_least(1),
    ] {
        let mut b = NetBuilder::new();
        let queue = b.place::<String>("Queue");
        let stop = b.place_nested::<Net>("Stop");
        let gone = b.place_nested::<Net>("Gone");
        b.transition(
            "Board",
            (
                TakeArc::new(queue).named("rider"),
                TakeArc::new(stop)
                    .list_of(1)
                    .reaching([reach.clone()])
                    .named("bus"),
            ),
            (gone.named("bus").passing_on("bus"),),
            |_: Lent<String>, bus: Vec<Lent<Net>>| {
                (bus.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),)
            },
        );
        assert!(b.build().is_ok(), "{reach:?}");
    }
}

// ----- C: a transition function's changes are checked ------------------------------

/// In an exposed net as in an encapsulated one, a transition function puts,
/// removes and moves a token only at a place its arc reaches; named, a
/// place of an exposed net takes the change whether a port or not.
#[test]
fn a_transition_function_changes_only_the_places_its_arc_reaches_in_an_exposed_net_too() {
    fn spare(rider: Lent<String>, bus: Lent<Net>) -> Result<(PassOn<Net>,), NetError> {
        let spare = bus.place_ref::<String>("Spare").expect("spare");
        bus.net().put(spare, format!("note for {}", *rider))?;
        Ok((bus.pass_on(),))
    }
    fn unseat(_: Lent<String>, bus: Lent<Net>) -> Result<(PassOn<Net>,), NetError> {
        let seats = bus.place_ref::<String>("Seats").expect("seats");
        let (token, _) = bus.tokens(seats.id()).next().expect("a rider seated");
        bus.net().remove(seats, token)?;
        Ok((bus.pass_on(),))
    }
    fn move_in(rider: Lent<String>, bus: Lent<Net>) -> Result<(PassOn<Net>,), NetError> {
        let spare = bus.place_ref::<String>("Spare").expect("spare");
        bus.net().put_lent(spare, rider)?;
        Ok((bus.pass_on(),))
    }
    let functions: [(Function, &str, &str); 3] = [
        (spare, "put a token into", "Spare"),
        (unseat, "remove a token from", "Seats"),
        (move_in, "put a token into", "Spare"),
    ];
    for (function, act, place) in functions {
        let mut refused = stop(
            vec!["Notes".into()],
            vec![bus(None, 1, true)],
            &["Ada"],
            function,
        );
        let firing = fire(&mut refused);
        let failed = failure(&firing);
        assert_eq!(failed.kind, FailureKind::TransitionFunction);
        match net_error(failed) {
            NetError::EncapsulatedNet {
                place: Some(named),
                act: told,
                why: EncapsulatedRefusal::Undeclared,
                ..
            } => assert_eq!((named.as_str(), *told), (place, act)),
            other => panic!("undeclared, not {other}"),
        }
        assert!(
            failed.error.to_string().ends_with(&format!(
                "from a transition function: the arc that hands the function the net does not name \
                 the place in its reaching. Name it there, .reaching([\"{place}\"]), beside any \
                 place the arc names already"
            )),
            "{}",
            failed.error
        );
        let net = &refused.net;
        let (token, _) = net
            .tokens(refused.stop.id())
            .next()
            .expect("the bus is back");
        assert_eq!(
            strings(inner(net, refused.stop.id(), token), "Seats"),
            ["seated 0"]
        );
        assert!(strings(inner(net, refused.stop.id(), token), "Spare").is_empty());
    }
    // Named, each lands, in a place that is no port too: a removal where
    // the entry states one.
    let named = vec![
        Reach::from("Spare"),
        Reach::new("Seats")
            .at_least(0)
            .at_most(1)
            .removes_at_most_any(),
    ];
    let functions: [(Function, Vec<Reach>, usize); 3] = [
        (spare, named.clone(), 2),
        (unseat, named, 0),
        (move_in, vec![Reach::new("Spare").passing_on("rider")], 2),
    ];
    for (function, reach, aboard) in functions {
        let mut stop = stop(reach, vec![bus(None, 1, true)], &["Ada"], function);
        landed(&fire(&mut stop));
        let (token, _) = stop.net.tokens(stop.gone.id()).next().unwrap();
        let bus = inner(&stop.net, stop.gone.id(), token);
        assert_eq!(
            strings(bus, "Spare").len() + strings(bus, "Seats").len(),
            aboard
        );
    }
}

/// A put beyond the most its entry declares is refused as it is made, the
/// transition function's earlier puts there counted, and fails the firing
/// as the function's.
#[test]
fn a_put_beyond_the_most_a_reach_declares_is_refused_as_it_is_made() {
    let told: Arc<Mutex<Vec<String>>> = Arc::default();
    let mut b = NetBuilder::new();
    let queue = b.place::<String>("Queue");
    let stop = b.place_nested::<Net>("Stop");
    b.exposed();
    b.seed(queue, ["Ada".to_owned()]);
    b.seed(stop, [bus(None, 0, false)]);
    let kept = Arc::clone(&told);
    let board = b
        .transition(
            "Board",
            (
                TakeArc::new(queue).named("rider"),
                TakeArc::new(stop)
                    .reaching([Reach::new("Notes").at_most(2)])
                    .named("bus"),
            ),
            (stop.named("bus").passing_on("bus"),),
            move |_: Lent<String>, bus: Lent<Net>| {
                let notes = bus.place_ref::<String>("Notes").expect("notes");
                for note in ["one", "two", "three"] {
                    if let Err(refused) = bus.net().put(notes, note.to_owned()) {
                        kept.lock().unwrap().push(refused.to_string());
                    }
                }
                (bus.pass_on(),)
            },
        )
        .id();
    let mut net = b.build().unwrap();
    let firing = net.fire_with(board, Launch::WAIT).unwrap().unwrap();
    let failed = failure(&firing);
    assert_eq!(
        failed.kind,
        FailureKind::TransitionFunction,
        "the function's own refusal"
    );
    assert!(matches!(
        net_error(failed),
        NetError::BeyondReach { put: 2, .. }
    ));
    let words = told.lock().unwrap().clone();
    assert_eq!(words.len(), 1, "the third put alone: {words:?}");
    assert!(
        words[0].starts_with("cannot put a token into \"Notes\" of net \"NetId(")
            && words[0].ends_with(
                "from a transition function: arc \"bus\" of transition \"Board\" reaches it with \
                 at most 2 tokens, and the transition function has put 2 there already"
            ),
        "{}",
        words[0]
    );
    let (token, _) = net.tokens(stop.id()).next().unwrap();
    assert!(
        strings(inner(&net, stop.id(), token), "Notes").is_empty(),
        "nothing written"
    );
    assert_eq!(net.count(queue.id()), 1, "the rider is back");
}

/// A token that carries two nets: each has its own `Notes`.
#[derive(Debug)]
struct Pair {
    front: Net,
    back: Net,
}

impl Nested for Pair {
    fn nets(&self) -> Vec<(&str, &Net)> {
        vec![("front", &self.front), ("back", &self.back)]
    }

    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
        vec![("front", &mut self.front), ("back", &mut self.back)]
    }
}

/// As the firing lands, what the transition function put into each net
/// taken that has the place is within what the entry allows: fewer than its
/// least, or other than its exact count, fails the firing as a result,
/// nothing written.
#[test]
fn a_transition_function_that_puts_fewer_than_a_reach_declares_fails_as_its_firing_lands() {
    fn note(_: Lent<String>, bus: Lent<Net>) -> Result<(PassOn<Net>,), NetError> {
        let notes = bus.place_ref::<String>("Notes").expect("notes");
        bus.net().put(notes, "one".to_owned())?;
        Ok((bus.pass_on(),))
    }
    for (reach, words) in [
        (
            Reach::new("Notes").count(2),
            "arc \"bus\" of transition \"Board\" reaches \"Notes\" with exactly 2 tokens, and the \
             transition function put 1 there: declare the number it puts there on the reach, a \
             count, as_many_as, or a range from at_least to at_most, at_most_any or \
             at_most_as_many_as",
        ),
        (
            Reach::new("Notes").at_least(2),
            "arc \"bus\" of transition \"Board\" reaches \"Notes\" with 2 or more tokens, and the \
             transition function put 1 there: declare the number it puts there on the reach, a \
             count, as_many_as, or a range from at_least to at_most, at_most_any or \
             at_most_as_many_as",
        ),
    ] {
        let mut stop = stop(vec![reach], vec![bus(None, 0, false)], &["Ada"], note);
        let firing = fire(&mut stop);
        let failed = failure(&firing);
        assert_eq!(failed.kind, FailureKind::Unplaced);
        let refused = reach_refused(failed);
        assert_eq!(
            (refused.arc.as_str(), refused.place.as_str()),
            ("bus", "Notes")
        );
        assert!(matches!(
            refused.why,
            OutputFault::Count { produced: 1, .. }
        ));
        assert_eq!(refused.to_string(), words);
        let (token, _) = stop.net.tokens(stop.stop.id()).next().expect("back");
        assert!(strings(inner(&stop.net, stop.stop.id(), token), "Notes").is_empty());
        assert_eq!(stop.net.count(stop.queue.id()), 1);
    }

    // For each net the token carries that has the place: one note into the
    // front net alone leaves the back net short.
    let mut b = NetBuilder::new();
    let pairs = b.place_nested::<Pair>("Pairs");
    b.exposed();
    b.seed(
        pairs,
        [Pair {
            front: bus(None, 0, false),
            back: bus(None, 0, false),
        }],
    );
    let write = b
        .transition(
            "Write",
            (TakeArc::new(pairs)
                .reaching([Reach::new("Notes").count(1)])
                .named("pair"),),
            (pairs.named("pair").passing_on("pair"),),
            |pair: Lent<Pair>| -> Result<(PassOn<Pair>,), NetError> {
                {
                    let nets = pair.nets();
                    let front = &nets[0].1;
                    let notes = front.place_ref::<String>("Notes").expect("notes");
                    front.put(notes, "front".to_owned())?;
                }
                Ok((pair.pass_on(),))
            },
        )
        .id();
    let mut net = b.build().unwrap();
    let firing = net.fire_with(write, Launch::WAIT).unwrap().unwrap();
    let refused = reach_refused(failure(&firing));
    assert!(matches!(
        refused.why,
        OutputFault::Count { produced: 0, .. }
    ));
}

/// A token the firing took goes into a carried net only where the entry
/// passes on its arc's tokens, and a new token only where it does not.
#[test]
fn a_token_moved_in_goes_only_where_the_reach_passes_on_its_arc() {
    fn new_one(rider: Lent<String>, bus: Lent<Net>) -> Result<(PassOn<Net>,), NetError> {
        let seats = bus.place_ref::<String>("Seats").expect("seats");
        bus.net().put(seats, (*rider).clone())?;
        Ok((bus.pass_on(),))
    }
    for (reach, function, why) in [
        (
            Reach::from("Seats"),
            seat as Function,
            OutputFault::Undeclared {
                from: "rider".into(),
            },
        ),
        (
            Reach::new("Seats").passing_on("rider"),
            new_one,
            OutputFault::New {
                passes_on: "rider".into(),
            },
        ),
    ] {
        let mut stop = stop(vec![reach], vec![bus(None, 0, false)], &["Ada"], function);
        let firing = fire(&mut stop);
        let failed = failure(&firing);
        assert_eq!(failed.kind, FailureKind::Unplaced);
        assert_eq!(reach_refused(failed).why, why);
        assert_eq!(stop.net.count(stop.queue.id()), 1, "the rider is back");
    }
    assert_eq!(
        stop(
            vec!["Seats".into()],
            vec![bus(None, 0, false)],
            &["Ada"],
            seat
        )
        .net
        .fire_with(None, Launch::WAIT)
        .unwrap()
        .map(|firing| reach_refused(failure(&firing)).to_string()),
        Some(
            "arc \"bus\" of transition \"Board\" reaches \"Seats\" with no passing on, and the \
             transition function moved in a token rider took: declare passing_on(\"rider\") on the \
             reach, or put a new token"
                .to_owned()
        )
    );

    // A token another arc took, moved where the reach passes on the rider.
    let mut b = NetBuilder::new();
    let queue = b.place::<String>("Queue");
    let crew = b.place::<String>("Crew");
    let stop = b.place_nested::<Net>("Stop");
    b.exposed();
    b.seed(queue, ["Ada".to_owned()]);
    b.seed(crew, ["Bo".to_owned()]);
    b.seed(stop, [bus(None, 0, false)]);
    let board = b
        .transition(
            "Board",
            (
                TakeArc::new(queue).named("rider"),
                TakeArc::new(crew).named("driver"),
                TakeArc::new(stop)
                    .reaching([Reach::new("Seats").passing_on("rider")])
                    .named("bus"),
            ),
            (stop.named("bus").passing_on("bus"),),
            |_: Lent<String>,
             driver: Lent<String>,
             bus: Lent<Net>|
             -> Result<(PassOn<Net>,), NetError> {
                let seats = bus.place_ref::<String>("Seats").expect("seats");
                bus.net().put_lent(seats, driver)?;
                Ok((bus.pass_on(),))
            },
        )
        .id();
    let mut net = b.build().unwrap();
    let firing = net.fire_with(board, Launch::WAIT).unwrap().unwrap();
    assert_eq!(
        reach_refused(failure(&firing)).why,
        OutputFault::FromAnotherArc {
            passes_on: "rider".into(),
            from: "driver".into(),
        }
    );
}

/// `Board` gives one of the two tickets its output arc `ticket` carries, or
/// both, moves the rider into the bus's `Seats`, which passes nothing on and
/// takes two, so that one place has two faults and tells the first, and
/// puts a new note into `Notes`, which passes on what `driver` took.
#[test]
fn what_is_wrong_in_a_net_reached_is_told_after_what_is_wrong_along_the_output_arcs() {
    let failed = |tickets: usize| {
        let mut b = NetBuilder::new();
        let queue = b.place::<String>("Queue");
        let crew = b.place::<String>("Crew");
        let stop = b.place_nested::<Net>("Stop");
        let out = b.place::<String>("Tickets");
        b.exposed();
        b.seed(queue, ["Ada".to_owned()]);
        b.seed(crew, ["Bo".to_owned()]);
        b.seed(stop, [bus(None, 0, false)]);
        let reach = [
            Reach::new("Seats").count(2),
            Reach::new("Notes").passing_on("driver").count(1),
        ];
        let board = b
            .transition(
                "Board",
                (
                    TakeArc::new(queue).named("rider"),
                    TakeArc::new(crew).named("driver"),
                    TakeArc::new(stop).reaching(reach).named("bus"),
                ),
                (
                    stop.named("bus").passing_on("bus"),
                    out.named("ticket").count(2),
                ),
                move |rider: Lent<String>, _: Lent<String>, bus: Lent<Net>| {
                    let seats = bus.place_ref::<String>("Seats").expect("seats");
                    let notes = bus.place_ref::<String>("Notes").expect("notes");
                    bus.net().put(notes, "a note".to_owned())?;
                    bus.net().put_lent(seats, rider)?;
                    Ok::<_, NetError>((bus.pass_on(), vec!["a ticket".to_owned(); tickets]))
                },
            )
            .id();
        let mut net = b.build().unwrap();
        let firing = net.fire_with(board, Launch::WAIT).unwrap().unwrap();
        for (place, count) in [
            (queue.id(), 1),
            (crew.id(), 1),
            (stop.id(), 1),
            (out.id(), 0),
        ] {
            assert_eq!(net.count(place), count, "its tokens are back");
        }
        let failed = failure(&firing);
        assert_eq!(failed.kind, FailureKind::Unplaced);
        let told = failed.error.to_string();
        let leads = (
            failed.error.is::<OutputRefused>(),
            failed.error.is::<ReachRefused>(),
        );
        (told, leads)
    };
    let count = "output arc \"ticket\" of transition \"Board\" carries exactly 2 tokens, and the \
                 firing produced 1";
    let seats = "arc \"bus\" of transition \"Board\" reaches \"Seats\" with no passing on, and the \
                 transition function moved in a token rider took: declare passing_on(\"rider\") on \
                 the reach, or put a new token";
    let notes = "arc \"bus\" of transition \"Board\" reaches \"Notes\" passing on what driver took";

    let (told, leads) = failed(1);
    let each: Vec<&str> = told.split("; also, ").collect();
    assert_eq!(leads, (true, false), "{told}");
    assert_eq!(each.len(), 3, "{each:#?}");
    assert!(each[0].starts_with(count), "{each:#?}");
    assert!(each[1].starts_with(notes), "{each:#?}");
    assert_eq!(each[2], seats);

    // The moves alone, the first of them leading.
    let (told, leads) = failed(2);
    let each: Vec<&str> = told.split("; also, ").collect();
    assert_eq!(leads, (false, true), "{told}");
    assert_eq!(each.len(), 2, "{each:#?}");
    assert!(each[0].starts_with(notes), "{each:#?}");
    assert_eq!(each[1], seats);
}

// ----- D: room in a carried net ------------------------------------------------------

/// A firing reserves, in each net it takes, the most its reach puts at a
/// place with a capacity, from its first moment until it ends: the place
/// counts it as coming, the firing tells it with the way to the net, and it
/// is free again as the firing lands or ends otherwise.
#[test]
fn a_firing_reserves_room_in_the_net_it_takes_until_it_ends() {
    let mut b = NetBuilder::new();
    let queue = b.place::<String>("Queue");
    let stop = b.place_nested::<Net>("Stop");
    b.exposed();
    b.seed(queue, ["Ada".to_owned(), "Bo".to_owned()]);
    b.seed(stop, [bus(Some(4), 1, false)]);
    let board = b
        .transition(
            "Board",
            (
                TakeArc::new(queue).named("rider"),
                TakeArc::new(stop)
                    .reaching([Reach::new("Seats").passing_on("rider"), "Notes".into()])
                    .named("bus"),
            ),
            (stop.named("bus").passing_on("bus"),),
            seat,
        )
        .waits_for_launch()
        .id();
    let mut net = b.build().unwrap();
    let token = tokens(&net, stop.id())[0];
    let bus_id = inner(&net, stop.id(), token).id();
    let seats = inner(&net, stop.id(), token).place_named("Seats").unwrap();
    let held = |net: &Net| {
        let taken = net
            .taken_token(stop.id(), token)
            .expect("out with the firing");
        let nets = taken.nested().unwrap();
        let holding = nets[0].1.holding(seats);
        (holding.present, holding.coming, holding.held, holding.room)
    };

    let reserved = net.fire(board).unwrap().expect("reserved");
    assert!(reserved.is_reserved());
    assert_eq!(held(&net), (1, 1, 2, Some(2)));
    let told = &net.firings_reserved()[0].room_reserved;
    assert_eq!(told.len(), 1);
    assert_eq!((told[0].place, told[0].room), (seats, 1));
    assert_eq!(
        (told[0].name.as_str(), told[0].net),
        ("Seats", Some(bus_id)),
        "named in its own net, which is named by its id"
    );
    assert_eq!(
        told[0].path,
        [PathStep::Token {
            place: stop.id(),
            token,
            net: String::new(),
        }]
    );

    // Cancelled, the room is free again, and the bus back.
    net.cancel_in_flight();
    let back = inner(&net, stop.id(), token);
    assert_eq!(back.id(), bus_id);
    assert_eq!(back.holding(seats).coming, 0);

    // Launched, the same room until it lands, then the rider in its seat.
    let reserved = net.fire(board).unwrap().expect("reserved");
    let token = tokens(&net, stop.id()).first().copied();
    assert_eq!(token, None, "the bus is out");
    let firing = net.launch(reserved.id(), Value::None).unwrap();
    assert_eq!(net.firings_in_flight()[0].room_reserved[0].room, 1);
    net.wait(std::slice::from_ref(&firing)).unwrap();
    landed(&firing);
    let token = tokens(&net, stop.id())[0];
    let bus = inner(&net, stop.id(), token);
    let holding = bus.holding(seats);
    assert_eq!(
        (holding.present, holding.coming, holding.room),
        (2, 0, Some(2))
    );
}

/// The room a firing reserves in a net it takes is taken for that net's own
/// transitions too, while the firing holds it, as the place counts it
/// coming: one that puts there is held back by that room, and free again
/// once the firing ends, its kept answers worked out afresh both times,
/// also when the net around asks first.
#[test]
fn a_net_a_firing_holds_finds_the_room_it_reserved_taken() {
    let mut b = NetBuilder::new();
    let seats = b.place::<String>("Seats");
    let spare = b.place::<String>("Spare");
    b.port(seats);
    b.capacity(seats, 2);
    b.seed(seats, ["Cy".to_owned()]);
    b.seed(spare, ["Di".to_owned()]);
    let squeeze = b
        .transition(
            "Squeeze",
            (TakeArc::new(spare).named("rider"),),
            (seats.named("seat").passing_on("rider"),),
            |rider: Lent<String>| (rider.pass_on(),),
        )
        .id();
    let bus = b.build().unwrap();
    let mut b = NetBuilder::new();
    let queue = b.place::<String>("Queue");
    let stop = b.place_nested::<Net>("Stop");
    b.exposed();
    b.seed(queue, ["Ada".to_owned()]);
    b.seed(stop, [bus]);
    let board = b
        .transition(
            "Board",
            (
                TakeArc::new(queue).named("rider"),
                TakeArc::new(stop)
                    .reaching([Reach::new("Seats").passing_on("rider")])
                    .named("bus"),
            ),
            (stop.named("bus").passing_on("bus"),),
            seat,
        )
        .waits_for_launch()
        .id();
    let mut net = b.build().unwrap();
    net.check_kept_answers(true);
    let token = tokens(&net, stop.id())[0];
    let own = |net: &Net| {
        let bus = match net.taken_token(stop.id(), token) {
            Some(taken) => taken.nested().unwrap()[0].1,
            None => inner(net, stop.id(), token),
        };
        let status = bus.transition_status(squeeze).unwrap();
        (
            status.enabling_degree,
            status.enabled,
            bus.why_held_back(squeeze),
            bus.holding(seats.id()).coming,
        )
    };
    assert_eq!(own(&net), (1, true, None, 0));

    net.fire(board).unwrap().expect("reserved");
    let (degree, enabled, why, coming) = own(&net);
    assert_eq!((degree, enabled, coming), (0, false, 1));
    assert!(
        matches!(
            why,
            Some(NotEnabledReason::NoRoom {
                room: 0,
                needs: 1,
                ..
            })
        ),
        "{why:?}"
    );

    net.cancel_in_flight();
    // Asked through the net around first, as a deep step asks: the bus's
    // turn comes before the net's own, and its transition is free again.
    let fired = net
        .fire_choice_with(Launch::WAIT, |_, _| {})
        .unwrap()
        .expect("something fires");
    assert_eq!(
        (fired.path().len(), fired.transition()),
        (1, squeeze),
        "the bus's own transition, not Board"
    );
}

/// A reach entry that states a removal alone says the transition function
/// only removes from the place: a put there, new or moved in, is refused as
/// it is made, whatever the place's capacity; it reserves no room, so a
/// full place does not hold the transition back; and it is a most for a net
/// arriving.
#[test]
fn a_reach_that_states_a_removal_alone_puts_none_and_reserves_no_room() {
    fn unseat(_: Lent<String>, bus: Lent<Net>) -> Result<(PassOn<Net>,), NetError> {
        let seats = bus.place_ref::<String>("Seats").expect("seats");
        let (token, _) = bus.tokens(seats.id()).next().expect("a rider seated");
        bus.net().remove(seats, token)?;
        Ok((bus.pass_on(),))
    }
    fn put_new(rider: Lent<String>, bus: Lent<Net>) -> Result<(PassOn<Net>,), NetError> {
        let seats = bus.place_ref::<String>("Seats").expect("seats");
        bus.net().put(seats, format!("ticket for {}", *rider))?;
        Ok((bus.pass_on(),))
    }
    let none = || vec![Reach::new("Seats").removes_at_most_any()];
    assert_eq!(none()[0].allows(1), (0, Some(0)));
    assert_eq!(none()[0].count, None);
    assert_eq!(
        none()[0].removes,
        Some(Removal::Range {
            at_least: 0,
            at_most: None
        })
    );

    // Full buses arrive, at build and by a put: a removal alone puts none,
    // which is a most.
    let mut b = NetBuilder::new();
    let queue = b.place::<String>("Queue");
    let at_stop = b.place_nested::<Net>("Stop");
    let gone = b.place_nested::<Net>("Gone");
    b.exposed();
    b.seed(queue, ["Ada".to_owned()]);
    b.seed(at_stop, [bus(Some(2), 2, false)]);
    let board = b
        .transition(
            "Board",
            (
                TakeArc::new(queue).named("rider"),
                TakeArc::new(at_stop).reaching(none()).named("bus"),
            ),
            (gone.named("bus").passing_on("bus"),),
            unseat,
        )
        .waits_for_launch()
        .id();
    let mut net = b
        .build()
        .expect("a full bus arrives where the reach puts none");
    net.try_put(at_stop, bus(Some(2), 2, false))
        .expect("and by a put");

    // The full bus does not hold the transition back, and nothing is
    // reserved in it.
    assert!(net.transition_status(board).unwrap().enabled);
    assert_eq!(net.why_held_back(board), None);
    let token = tokens(&net, at_stop.id())[0];
    let seats = inner(&net, at_stop.id(), token)
        .place_named("Seats")
        .unwrap();
    let reserved = net.fire(board).unwrap().expect("reserved");
    assert!(net.firings_reserved()[0].room_reserved.is_empty());
    let taken = net
        .taken_token(at_stop.id(), token)
        .expect("out with the firing");
    let holding = taken.nested().unwrap()[0].1.holding(seats);
    assert_eq!((holding.coming, holding.room), (0, Some(0)));
    let firing = net.launch(reserved.id(), Value::None).unwrap();
    net.wait(std::slice::from_ref(&firing)).unwrap();
    landed(&firing);
    let (token, _) = net.tokens(gone.id()).next().unwrap();
    assert_eq!(
        strings(inner(&net, gone.id(), token), "Seats"),
        ["seated 1"]
    );

    // A put, new or moved in, is refused as it is made, nothing written.
    for capacity in [None, Some(2)] {
        for function in [put_new as Function, seat] {
            let mut refused = stop(none(), vec![bus(capacity, 1, false)], &["Ada"], function);
            let firing = fire(&mut refused);
            let failed = failure(&firing);
            assert_eq!(failed.kind, FailureKind::TransitionFunction);
            assert!(
                matches!(
                    net_error(failed),
                    NetError::BeyondReach { place, transition, arc, most: 0, put: 0, .. }
                        if place == "Seats" && transition == "Board" && arc == "bus"
                ),
                "{}",
                failed.error
            );
            assert!(
                failed.error.to_string().ends_with(
                    "from a transition function: arc \"bus\" of transition \"Board\" reaches it \
                     stating only a removal, so the transition function may put none there: state \
                     what it puts on the reach"
                ),
                "{}",
                failed.error
            );
            let net = &refused.net;
            let (token, _) = net
                .tokens(refused.stop.id())
                .next()
                .expect("the bus is back");
            assert_eq!(
                strings(inner(net, refused.stop.id(), token), "Seats"),
                ["seated 0"]
            );
            assert_eq!(net.count(refused.queue.id()), 1);
        }
    }
}

/// A token whose net has not the room its arc's reach needs is passed over
/// as one its filter refuses is, and the next oldest taken; where none has
/// it, the transition is not enabled, and is told so, naming the place and
/// the token whose net it is in. A seat freed there enables it again.
#[test]
fn a_token_whose_net_has_not_the_room_is_passed_over() {
    let full = bus(Some(1), 1, false);
    let roomy = bus(Some(2), 0, false);
    let full_id = full.id();
    let roomy_id = roomy.id();
    let mut stop = stop(
        vec![Reach::new("Seats").passing_on("rider")],
        vec![full, roomy],
        &["Ada", "Bo"],
        seat,
    );
    let oldest = tokens(&stop.net, stop.stop.id())[0];
    assert!(stop.net.transition_status(stop.board).unwrap().enabled);
    landed(&fire(&mut stop));
    let (gone, _) = stop.net.tokens(stop.gone.id()).next().unwrap();
    assert_eq!(inner(&stop.net, stop.gone.id(), gone).id(), roomy_id);
    assert_eq!(
        tokens(&stop.net, stop.stop.id()),
        [oldest],
        "the full bus stays"
    );
    assert_eq!(inner(&stop.net, stop.stop.id(), oldest).id(), full_id);

    // Only the full bus is left.
    assert!(!stop.net.transition_status(stop.board).unwrap().enabled);
    let seats = inner(&stop.net, stop.stop.id(), oldest)
        .place_named("Seats")
        .unwrap();
    let why = NotEnabledReason::NoRoomInCarriedNet {
        arc: "bus".into(),
        from: stop.stop.id(),
        from_name: "Stop".into(),
        token: oldest,
        net: full_id,
        net_name: format!("{full_id:?}"),
        place: seats,
        name: "Seats".into(),
        room: 0,
        needs: 1,
    };
    assert_eq!(stop.net.why_held_back(stop.board), Some(why.clone()));
    match stop.net.fire(stop.board) {
        Err(error @ NetError::NotEnabled { .. }) => {
            assert_eq!(
                error.to_string(),
                format!(
                    "transition \"Board\" is not enabled: no room in place \"Seats\" of net \
                     \"{full_id:?}\", which token {} of place \"Stop\" carries: it has room for 0 \
                     and the firing needs 1",
                    oldest.get()
                )
            );
            let NetError::NotEnabled { reason, .. } = error else {
                unreachable!()
            };
            assert_eq!(*reason, why);
        }
        other => panic!("not enabled, not {other:?}"),
    }

    // The seated rider steps off: there is room again.
    stop.net
        .nested_scope(stop.stop.id(), oldest, |nets| {
            let (rider, _) = nets[0].1.tokens(seats).next().unwrap();
            nets[0].1.remove(seats, rider).unwrap();
        })
        .unwrap();
    assert!(stop.net.transition_status(stop.board).unwrap().enabled);
    landed(&fire(&mut stop));
}

/// An arc of every token that an entry's number follows takes no more than
/// the room in the net of the token the arc that reaches takes, which is the
/// oldest whose net has the room for the least: what the firing leaves
/// behind is told with the way to that net. It chooses after the arc that
/// reaches, though declared before it.
#[test]
fn a_take_all_that_a_reach_follows_takes_no_more_than_the_room() {
    let build = |least: u32, entry: Reach| {
        let mut b = NetBuilder::new();
        let queue = b.place::<String>("Queue");
        let stop = b.place_nested::<Net>("Stop");
        let gone = b.place_nested::<Net>("Gone");
        b.exposed();
        b.seed(queue, ["A", "B", "C", "D", "E"].map(String::from));
        b.seed(stop, [bus(Some(2), 2, false), bus(Some(3), 1, false)]);
        let board = b
            .transition(
                "Board",
                (
                    ResetArc::new(queue).at_least(least).named("riders"),
                    TakeArc::new(stop).reaching([entry.clone()]).named("bus"),
                ),
                (gone.named("bus").passing_on("bus"),),
                |riders: Vec<Lent<String>>, bus: Lent<Net>| -> Result<(PassOn<Net>,), NetError> {
                    let seats = bus.place_ref::<String>("Seats").expect("seats");
                    for rider in riders {
                        bus.net().put_lent(seats, rider)?;
                    }
                    Ok((bus.pass_on(),))
                },
            )
            .id();
        (b.build().unwrap(), queue, stop, gone, board)
    };
    let entry = || Reach::new("Seats").passing_on("riders");
    let (mut net, queue, stop, gone, board) = build(1, entry());
    let buses = tokens(&net, stop.id());
    let second = inner(&net, stop.id(), buses[1]);
    let (second_id, seats) = (second.id(), second.place_named("Seats").unwrap());
    net.record_events(true);
    let firing = net.fire_with(board, Launch::WAIT).unwrap().unwrap();
    landed(&firing);
    let left_behind: Vec<LeftBehind> = net
        .drain_events()
        .find_map(|event| match event {
            Event::Launched { left_behind, .. } => Some(left_behind),
            _ => None,
        })
        .unwrap();
    assert_eq!(left_behind.len(), 1);
    let told = &left_behind[0];
    assert_eq!(
        (told.arc.as_str(), told.left, told.place, told.limit),
        ("riders", 3, seats, Limit::Room)
    );
    assert_eq!(
        (told.name.as_str(), told.net),
        ("Seats", Some(second_id)),
        "named in its own net, which is named by its id"
    );
    assert_eq!(
        told.path,
        [PathStep::Token {
            place: stop.id(),
            token: buses[1],
            net: String::new(),
        }]
    );
    let (token, _) = net.tokens(gone.id()).next().unwrap();
    let boarded = inner(&net, gone.id(), token);
    assert_eq!(boarded.id(), second_id, "the full bus passed over");
    assert_eq!(strings(boarded, "Seats"), ["seated 0", "A", "B"]);
    assert_eq!(net.count(queue.id()), 3, "the newest stay");

    // With a least of 3, no bus has the room: not enabled, the oldest's
    // room told.
    let (net, _, stop, _, board) = build(3, entry());
    assert!(!net.transition_status(board).unwrap().enabled);
    match net.why_held_back(board) {
        Some(NotEnabledReason::NoRoomInCarriedNet {
            token, room, needs, ..
        }) => assert_eq!((token, room, needs), (tokens(&net, stop.id())[0], 0, 3)),
        other => panic!("no room, not {other:?}"),
    }

    // An entry whose own least is 0 still needs the room for the least of
    // the arc it follows: the full bus, with which no binding exists, is
    // passed over for the next.
    let (mut net, queue, stop, gone, board) = build(2, entry().at_least(0));
    let second = tokens(&net, stop.id())[1];
    let second = inner(&net, stop.id(), second).id();
    landed(&net.fire_with(board, Launch::WAIT).unwrap().unwrap());
    let (token, _) = net.tokens(gone.id()).next().unwrap();
    assert_eq!(inner(&net, gone.id(), token).id(), second);
    assert_eq!(net.count(queue.id()), 3);
}

/// A reserved firing of `Hold` reads rider `B`. `Board`'s reset arc, which
/// the entry's most follows, waits for it, whether `Seats` has a capacity,
/// which bounds the arc, or none, and takes every rider once the reader is
/// cancelled.
#[test]
fn a_take_all_that_a_reach_follows_waits_while_a_token_it_would_take_is_read() {
    for capacity in [None, Some(5)] {
        let case = format!("capacity: {capacity:?}");
        let mut b = NetBuilder::new();
        let queue = b.place::<String>("Queue");
        let stop = b.place_nested::<Net>("Stop");
        b.exposed();
        b.seed(queue, ["A", "B", "C"].map(String::from));
        b.seed(stop, [bus(capacity, 0, false)]);
        let hold = b
            .transition(
                "Hold",
                (ReadArc::new(queue)
                    .filter(Filter::function("b", |rider: &String| rider == "B"))
                    .named("rider"),),
                (),
                |_: &String| {},
            )
            .waits_for_launch()
            .id();
        let board = b
            .transition(
                "Board",
                (
                    TakeArc::new(stop)
                        .reaching([Reach::new("Seats").at_most_as_many_as("riders")])
                        .named("bus"),
                    ResetArc::new(queue).named("riders"),
                ),
                (stop.named("bus").passing_on("bus"),),
                |bus: Lent<Net>, riders: Vec<Lent<String>>| -> Result<(PassOn<Net>,), NetError> {
                    let seats = bus.place_ref::<String>("Seats").expect("seats");
                    for rider in riders {
                        bus.net().put(seats, (*rider).clone())?;
                    }
                    Ok((bus.pass_on(),))
                },
            )
            .id();
        let mut net = b.build().unwrap();
        let _reserved = net.fire(hold).unwrap().expect("reserved");
        let status = net.transition_status(board).unwrap();
        assert!(status.enabled, "{case}");
        assert!(status.waiting_for_free_token, "{case}");
        assert_eq!(status.enabling_degree, 0, "{case}");
        let refused = net.fire_with(board, Launch::WAIT).unwrap_err();
        assert!(
            matches!(
                &refused,
                NetError::TokensBeingRead { reader: Some((reader, _)), takes: true, .. }
                    if *reader == hold
            ),
            "{case}: {refused:?}"
        );
        assert_eq!(net.count(queue.id()), 3, "{case}");
        net.apply(Command::cancel(hold)).unwrap();
        landed(&net.fire_with(board, Launch::WAIT).unwrap().expect("named"));
        let (token, _) = net.tokens(stop.id()).next().unwrap();
        assert_eq!(
            strings(inner(&net, stop.id(), token), "Seats"),
            ["A", "B", "C"],
            "{case}"
        );
        assert_eq!(net.count(queue.id()), 0, "{case}");
    }
}

// ----- D4, D5: a net arriving where a reach declares no most -------------------------

/// A stop whose `Board` reaches `Seats` with no most, and whose `Park`
/// passes a bus on from `Depot` to `Stop`.
struct Bare {
    net: Net,
    stop: PlaceRef<Net>,
    depot: PlaceRef<Net>,
    park: TransitionId,
}

fn bare(seeds: Vec<Net>, depot: Vec<Net>) -> Result<Bare, BuildError> {
    let mut b = NetBuilder::new();
    let queue = b.place::<String>("Queue");
    let stop = b.place_nested::<Net>("Stop");
    let depot_place = b.place_nested::<Net>("Depot");
    b.exposed();
    b.seed(stop, seeds);
    b.seed(depot_place, depot);
    b.transition(
        "Board",
        (
            TakeArc::new(queue).named("rider"),
            TakeArc::new(stop)
                .reaching(["Notes".into(), Reach::from("Seats")])
                .named("bus"),
        ),
        (stop.named("bus").passing_on("bus"),),
        |_: Lent<String>, bus: Lent<Net>| (bus.pass_on(),),
    );
    let park = b
        .transition(
            "Park",
            (TakeArc::new(depot_place).named("bus"),),
            (stop.named("bus").passing_on("bus"),),
            |bus: Lent<Net>| (bus.pass_on(),),
        )
        .id();
    Ok(Bare {
        net: b.build()?,
        stop,
        depot: depot_place,
        park,
    })
}

const NO_MOST: &str = "arc \"bus\" of transition \"Board\" reaches \"Seats\" and declares no most \
                       there: declare a most on the reach, a number or as many as an input arc \
                       took, so that each firing can reserve room there";

fn is_no_most(error: &NetError) -> bool {
    matches!(
        error,
        NetError::ReachWithoutMost {
            arriving: Some(place),
            transition,
            arc,
            reached,
            capacity: 4,
            ..
        } if place == "Stop" && transition == "Board" && arc == "bus" && reached == "Seats"
    )
}

/// A net with a capacity at a place an arc reaches with no most is refused
/// as it arrives in the arc's place, by every path, the place unchanged; a
/// net without the capacity there, or at a place no reach names, arrives.
#[test]
fn a_net_arriving_where_a_reach_declares_no_most_for_its_capacity_is_refused() {
    let with = || bus(Some(4), 0, false);
    let without = || bus(None, 0, false);

    // In the initial marking, at build.
    let refused = bare(vec![with()], vec![]).err().expect("refused");
    assert_eq!(
        refused,
        BuildError::ReachWithoutMost {
            place: "Stop".into(),
            transition: "Board".into(),
            arc: "bus".into(),
            reached: "Seats".into(),
            capacity: 4,
            also: Box::default()
        }
    );
    assert_eq!(
        refused.to_string(),
        format!(
            "place \"Stop\" starts with a token whose net has a capacity of 4 at \"Seats\", and \
             {NO_MOST}"
        )
    );

    let Bare { mut net, stop, .. } = bare(vec![without()], vec![]).unwrap();
    let before = tokens(&net, stop.id());
    // A put.
    let error = net.try_put(stop, with()).unwrap_err();
    assert!(is_no_most(&error), "{error}");
    assert_eq!(
        error.to_string(),
        format!(
            "place \"Stop\" refuses a token whose net has a capacity of 4 at \"Seats\", since \
             {NO_MOST}"
        )
    );
    // A batch, refused whole.
    let error = net.try_extend(stop, [without(), with()]).unwrap_err();
    assert!(is_no_most(&error), "{error}");
    let error = net.try_set_tokens(stop, [without(), with()]).unwrap_err();
    assert!(is_no_most(&error), "{error}");
    // A command.
    match net.apply(Command::put(stop, with())) {
        Err(CommandError::Net(error)) => assert!(is_no_most(&error), "{error}"),
        other => panic!("refused, not {other:?}"),
    }
    // A replacement.
    let error = net.replace(stop, before[0], with()).unwrap_err();
    assert!(is_no_most(&error), "{error}");
    assert_eq!(tokens(&net, stop.id()), before, "nothing changed");
    assert!(
        inner(&net, stop.id(), before[0])
            .holding(PlaceId::new(0))
            .room
            .is_none()
    );

    // A firing's output fails the firing as a result, the bus back.
    let Bare {
        mut net,
        depot,
        park,
        ..
    } = bare(vec![], vec![with()]).unwrap();
    let firing = net.fire_with(park, Launch::WAIT).unwrap().unwrap();
    let failed = failure(&firing);
    assert_eq!(failed.kind, FailureKind::Unplaced);
    assert!(is_no_most(net_error(failed)), "{}", failed.error);
    assert_eq!(net.count(depot.id()), 1);

    // What arrives: no capacity at the place, or a most declared.
    let Bare { mut net, stop, .. } = bare(vec![], vec![]).unwrap();
    net.try_put(stop, without()).unwrap();
    let mut b = NetBuilder::new();
    let stop = b.place_nested::<Net>("Stop");
    let queue = b.place::<String>("Queue");
    b.exposed();
    b.seed(stop, [with()]);
    b.transition(
        "Board",
        (
            TakeArc::new(queue).named("rider"),
            TakeArc::new(stop)
                .reaching([Reach::new("Seats").at_most(1), "Notes".into()])
                .named("bus"),
        ),
        (stop.named("bus").passing_on("bus"),),
        |_: Lent<String>, bus: Lent<Net>| (bus.pass_on(),),
    );
    let mut net = b.build().expect("a most declared");
    net.try_put(stop, with()).unwrap();
}

/// A net moved or put by a transition function into a place of a net its
/// token carries is asked the same of that net's own arcs, as the function
/// puts it or moves it in.
#[test]
fn a_net_a_transition_function_puts_or_moves_into_a_carried_net_is_asked_the_same() {
    // A ferry, whose own arc reaches its buses' `Seats` with no most.
    let ferry = || {
        let mut b = NetBuilder::new();
        let deck = b.place_nested::<Net>("Deck");
        let queue = b.place::<String>("Queue");
        b.port(deck);
        b.transition(
            "Board",
            (
                TakeArc::new(queue).named("rider"),
                TakeArc::new(deck).reaching(["Seats"]).named("bus"),
            ),
            (deck.named("bus").passing_on("bus"),),
            |_: Lent<String>, bus: Lent<Net>| (bus.pass_on(),),
        );
        b.build().unwrap()
    };
    let mut b = NetBuilder::new();
    let quay = b.place_nested::<Net>("Quay");
    let road = b.place_nested::<Net>("Road");
    b.exposed();
    b.seed(quay, [ferry(), ferry()]);
    b.seed(road, [bus(Some(4), 0, false)]);
    let put = b
        .transition(
            "Put",
            (TakeArc::new(quay).reaching(["Deck"]).named("ferry"),),
            (quay.named("ferry").passing_on("ferry"),),
            |ferry: Lent<Net>| -> Result<(PassOn<Net>,), NetError> {
                let deck = ferry.place_ref::<Net>("Deck").expect("deck");
                ferry.net().put(deck, bus(Some(4), 0, false))?;
                Ok((ferry.pass_on(),))
            },
        )
        .id();
    let drive = b
        .transition(
            "Drive",
            (
                TakeArc::new(road).named("bus"),
                TakeArc::new(quay)
                    .reaching([Reach::new("Deck").passing_on("bus")])
                    .named("ferry"),
            ),
            (quay.named("ferry").passing_on("ferry"),),
            |bus: Lent<Net>, ferry: Lent<Net>| -> Result<(PassOn<Net>,), NetError> {
                let deck = ferry.place_ref::<Net>("Deck").expect("deck");
                ferry.net().put_lent(deck, bus)?;
                Ok((ferry.pass_on(),))
            },
        )
        .id();
    let mut net = b.build().unwrap();
    let is_refused = |error: &NetError| matches!(error, NetError::ReachWithoutMost { arriving: Some(place), capacity: 4, .. } if place == "Deck");
    let firing = net.fire_with(put, Launch::WAIT).unwrap().unwrap();
    let failed = failure(&firing);
    assert_eq!(
        failed.kind,
        FailureKind::TransitionFunction,
        "refused as the function puts it"
    );
    assert!(is_refused(net_error(failed)), "{}", failed.error);
    let firing = net.fire_with(drive, Launch::WAIT).unwrap().unwrap();
    let failed = failure(&firing);
    assert_eq!(
        failed.kind,
        FailureKind::TransitionFunction,
        "refused as the function moves it in"
    );
    assert!(is_refused(net_error(failed)), "{}", failed.error);
    assert_eq!(net.count(road.id()), 1, "the bus is back on the road");
}

// ----- D4 at a port: the arcs of the subnet and of the net around ------------------

/// A yard, a subnet whose port `Lot` holds buses, starting with `lot`:
/// `Build` turns a plan, of `plans` in `Plans`, into a bus with a capacity
/// of 4 at `Seats` in `Lot`; with `wash`, `Wash` takes a bus from `Lot`,
/// reaching it with `wash`, and puts it back.
struct Yard {
    net: Net,
    lot: PlaceRef<Net>,
    plans: PlaceRef<u32>,
    build: TransitionId,
}

fn yard(lot: Vec<Net>, wash: Option<Vec<Reach>>, plans: u32) -> Yard {
    let mut b = NetBuilder::new();
    let lot_place = b.place_nested::<Net>("Lot");
    let plans_place = b.place::<u32>("Plans");
    b.port(lot_place);
    b.exposed();
    b.seed(lot_place, lot);
    b.seed(plans_place, 0..plans);
    let build = b
        .transition(
            "Build",
            (TakeArc::new(plans_place).named("plan"),),
            (lot_place.named("built"),),
            |_: Lent<u32>| (bus(Some(4), 0, false),),
        )
        .id();
    if let Some(wash) = wash {
        b.transition(
            "Wash",
            (TakeArc::new(lot_place).reaching(wash).named("bus"),),
            (lot_place.named("bus").passing_on("bus"),),
            |bus: Lent<Net>| (bus.pass_on(),),
        );
    }
    Yard {
        net: b.build().unwrap(),
        lot: lot_place,
        plans: plans_place,
        build,
    }
}

/// A world around a yard: `Park` takes a bus from the yard's `Lot`, reaching
/// it with `park`, and puts it back; `Deliver` passes a bus on from `Road`,
/// which starts with `road`, to `Lot`.
struct World {
    net: Net,
    yard: PlaceId,
    lot: PlaceRef<Net>,
    road: PlaceRef<Net>,
    deliver: TransitionId,
}

fn world(yard: Net, park: Vec<Reach>, road: Vec<Net>) -> Result<World, BuildError> {
    let mut b = NetBuilder::new();
    let road_place = b.place_nested::<Net>("Road");
    let yard_place = b.subnet_place("Yard", yard);
    let lot = b.port_of::<Net>(yard_place, "Lot");
    b.exposed();
    b.seed(road_place, road);
    b.transition(
        "Park",
        (TakeArc::new(lot).reaching(park).named("bus"),),
        (lot.named("bus").passing_on("bus"),),
        |bus: Lent<Net>| (bus.pass_on(),),
    );
    let deliver = b
        .transition(
            "Deliver",
            (TakeArc::new(road_place).named("bus"),),
            (lot.named("bus").passing_on("bus"),),
            |bus: Lent<Net>| (bus.pass_on(),),
        )
        .id();
    Ok(World {
        net: b.build()?,
        yard: yard_place.id(),
        lot,
        road: road_place,
        deliver,
    })
}

/// Whether `error` refuses a bus arriving in `Lot` for the arc `bus` of
/// `transition`, which reaches `Seats` with no most.
fn refused_by(error: &NetError, transition: &str) -> bool {
    matches!(
        error,
        NetError::ReachWithoutMost {
            arriving: Some(place),
            transition: named,
            arc,
            reached,
            capacity: 4,
            ..
        } if place == "Lot" && named == transition && arc == "bus" && reached == "Seats"
    )
}

/// The arcs that take from a port are the subnet's and those of the net
/// around that take from it through its window: a net arriving at the port
/// is asked of both, whichever net it arrives by, the subnet's own firing
/// included, the subnet's arcs first.
#[test]
fn a_net_arriving_at_a_port_is_asked_of_the_arcs_of_both_nets() {
    let with = || bus(Some(4), 0, false);
    let without = || bus(None, 0, false);

    // What a yard brings to its port starts the world, and is asked of the
    // world's arcs as the world is built.
    let refused = world(
        yard(vec![with()], None, 0).net,
        vec!["Seats".into()],
        vec![],
    )
    .err()
    .expect("refused");
    assert_eq!(
        refused,
        BuildError::ReachWithoutMost {
            place: "Lot".into(),
            transition: "Park".into(),
            arc: "bus".into(),
            reached: "Seats".into(),
            capacity: 4,
            also: Box::default()
        }
    );

    // The world's arc, asked of a bus arriving by either net.
    let Yard {
        net: inside,
        lot: yard_lot,
        ..
    } = yard(vec![], None, 0);
    let World {
        mut net,
        yard: at,
        lot,
        ..
    } = world(inside, vec!["Seats".into()], vec![]).unwrap();
    let error = net.try_put(lot, with()).unwrap_err();
    assert!(refused_by(&error, "Park"), "{error}");
    let error = net
        .subnet_scope(at, |yard| yard.try_put(yard_lot, with()))
        .unwrap()
        .unwrap_err();
    assert!(refused_by(&error, "Park"), "{error}");
    let error = net
        .subnet_scope(at, |yard| yard.try_extend(yard_lot, [without(), with()]))
        .unwrap()
        .unwrap_err();
    assert!(refused_by(&error, "Park"), "{error}");
    assert_eq!(net.count(lot.id()), 0, "nothing arrived");
    net.try_put(lot, without()).unwrap();

    // The yard's own firing fails as it lands, its plan back.
    let Yard {
        net: inside,
        build,
        plans,
        ..
    } = yard(vec![], None, 1);
    let World {
        mut net,
        yard: at,
        lot,
        ..
    } = world(inside, vec!["Seats".into()], vec![]).unwrap();
    let firing = net
        .subnet_scope(at, |yard| yard.fire_with(build, Launch::WAIT))
        .unwrap()
        .unwrap()
        .expect("named");
    let failed = failure(&firing);
    assert_eq!(failed.kind, FailureKind::Unplaced);
    assert!(refused_by(net_error(failed), "Park"), "{}", failed.error);
    assert_eq!(net.count(lot.id()), 0);
    assert_eq!(
        net.subnet(at).unwrap().count(plans.id()),
        1,
        "the plan is back"
    );

    // The yard's own arc, asked of a bus arriving through the window, by a
    // put and by the world's firing; named first where both arcs refuse.
    for park in [Reach::new("Seats").at_most(1), Reach::from("Seats")] {
        let inside = yard(vec![], Some(vec!["Seats".into()]), 0).net;
        let World {
            mut net,
            lot,
            road,
            deliver,
            ..
        } = world(inside, vec![park], vec![with()]).unwrap();
        let error = net.try_put(lot, with()).unwrap_err();
        assert!(refused_by(&error, "Wash"), "{error}");
        let firing = net
            .fire_with(deliver, Launch::WAIT)
            .unwrap()
            .expect("named");
        let failed = failure(&firing);
        assert_eq!(failed.kind, FailureKind::Unplaced);
        assert!(refused_by(net_error(failed), "Wash"), "{}", failed.error);
        assert_eq!((net.count(road.id()), net.count(lot.id())), (1, 0));
    }

    // What arrives: a bus where every arc declares a most there, or states a
    // removal alone, which puts none.
    for park in [
        Reach::new("Seats").at_most(1),
        Reach::new("Seats").removes_at_most_any(),
    ] {
        let Yard {
            net: inside,
            lot: yard_lot,
            ..
        } = yard(vec![with()], Some(vec![Reach::new("Seats").at_most(2)]), 0);
        let World {
            mut net,
            yard: at,
            lot,
            ..
        } = world(inside, vec![park], vec![]).unwrap();
        net.try_put(lot, with()).unwrap();
        net.subnet_scope(at, |yard| yard.try_put(yard_lot, with()))
            .unwrap()
            .unwrap();
        assert_eq!(net.count(lot.id()), 3);
    }
}

/// A marking loaded with a net at a port is asked of the arcs of the net
/// around that take from it too.
#[cfg(feature = "serde")]
#[test]
fn a_marking_loaded_with_such_a_net_at_a_port_is_refused() {
    use petritype::{Params, Templates};
    let mut templates = Templates::new();
    templates.register("Bus", |_: &Params| {
        let mut b = NetBuilder::new();
        let seats = b.place::<String>("Seats");
        b.serializable(seats);
        b.port(seats);
        b.capacity(seats, 4);
        b.build()
    });
    templates.register("Yard", |_: &Params| {
        let mut b = NetBuilder::new();
        let lot = b.place_nested::<Net>("Lot");
        b.serializable(lot);
        b.port(lot);
        b.exposed();
        b.build()
    });
    let world = |park: Reach| {
        let mut b = NetBuilder::new();
        b.templates(&templates);
        b.exposed();
        let yard = b.subnet_place("Yard", templates.build("Yard", &Params::new()).unwrap());
        let lot = b.port_of::<Net>(yard, "Lot");
        b.transition(
            "Park",
            (TakeArc::new(lot).reaching([park]).named("bus"),),
            (lot.named("bus").passing_on("bus"),),
            |bus: Lent<Net>| (bus.pass_on(),),
        );
        (b.build().unwrap(), lot)
    };
    let (mut saved, lot) = world(Reach::new("Seats").at_most(1));
    saved
        .try_put(lot, templates.build("Bus", &Params::new()).unwrap())
        .unwrap();
    let marking = saved.export_marking().unwrap();
    let (mut net, lot) = world(Reach::from("Seats"));
    match net.import_marking(&marking) {
        Err(CommandError::Net(NetError::CannotLoadSubnet { source, .. })) => {
            match source.downcast_ref::<CommandError>() {
                Some(CommandError::Net(error)) => assert!(refused_by(error, "Park"), "{error}"),
                other => panic!("a reach with no most, not {other:?}"),
            }
        }
        other => panic!("refused, not {other:?}"),
    }
    assert_eq!(net.count(lot.id()), 0);
}

/// A load is refused as any arrival is.
#[cfg(feature = "serde")]
#[test]
fn a_marking_loaded_with_such_a_net_is_refused() {
    use petritype::{Params, Templates};
    let mut templates = Templates::new();
    templates.register("Bus", |_: &Params| {
        let mut b = NetBuilder::new();
        let seats = b.place::<String>("Seats");
        b.serializable(seats);
        b.port(seats);
        b.capacity(seats, 4);
        b.build()
    });
    let yard = |reaching: bool| {
        let mut b = NetBuilder::new();
        b.templates(&templates);
        b.exposed();
        let queue = b.place::<String>("Queue");
        let stop = b.place_nested::<Net>("Stop");
        b.serializable(queue);
        b.serializable(stop);
        if reaching {
            b.transition(
                "Board",
                (
                    TakeArc::new(queue).named("rider"),
                    TakeArc::new(stop).reaching(["Seats"]).named("bus"),
                ),
                (stop.named("bus").passing_on("bus"),),
                |_: Lent<String>, bus: Lent<Net>| (bus.pass_on(),),
            );
        } else {
            b.seed(stop, [templates.build("Bus", &Params::new()).unwrap()]);
        }
        b.build().unwrap()
    };
    let marking = yard(false).export_marking().unwrap();
    let mut net = yard(true);
    match net.import_marking(&marking) {
        Err(CommandError::Net(error)) => assert!(is_no_most(&error), "{error}"),
        other => panic!("refused, not {other:?}"),
    }
    assert_eq!(net.count(net.place_named("Stop").unwrap()), 0);
}

/// The room a firing reserves in the nets of a token it takes is listed,
/// and told by its `Reserved`, after its own net's, in the order of the
/// entries of the arc's reach and then of the nets the token carries, each
/// place by its name in its net and that net's id.
#[test]
fn room_in_carried_nets_goes_by_entry_then_by_net() {
    let mut b = NetBuilder::new();
    b.exposed();
    let pairs = b.place_nested::<Pair>("Pairs");
    let done = b.place_nested::<Pair>("Done");
    let log = b.place::<u32>("Log");
    b.capacity(log, 1);
    let carried = |seats| {
        let mut b = NetBuilder::new();
        let seats_at = b.place::<String>("Seats");
        let notes = b.place::<String>("Notes");
        b.port(seats_at);
        b.port(notes);
        b.capacity(seats_at, seats);
        b.capacity(notes, 3);
        b.build().unwrap()
    };
    let (left, right) = (carried(4), carried(5));
    let (left_id, right_id) = (left.id(), right.id());
    b.seed(
        pairs,
        [Pair {
            front: left,
            back: right,
        }],
    );
    let visit = b
        .transition(
            "Visit",
            (TakeArc::new(pairs)
                .reaching([
                    Reach::new("Seats").at_most(1),
                    Reach::new("Notes").at_most(2),
                ])
                .named("pair"),),
            (
                log.named("log").at_most(1),
                done.named("done").passing_on("pair"),
            ),
            |pair: Lent<Pair>| (None::<u32>, pair.pass_on()),
        )
        .waits_for_launch()
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    net.fire(visit).unwrap().expect("reserved");
    let told =
        |room: &[petritype::RoomReserved]| -> Vec<(String, u32, Option<petritype::NetId>, usize)> {
            room.iter()
                .map(|each| (each.name.clone(), each.room, each.net, each.path.len()))
                .collect()
        };
    let expected = vec![
        ("Log".to_owned(), 1, None, 0),
        ("Seats".to_owned(), 1, Some(left_id), 1),
        ("Seats".to_owned(), 1, Some(right_id), 1),
        ("Notes".to_owned(), 2, Some(left_id), 1),
        ("Notes".to_owned(), 2, Some(right_id), 1),
    ];
    assert_eq!(told(&net.firings_reserved()[0].room_reserved), expected);
    let reserved: Vec<_> = net
        .drain_events()
        .filter_map(|event| match event {
            Event::Reserved { room_reserved, .. } => Some(told(&room_reserved)),
            _ => None,
        })
        .collect();
    assert_eq!(reserved, [expected]);
}
