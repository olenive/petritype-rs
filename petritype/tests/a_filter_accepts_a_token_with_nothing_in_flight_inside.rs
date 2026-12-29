//! The standard filter `Filter::nothing_in_flight_inside` (`rules/arcs.md`
//! 12): an arc takes only a token none of whose nets has a firing in
//! flight, at any depth, so that a transition that only passes its tokens on
//! waits for the work inside. Its transition's status names the firing
//! waited for. It is refused where a place holds no nets, and in a query. No
//! test sleeps: functions wait at gates.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use petritype::drivers::{self, Limits, Mode};
use petritype::{
    BuildError, Filter, FilterRefusal, Firing, Guard, HolderState, InhibitorArc, Lent, Net,
    NetBuilder, NetError, NotEnabledReason, Outcome, PathStep, PlaceId, PlaceRef, Query, ReadArc,
    ResetArc, Stepping, SurveyArc, TakeArc, TransitionBuilder, TransitionStatus, WorkInside,
};

use crate::support;
use support::gate::{Gate, Returns, patiently};

fn nothing() -> Filter {
    Filter::nothing_in_flight_inside()
}

/// A net whose `Load` takes from `Ask`, holding `asks`, passes `gate` and
/// puts what it took into `Data`.
fn player_with(gate: &Gate, asks: &[u32], declare: impl FnOnce(&mut TransitionBuilder<'_>)) -> Net {
    let mut b = NetBuilder::new();
    let ask = b.place::<u32>("Ask");
    let data = b.place::<u32>("Data");
    b.port(ask);
    b.seed(ask, asks.iter().copied());
    let gate = gate.clone();
    let mut load = b.transition(
        "Load",
        (TakeArc::new(ask).named("x"),),
        (data.named("y"),),
        move |x: Lent<u32>| {
            gate.pass();
            (*x,)
        },
    );
    declare(&mut load);
    b.build().unwrap()
}

fn player(gate: &Gate) -> Net {
    player_with(gate, &[1], |_| {})
}

/// `inner`, `depth` levels inside the net this gives, each in `Seats`.
fn deeper(inner: Net, depth: usize) -> Net {
    (0..depth).fold(inner, |inner, _| {
        let mut b = NetBuilder::new();
        let seats = b.place_nested::<Net>("Seats");
        b.port(seats);
        b.seed(seats, [inner]);
        b.build().unwrap()
    })
}

#[derive(Clone, Copy)]
struct Places {
    waiting: PlaceRef<Net>,
    lobby: PlaceRef<Net>,
    out: PlaceRef<u32>,
}

/// A net where the players wait, with a lobby, both passive.
fn hall(players: Vec<Net>, declare: impl FnOnce(&mut NetBuilder, Places)) -> Net {
    let mut b = NetBuilder::new();
    b.exposed();
    let places = Places {
        waiting: b.place_nested::<Net>("Waiting"),
        lobby: b.place_nested::<Net>("Lobby"),
        out: b.place::<u32>("Out"),
    };
    b.stepping(places.waiting, Stepping::Passive);
    b.stepping(places.lobby, Stepping::Passive);
    b.seed(places.waiting, players);
    declare(&mut b, places);
    b.build().unwrap()
}

/// `Assign`, inline, whose arc has `filter`.
fn assign(b: &mut NetBuilder, places: Places, filter: Filter) {
    b.transition(
        "Assign",
        (TakeArc::new(places.waiting).filter(filter).named("x"),),
        (places.lobby.named("q").passing_on("x"),),
        |x: Lent<Net>| (x.pass_on(),),
    )
    .inline();
}

fn place(net: &Net, name: &str) -> PlaceId {
    net.place_named(name).unwrap()
}

/// Calls `f` with the net that token `nth` of `place` carries, or, with more
/// names, the one down that way by first tokens.
fn at<R>(net: &mut Net, (name, nth): (&str, usize), f: impl FnOnce(&mut Net) -> R) -> R {
    let at_place = place(net, name);
    let token = net.tokens(at_place).nth(nth).expect("a token").0;
    net.nested_scope(at_place, token, |nets| f(nets[0].1))
        .unwrap()
}

fn down<R>(net: &mut Net, depth: usize, f: impl FnOnce(&mut Net) -> R) -> R {
    match depth {
        0 => f(net),
        _ => at(net, ("Seats", 0), |inner| down(inner, depth - 1, f)),
    }
}

fn try_fire(net: &mut Net, name: &str) -> Result<Firing, NetError> {
    let transition = net.transition_named(name).unwrap();
    net.fire(transition).map(|fired| fired.expect("named"))
}

fn fire(net: &mut Net, name: &str) -> Firing {
    try_fire(net, name).unwrap()
}

fn landed(firing: &Firing) -> bool {
    firing.outcome().is_some_and(Outcome::landed)
}

/// `Load` launched in the net of token `nth` of `Waiting`.
fn load(net: &mut Net, nth: usize) -> Firing {
    at(net, ("Waiting", nth), |player| fire(player, "Load"))
}

fn status(net: &Net, name: &str) -> TransitionStatus {
    let transition = net.transition_named(name).unwrap();
    let status = net.transition_status(transition).unwrap();
    let all = net.transition_statuses();
    assert_eq!(all[transition.index() as usize], status, "{name}");
    status
}

fn waited(net: &Net, name: &str) -> Option<WorkInside> {
    status(net, name).waiting_for_work_inside
}

#[test]
fn the_transition_waits_for_the_work_inside_and_its_status_names_the_firing() {
    for depth in [0, 1, 2] {
        let gate = Gate::new();
        let mut net = hall(vec![deeper(player(&gate), depth)], |b, places| {
            assign(b, places, nothing());
        });
        let returns = Returns::of(&mut net);
        let carrier = net.tokens(place(&net, "Waiting")).next().unwrap().0;
        let loading = at(&mut net, ("Waiting", 0), |carried| {
            down(carried, depth, |player| fire(player, "Load"))
        });
        let told = status(&net, "Assign");
        assert!(!told.enabled && !told.firable && !told.waiting_for_free_token);
        assert_eq!(told.held_back, None);
        let work = told.waiting_for_work_inside.expect("it waits for Load");
        assert_eq!(
            (work.arc.as_str(), work.token.name.as_str(), work.token.id),
            ("x", "Waiting", carrier)
        );
        let holder = &work.holder;
        assert_eq!(
            (holder.firing, holder.name.as_str(), holder.state),
            (loading.id(), "Load", HolderState::InFlight)
        );
        let way = holder.path.as_ref().unwrap();
        assert_eq!(way.len(), depth + 1);
        assert_eq!(
            way[0],
            PathStep::Token {
                place: place(&net, "Waiting"),
                token: carrier,
                net: String::new()
            }
        );
        assert_eq!(net.fire(None).unwrap(), None);
        let (mut names, mut net_of) = (Vec::new(), &net);
        for step in way {
            let PathStep::Token { place, token, .. } = step else {
                panic!("{step:?}");
            };
            net_of = net_of.nested(*place, *token).unwrap()[0].1;
            names.push(net_of.id());
        }
        let (last, first) = (names[depth], names[0]);
        let inside = match depth {
            0 => String::new(),
            _ => format!(", a net inside net \"{first:?}\""),
        };
        let refused = try_fire(&mut net, "Assign").unwrap_err();
        assert!(
            matches!(&refused, NetError::NotEnabled { reason, .. }
                if matches!(&**reason, NotEnabledReason::WorkInside { work: named, .. }
                    if **named == work)),
            "{refused:?}"
        );
        assert_eq!(
            refused.to_string(),
            format!(
                "transition \"Assign\" is not enabled: it waits for work inside a token to end: a \
                 firing of transition \"Load\" is in flight in net \"{last:?}\"{inside}, which \
                 token {} at place \"Waiting\" carries, until it lands",
                carrier.get()
            )
        );
        gate.open();
        returns.next();
        net.catch_up().unwrap();
        assert!(landed(&loading));
        let told = status(&net, "Assign");
        assert_eq!(told.enabling_degree, 1);
        assert_eq!(told.waiting_for_work_inside, None);
        assert!(landed(&fire(&mut net, "Assign")));
    }
}

#[test]
fn a_token_refused_is_passed_over_and_the_next_is_taken() {
    let gate = Gate::new();
    let mut net = hall(vec![player(&gate), player(&gate)], |b, places| {
        assign(b, places, nothing());
    });
    let older = net.tokens(place(&net, "Waiting")).next().unwrap().0;
    load(&mut net, 0);
    let told = status(&net, "Assign");
    assert_eq!(told.enabling_degree, 1);
    assert_eq!(told.waiting_for_work_inside, None);
    fire(&mut net, "Assign");
    assert_eq!(net.count(place(&net, "Lobby")), 1);
    assert_eq!(net.tokens(place(&net, "Waiting")).next().unwrap().0, older);
    assert!(waited(&net, "Assign").is_some());
    gate.open();
}

#[test]
fn of_two_tokens_refused_the_first_is_named() {
    let gate = Gate::new();
    let mut net = hall(vec![player(&gate), player(&gate)], |b, places| {
        assign(b, places, nothing());
    });
    let first = net.tokens(place(&net, "Waiting")).next().unwrap().0;
    load(&mut net, 1);
    load(&mut net, 0);
    assert_eq!(waited(&net, "Assign").unwrap().token.id, first);
    gate.open();
}

#[test]
fn a_firing_reserved_or_between_tries_is_not_counted() {
    for reserved in [true, false] {
        let gate = Gate::opened();
        let carried = if reserved {
            player_with(&gate, &[1], |load| {
                load.waits_for_launch();
            })
        } else {
            let mut b = NetBuilder::new();
            let ask = b.place::<u32>("Ask");
            b.seed(ask, [1]);
            b.transition(
                "Load",
                (TakeArc::new(ask).named("x"),),
                (),
                |_: Lent<u32>| Err::<(), _>(std::io::Error::other("no")),
            )
            .tries(2)
            .inline();
            b.build().unwrap()
        };
        let mut net = hall(vec![carried], |b, places| {
            assign(b, places, nothing());
        });
        let firing = load(&mut net, 0);
        assert!(firing.is_reserved() || firing.is_between_tries());
        assert_eq!(status(&net, "Assign").enabling_degree, 1);
        assert!(landed(&fire(&mut net, "Assign")));
    }
}

/// Both nets are at work, and the first has no more to load: the second is
/// waited for.
#[test]
fn joined_with_a_key_only_a_token_the_other_filter_accepts_is_waited_for() {
    let one = || Filter::equal("asks", 1);
    let joins = [
        Filter::all_of([nothing(), one()]),
        Filter::all_of([Filter::all_of([one(), nothing()])]),
    ];
    for join in joins {
        let gate = Gate::new();
        let players = vec![player(&gate), player_with(&gate, &[1, 2], |_| {})];
        let mut net = hall(players, |b, places| {
            b.key(places.waiting, "asks", |net: &Net| {
                net.count(net.place_named("Ask").unwrap()) as i64
            });
            assign(b, places, join.clone());
        });
        let returns = Returns::of(&mut net);
        load(&mut net, 0);
        load(&mut net, 1);
        let second = net.tokens(place(&net, "Waiting")).nth(1).unwrap().0;
        assert_eq!(waited(&net, "Assign").unwrap().token.id, second);
        gate.open();
        returns.take(2);
        net.catch_up().unwrap();
        fire(&mut net, "Assign");
        assert_eq!(net.count(place(&net, "Waiting")), 1);
        assert_eq!(
            at(&mut net, ("Lobby", 0), |net| net.count(place(net, "Data"))),
            1
        );
        assert_eq!(
            at(&mut net, ("Lobby", 0), |net| net.count(place(net, "Ask"))),
            1
        );
    }
}

#[test]
fn a_designer_s_filter_joined_is_asked_once_of_a_token_and_the_status_asks_no_more() {
    let gate = Gate::new();
    let (first, second) = (player(&gate), player(&gate));
    let (one, two) = (first.id(), second.id());
    let asked = Arc::new(Mutex::new(Vec::new()));
    let asks = Arc::clone(&asked);
    let known = Filter::function("known", move |net: &Net| {
        asks.lock().unwrap().push(net.id());
        net.id() == two
    });
    let mut net = hall(vec![first, second], |b, places| {
        assign(b, places, Filter::all_of([nothing(), known]));
    });
    net.check_kept_answers(false);
    load(&mut net, 0);
    load(&mut net, 1);
    asked.lock().unwrap().clear();
    let second = net.tokens(place(&net, "Waiting")).nth(1).unwrap().0;
    let assign = net.transition_named("Assign").unwrap();
    for _ in 0..2 {
        let told = net.transition_status(assign).unwrap();
        let work = told.waiting_for_work_inside.expect("the second");
        assert_eq!(work.token.id, second);
        assert_eq!(*asked.lock().unwrap(), [one, two]);
    }
    gate.open();
}

/// Where an arc before it finds nothing, the search does not come to an arc
/// with a designer's filter, which the status does not ask.
#[test]
fn a_status_asks_no_designer_s_filter_of_an_arc_the_search_did_not_come_to() {
    for designer in [false, true] {
        let gate = Gate::new();
        let asked = Arc::new(AtomicU32::new(0));
        let asks = Arc::clone(&asked);
        let filter = match designer {
            true => Filter::all_of([
                nothing(),
                Filter::function("any", move |_: &Net| {
                    asks.fetch_add(1, Ordering::SeqCst);
                    true
                }),
            ]),
            false => nothing(),
        };
        let mut net = hall(vec![player(&gate)], |b, places| {
            let go = b.place::<u32>("Go");
            b.transition(
                "Assign",
                (
                    TakeArc::new(go).named("go"),
                    TakeArc::new(places.waiting).filter(filter).named("x"),
                ),
                (places.lobby.named("q").passing_on("x"),),
                |_: Lent<u32>, x: Lent<Net>| (x.pass_on(),),
            );
        });
        load(&mut net, 0);
        assert_eq!(waited(&net, "Assign").is_some(), !designer);
        assert_eq!(asked.load(Ordering::SeqCst), 0);
        gate.open();
    }
}

#[test]
fn an_arc_of_all_takes_those_with_nothing_in_flight_and_waits_for_its_least() {
    let gate = Gate::new();
    let mut net = hall(vec![player(&gate), player(&gate)], |b, places| {
        for (name, least) in [("Take 0", 0), ("Take 1", 1)] {
            b.transition(
                name,
                (ResetArc::new(places.waiting)
                    .at_least(least)
                    .filter(nothing())
                    .named("x"),),
                (places.out.named("n"),),
                |x: Vec<Lent<Net>>| (x.len() as u32,),
            )
            .inline();
        }
    });
    load(&mut net, 0);
    assert!(landed(&fire(&mut net, "Take 1")));
    assert_eq!(net.count(place(&net, "Waiting")), 1);
    assert!(waited(&net, "Take 1").is_some());
    let told = status(&net, "Take 0");
    assert!(told.enabled);
    assert_eq!(told.waiting_for_work_inside, None);
    gate.open();
}

#[test]
fn arcs_that_read_wait_too() {
    let gate = Gate::new();
    let mut net = hall(vec![player(&gate)], |b, places| {
        b.transition(
            "Look",
            (ReadArc::new(places.waiting).filter(nothing()).named("x"),),
            (),
            |_: &Net| {},
        );
        b.transition(
            "Survey",
            (SurveyArc::new(places.waiting)
                .at_least(1)
                .filter(nothing())
                .named("x"),),
            (),
            |_: Vec<&Net>| {},
        );
    });
    load(&mut net, 0);
    for name in ["Look", "Survey"] {
        assert!(!status(&net, name).enabled, "{name}");
        assert!(waited(&net, name).is_some(), "{name}");
    }
    gate.open();
}

/// Where it is switched off, has no room for another firing, its place is
/// empty, its guard refuses the token, or the filter is an inhibitor arc's,
/// needs no token, or has accepted one.
#[test]
fn a_status_tells_nothing_where_the_transition_waits_for_nothing_inside() {
    let gate = Gate::new();
    let mut net = hall(vec![player(&gate)], |b, places| {
        assign(b, places, nothing());
        b.transition(
            "Guarded",
            (TakeArc::new(places.waiting).named("x"),),
            (),
            |_: Lent<Net>| {},
        )
        .guard(Guard::function("never", ("x",), |_: &Net| false));
        b.transition(
            "Empty",
            (TakeArc::new(places.lobby).filter(nothing()).named("x"),),
            (),
            |_: Lent<Net>| {},
        );
        let go = b.place::<u32>("Go");
        b.seed(go, [1]);
        b.transition(
            "Unless",
            (TakeArc::new(go).named("go"),),
            (),
            |_: Lent<u32>| {},
        )
        .inhibitor(
            InhibitorArc::new(places.waiting)
                .filter(nothing())
                .named("x"),
        );
        let none = b.place::<u32>("None");
        b.transition(
            "Any",
            (
                TakeArc::new(none).named("none"),
                ResetArc::new(places.waiting).filter(nothing()).named("x"),
            ),
            (),
            |_: Lent<u32>, _: Vec<Lent<Net>>| {},
        );
        b.transition(
            "Not",
            (TakeArc::new(none).named("none"),),
            (),
            |_: Lent<u32>| {},
        )
        .inhibitor(
            InhibitorArc::new(places.waiting)
                .filter(nothing())
                .named("x"),
        );
    });
    assert!(!status(&net, "Unless").enabled);
    load(&mut net, 0);
    let assign = net.transition_named("Assign").unwrap();
    net.switch_off(assign).unwrap();
    for name in ["Assign", "Guarded", "Empty", "Unless", "Any", "Not"] {
        assert_eq!(waited(&net, name), None, "{name}");
    }
    assert!(
        status(&net, "Unless").enabled,
        "it counts the tokens the filter accepts, none now"
    );
    gate.open();
}

#[test]
fn a_status_tells_nothing_of_an_arc_that_has_accepted_a_token_or_a_transition_with_no_room() {
    let (gate, held) = (Gate::new(), Gate::new());
    let mut net = hall(vec![player(&gate), player(&gate)], |b, places| {
        let none = b.place::<u32>("None");
        b.transition(
            "Accepted",
            (
                TakeArc::new(places.waiting).filter(nothing()).named("x"),
                TakeArc::new(none).named("none"),
            ),
            (),
            |_: Lent<Net>, _: Lent<u32>| {},
        );
        let held = held.clone();
        b.transition(
            "Take",
            (TakeArc::new(places.waiting).filter(nothing()).named("x"),),
            (),
            move |_: Lent<Net>| held.pass(),
        );
    });
    load(&mut net, 0);
    assert_eq!(waited(&net, "Accepted"), None);
    fire(&mut net, "Take");
    assert_eq!(
        waited(&net, "Take"),
        None,
        "one in flight is all it may have"
    );
    assert!(waited(&net, "Accepted").is_some(), "one left, at work");
    gate.open();
    held.open();
}

#[test]
fn it_holds_no_net_still() {
    let gate = Gate::new();
    let carried = player_with(&gate, &[1, 2], |load| {
        load.auto_concurrency(2);
    });
    let mut net = hall(vec![carried], |b, places| {
        assign(b, places, nothing());
    });
    load(&mut net, 0);
    assert_eq!(net.step().unwrap(), []);
    load(&mut net, 0);
    gate.open();
}

#[test]
fn a_run_moves_the_token_once_the_work_inside_has_landed() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let mut net = hall(vec![player(&Gate::opened())], |b, places| {
            b.stepping(places.waiting, Stepping::InnerFirst);
            assign(b, places, nothing());
        });
        patiently("the run", &mut net, move |net| {
            drivers::run(net, mode, Limits::default())
        })
        .unwrap();
        assert_eq!(net.count(place(&net, "Lobby")), 1, "{mode:?}");
        let data = at(&mut net, ("Lobby", 0), |net| net.count(place(net, "Data")));
        assert_eq!(data, 1, "{mode:?}");
    }
}

#[test]
fn at_a_port_the_status_names_the_token_by_the_pair() {
    let gate = Gate::new();
    let mut room = NetBuilder::new();
    room.exposed();
    let door = room.place_nested::<Net>("Door");
    room.port(door);
    room.stepping(door, Stepping::Passive);
    room.seed(door, [player(&gate)]);
    let mut b = NetBuilder::new();
    b.exposed();
    let room = b.subnet_place("Room", room.build().unwrap());
    let window = b.port_of::<Net>(room, "Door");
    let lobby = b.place_nested::<Net>("Lobby");
    b.transition(
        "Assign",
        (TakeArc::new(window).filter(nothing()).named("x"),),
        (lobby.named("q").passing_on("x"),),
        |x: Lent<Net>| (x.pass_on(),),
    );
    let mut net = b.build().unwrap();
    net.subnet_scope(room.id(), |room| {
        at(room, ("Door", 0), |player| fire(player, "Load"));
    })
    .unwrap();
    let work = waited(&net, "Assign").unwrap();
    assert_eq!(
        (
            work.token.place,
            work.token.name.as_str(),
            work.token.subnet.as_deref()
        ),
        (window.id(), "Door", Some("Room"))
    );
    let way = work.holder.path.unwrap();
    assert_eq!(way.len(), 2);
    assert_eq!(way[0], PathStep::Subnet { place: room.id() });
    assert_eq!(way[1].place(), door.id());
    let refused = try_fire(&mut net, "Assign").unwrap_err().to_string();
    assert!(
        refused.contains("at port \"Door\" of subnet place \"Room\" carries"),
        "{refused}"
    );
    gate.open();
}

#[test]
fn it_is_refused_at_a_place_that_holds_no_nets() {
    let present = || Filter::present("zone");
    for filter in [nothing(), Filter::all_of([present(), nothing()])] {
        let mut b = NetBuilder::new();
        let numbers = b.place::<u32>("In");
        b.key(numbers, "zone", |n: &u32| *n);
        b.transition(
            "Go",
            (TakeArc::new(numbers).filter(filter).named("x"),),
            (),
            |_: Lent<u32>| {},
        );
        let refused = b.build().unwrap_err();
        assert!(
            matches!(&refused, BuildError::FilterRefused { refusal, .. }
                if matches!(&**refusal, FilterRefusal::HoldsNoNets { place } if place == "In")),
            "{refused:?}"
        );
        assert!(
            refused.to_string().contains(
                "filter \"nothing_in_flight_inside\" asks of the nets a token carries, and \"In\" \
                 holds no nets"
            ),
            "{refused}"
        );
    }
}

#[test]
fn a_query_does_not_take_it() {
    let net = hall(vec![player(&Gate::opened())], |_, _| {});
    for filter in [nothing(), Filter::all_of([Filter::all_of([nothing()])])] {
        let query = Query::from(filter);
        let refused = net.query(&query).unwrap_err();
        assert!(matches!(&refused, NetError::FilterRefused(refusal)
            if **refusal == FilterRefusal::NothingInFlightInsideInAQuery));
        assert_eq!(
            refused.to_string(),
            "the filter \"nothing_in_flight_inside\" is for an arc, whose transition waits for \
             work inside a token to end; it has no meaning in a query"
        );
        assert!(net.check_query(&query).is_err());
    }
}

/// The token an arc with the filter would choose, asked of the net alone.
#[test]
fn the_first_match_passes_over_a_token_at_work() {
    let gate = Gate::new();
    let mut net = hall(vec![player(&gate), player(&gate)], |_, _| {});
    let waiting = place(&net, "Waiting");
    let tokens: Vec<_> = net.tokens(waiting).map(|(token, _)| token).collect();
    assert_eq!(
        net.first_match(waiting, &nothing()).unwrap(),
        Some(tokens[0])
    );
    load(&mut net, 0);
    assert_eq!(
        net.first_match(waiting, &nothing()).unwrap(),
        Some(tokens[1])
    );
    load(&mut net, 1);
    assert_eq!(net.first_match(waiting, &nothing()).unwrap(), None);
    gate.open();
}

#[test]
fn it_is_a_standard_filter_with_no_members() {
    assert!(nothing().is_standard());
    assert_eq!(nothing().name(), "nothing_in_flight_inside");
    assert_eq!(nothing(), nothing());
    assert_ne!(nothing(), Filter::present("zone"));
    #[cfg(feature = "serde")]
    assert_eq!(
        serde_json::to_value(nothing()).unwrap(),
        serde_json::json!({"function": "nothing_in_flight_inside"})
    );
    let mut b = NetBuilder::new();
    let players = b.place_nested::<Net>("Players");
    let taken = Filter::function("nothing_in_flight_inside", |_: &Net| true);
    b.transition(
        "Go",
        (TakeArc::new(players).filter(taken).named("x"),),
        (),
        |_: Lent<Net>| {},
    );
    assert!(b.build().is_err(), "the name is the standard filter's");
}
