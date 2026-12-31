//! The key `completed` against a plain reckoning (`rules/nets-inside-nets.md` 25): a
//! random van, two places, a port of its trailer and a tank, with one to three random
//! criteria, over random stories of writes, firings held under way in each of the
//! three ways, landings and cancels, and a reserved firing of the depot that took the
//! van and may put into it. The reckoning keeps what each firing took by itself and
//! goes by the rule alone: no kept answer, no early end.

use petritype::control::Value;
use petritype::{
    Clock, Filter, Firing, Lent, Net, NetBuilder, PlaceRef, QuantityRef, Query, Reach, TakeArc,
    Timing,
};
use proptest::prelude::*;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

/// A token: whether it is marked, which is all that a filter reads.
type Marked = bool;

/// The places that tokens stand in: two of the van's and the trailer's port.
const PLACES: usize = 3;

/// What a job puts where, beyond the token it takes.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Puts {
    /// At most so many new ones.
    New(u32),
    /// The token it took, passed on.
    Same,
    Any,
}

/// A transition of the van: it takes a token of `takes`, puts into `puts.0`, and moves
/// `litres`, taken where negative, in the tank.
#[derive(Debug, Clone)]
struct Job {
    takes: usize,
    puts: Option<(usize, Puts)>,
    litres: i64,
    way: Way,
}

/// How a firing of it stays under way.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Way {
    Reserved,
    InFlight,
    BetweenTries,
}

#[derive(Debug, Clone)]
struct Goal {
    /// One of [`PLACES`], or past them the tank.
    on: usize,
    least: Option<u32>,
    most: Option<u32>,
    filtered: bool,
}

#[derive(Debug, Clone)]
enum Act {
    Put(usize, Marked),
    Remove(usize, usize),
    Litres(i64),
    Begin(usize),
    /// The nth firing under way lands, or is cancelled.
    End(usize, bool),
    /// A firing of the depot takes the van and may put into its first place as many as
    /// that one of [`LOADS`] says, and removes so many.
    Load(usize, u32),
}

fn puts() -> impl Strategy<Value = Puts> {
    prop_oneof![
        3 => (0_u32..3).prop_map(Puts::New),
        2 => Just(Puts::Same),
        1 => Just(Puts::Any),
    ]
}

fn job() -> impl Strategy<Value = Job> {
    (
        0..PLACES,
        proptest::option::of((0..PLACES, puts())),
        -3_i64..4,
        prop_oneof![
            Just(Way::Reserved),
            Just(Way::InFlight),
            Just(Way::BetweenTries)
        ],
    )
        .prop_map(|(takes, puts, litres, way)| Job {
            takes,
            puts,
            litres,
            way,
        })
}

fn goal() -> impl Strategy<Value = Goal> {
    (0..=PLACES, 0_u32..4, 0_u32..5, 0_usize..3, any::<bool>()).prop_map(
        |(on, least, above, limits, filtered)| Goal {
            on,
            least: (limits != 1).then_some(least),
            most: (limits != 0).then_some(if limits == 1 { above } else { least + above }),
            filtered: filtered && on < PLACES,
        },
    )
}

fn act() -> impl Strategy<Value = Act> {
    prop_oneof![
        4 => (0..PLACES, any::<bool>()).prop_map(|(on, marked)| Act::Put(on, marked)),
        1 => (0..PLACES, 0_usize..4).prop_map(|(on, nth)| Act::Remove(on, nth)),
        1 => (0_i64..9).prop_map(Act::Litres),
        4 => (0_usize..4).prop_map(Act::Begin),
        3 => (0_usize..4, any::<bool>()).prop_map(|(nth, lands)| Act::End(nth, lands)),
        1 => (0..LOADS.len(), 0_u32..2).prop_map(|(most, least)| Act::Load(most, least)),
    ]
}

/// A van, with the handles of its places by their number.
struct Van {
    net: Net,
    places: [PlaceRef<Marked>; PLACES],
    tank: QuantityRef<i64>,
    /// For each job, what lets one function of it go on; all go on once it is dropped.
    gates: Vec<Sender<()>>,
}

fn clock() -> Clock {
    let nine = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    Clock::simulated(nine).rate(0.0)
}

fn van(jobs: &[Job], goals: &[Goal], tokens: &[(usize, Marked)]) -> Van {
    let mut t = NetBuilder::new();
    let hold = t.place::<Marked>("Hold");
    t.port(hold);
    t.key(hold, "marked", |marked: &Marked| *marked);
    let trailer = t.build().unwrap();
    let mut b = NetBuilder::new();
    b.clock(clock());
    b.exposed();
    let [first, second] = ["First", "Second"].map(|name| {
        let place = b.place::<Marked>(name);
        b.key(place, "marked", |marked: &Marked| *marked);
        place
    });
    let trailer = b.subnet_place("Trailer", trailer);
    let hold = b.port_of::<Marked>(trailer, "Hold");
    let places = [first, second, hold];
    let tank = b.quantitative_place::<i64>("Tank");
    b.seed_amount(tank, 5);
    let mut gates = Vec::new();
    for (index, job) in jobs.iter().enumerate() {
        let (gate, open) = channel::<()>();
        gates.push(gate);
        let (way, open) = (job.way, Mutex::new(open));
        // The firings that have failed their first try, by turns: each try after one
        // that failed is made for one of them.
        let failing = AtomicBool::new(true);
        let first_try = move || match way {
            Way::Reserved => Ok(()),
            Way::InFlight => {
                let _ = open.lock().unwrap().recv();
                Ok(())
            }
            Way::BetweenTries if failing.load(Ordering::Relaxed) => {
                failing.store(false, Ordering::Relaxed);
                Err(std::io::Error::other("the first try fails"))
            }
            Way::BetweenTries => {
                failing.store(true, Ordering::Relaxed);
                Ok(())
            }
        };
        let name = format!("job {index}");
        let take = (TakeArc::new(places[job.takes]).named("token"),);
        let mut transition = match job.puts {
            None => b.transition(name, take, (), move |_: Lent<Marked>| first_try()),
            Some((to, Puts::Same)) => b.transition(
                name,
                take,
                (places[to].named("out").passing_on("token"),),
                move |token: Lent<Marked>| {
                    first_try()?;
                    Ok::<_, std::io::Error>((token.pass_on(),))
                },
            ),
            Some((to, puts)) => {
                let out = places[to].named("out").at_least(0);
                let (out, count) = match puts {
                    Puts::New(most) => (out.at_most(most.max(1)), most),
                    _ => (out.at_most_any(), 2),
                };
                let made = move |_: Lent<Marked>| {
                    first_try()?;
                    Ok::<_, std::io::Error>((vec![true; count as usize],))
                };
                b.transition(name, take, (out,), made)
            }
        };
        if job.litres != 0 {
            let arc = if job.litres < 0 {
                tank.take(-job.litres).named("litres")
            } else {
                tank.put(job.litres).named("litres")
            };
            transition.amount_arc(arc);
        }
        match job.way {
            Way::Reserved => {
                transition.inline().auto_concurrency(4).waits_for_launch();
            }
            Way::InFlight => {}
            Way::BetweenTries => {
                transition
                    .inline()
                    .tries(2)
                    .wait_between_tries(Timing::after(Duration::from_secs(60)));
            }
        }
    }
    for goal in goals {
        if goal.on == PLACES {
            let mut criterion = b.completion_criterion(tank);
            if let Some(least) = goal.least {
                criterion = criterion.at_least(least.into());
            }
            if let Some(most) = goal.most {
                criterion.at_most(most.into());
            }
            continue;
        }
        let mut criterion = b.completion_criterion(places[goal.on]);
        if let Some(least) = goal.least {
            criterion = criterion.at_least(least);
        }
        if let Some(most) = goal.most {
            criterion = criterion.at_most(most);
        }
        if goal.filtered {
            criterion.filter(Filter::equal("marked", true));
        }
    }
    let mut net = b.build().unwrap();
    for &(on, marked) in tokens {
        net.put(places[on], marked);
    }
    Van {
        net,
        places,
        tank,
        gates,
    }
}

/// A firing under way, as the reckoning keeps it.
struct UnderWay<'j> {
    firing: Firing,
    job: &'j Job,
    /// The token it took, marked or not.
    took: Marked,
}

/// What the rule says of `goals`, from what is present and what each firing has.
/// `loaded` is what a firing of the depot may put into the first place and the least
/// that it removes there.
fn reckoned(
    present: &[Vec<Marked>; PLACES],
    litres: i64,
    under_way: &[UnderWay<'_>],
    goals: &[Goal],
    loaded: Option<(Option<u32>, u32)>,
) -> bool {
    goals.iter().all(|goal| {
        let (least, most) = (goal.least.map(i64::from), goal.most.map(i64::from));
        if goal.on == PLACES {
            let of = |sign: i64| {
                let each = under_way.iter().map(move |each| sign * each.job.litres);
                each.filter(|litres| *litres > 0).sum::<i64>()
            };
            let here = litres - of(-1);
            return least.is_none_or(|least| here >= least)
                && most.is_none_or(|most| here + of(-1) + of(1) <= most);
        }
        if !goal.filtered {
            return holds(present, under_way, goal, loaded, false);
        }
        // The filter accepts no more tokens than there can be: of what is bounded so,
        // it is asked for the least alone.
        let few = Goal {
            least: None,
            ..goal.clone()
        };
        if holds(present, under_way, &few, loaded, false) {
            let enough = Goal {
                most: None,
                ..goal.clone()
            };
            return holds(present, under_way, &enough, loaded, true);
        }
        holds(present, under_way, goal, loaded, true)
    })
}

/// Whether `goal`, on a place of tokens, is met, counting only the marked ones where
/// `filtered`.
fn holds(
    present: &[Vec<Marked>; PLACES],
    under_way: &[UnderWay<'_>],
    goal: &Goal,
    loaded: Option<(Option<u32>, u32)>,
    filtered: bool,
) -> bool {
    let (least, most) = (goal.least.map(i64::from), goal.most.map(i64::from));
    let counts = |marked: &Marked| !filtered || *marked;
    let here = present[goal.on]
        .iter()
        .filter(|marked| counts(marked))
        .count() as i64;
    if least.is_some_and(|least| here < least) {
        return false;
    }
    let Some(most) = most else {
        return true;
    };
    let mut all = here;
    for each in under_way {
        let took = i64::from(each.job.takes == goal.on && counts(&each.took));
        let puts = match each.job.puts {
            Some((to, puts)) if to == goal.on => match puts {
                Puts::Any => return false,
                Puts::New(count) => i64::from(count.max(1)),
                // The same token back, or one from elsewhere.
                Puts::Same if each.job.takes == goal.on => took,
                Puts::Same => 1,
            },
            _ => 0,
        };
        all += took.max(puts);
    }
    if let Some((puts, removes)) = loaded.filter(|_| goal.on == 0) {
        let Some(puts) = puts else {
            return false;
        };
        // What is removed may be a token that the filter refuses.
        let gives_back = if filtered { 0 } else { i64::from(removes) };
        all += (i64::from(puts) - gives_back).max(0);
    }
    all <= most
}

/// A depot with `van`, and a `Load` for each reach that a story asks for, which waits
/// for its launch.
fn depot(van: Net) -> Net {
    let mut b = NetBuilder::new();
    b.clock(clock());
    b.exposed();
    let vans = b.place_nested::<Net>("Vans");
    for most in LOADS {
        for removes in 0..2 {
            let reach = Reach::new("First").at_least(0);
            let mut reach = match most {
                Some(most) => reach.at_most(most),
                None => reach.at_most_any(),
            };
            if removes > 0 {
                reach = reach.removes(removes);
            }
            b.transition(
                format!("Load {most:?} {removes}"),
                (TakeArc::new(vans).reaching([reach]).named("van"),),
                (vans.named("van").passing_on("van"),),
                |van: Lent<Net>| (van.pass_on(),),
            )
            .inline()
            .waits_for_launch();
        }
    }
    b.seed(vans, [van]);
    b.build().unwrap()
}

/// What a `Load` may put into the van's first place at most.
const LOADS: [Option<u32>; 3] = [Some(1), Some(2), None];

fn story(
    jobs: Vec<Job>,
    goals: Vec<Goal>,
    tokens: Vec<(usize, Marked)>,
    acts: Vec<Act>,
) -> Result<(), TestCaseError> {
    let Van {
        net,
        places,
        tank,
        gates,
    } = van(&jobs, &goals, &tokens);
    let mut depot = depot(net);
    let vans = depot.place_named("Vans").unwrap();
    let token = depot.tokens(vans).next().unwrap().0;
    let mut under_way: Vec<UnderWay<'_>> = Vec::new();
    let within = |depot: &mut Net, act: &mut dyn FnMut(&mut Net)| {
        depot
            .nested_scope(vans, token, |nets| act(nets[0].1))
            .unwrap();
    };
    for act in std::iter::once(Act::Remove(0, usize::MAX)).chain(acts) {
        let mut loaded = None;
        match act {
            // Refused at the trailer's port while a firing holds that.
            Act::Put(on, marked) => within(&mut depot, &mut |net| {
                let _ = net.try_put(places[on], marked);
            }),
            Act::Remove(on, nth) => within(&mut depot, &mut |net| {
                let on = places[on].id();
                let found = net.tokens(on).nth(nth).map(|(id, _)| id);
                if let Some(token) = found {
                    let _ = net.remove(on, token);
                }
            }),
            Act::Litres(litres) => within(&mut depot, &mut |net| {
                // Refused where that is less than the place may hold, say.
                let _ = net.set_amount(tank, litres);
            }),
            Act::Begin(index) => {
                let index = index % jobs.len();
                let job = &jobs[index];
                within(&mut depot, &mut |net| {
                    let transition = net.transition_named(&format!("job {index}")).unwrap();
                    let first = net.tokens(places[job.takes].id()).next();
                    let took = first.map(|(_, token)| *token.downcast_ref::<Marked>().unwrap());
                    if let Ok(Some(firing)) = net.fire(transition)
                        && firing.outcome().is_none()
                    {
                        let took = took.expect("it took the first token");
                        under_way.push(UnderWay { firing, job, took });
                    }
                });
            }
            Act::End(nth, lands) => {
                if nth < under_way.len() {
                    let UnderWay { firing, job, .. } = &under_way[nth];
                    match job.way {
                        Way::InFlight => {
                            let index = jobs.iter().position(|each| std::ptr::eq(each, *job));
                            gates[index.unwrap()].send(()).unwrap();
                            depot.wait(std::slice::from_ref(firing)).unwrap();
                        }
                        // Every try due then is launched.
                        Way::BetweenTries if lands => drop(depot.advance().unwrap()),
                        way => within(&mut depot, &mut |net| {
                            if lands && way == Way::Reserved {
                                net.launch(firing.id(), Value::None).unwrap();
                            } else {
                                net.cancel(firing.id()).unwrap();
                            }
                        }),
                    }
                    depot.catch_up().unwrap();
                    under_way.retain(|each| each.firing.outcome().is_none());
                }
            }
            Act::Load(most, removes) => {
                let most = LOADS[most % LOADS.len()];
                let load = depot.transition_named(&format!("Load {most:?} {removes}"));
                // Not enabled where the place has none that it could remove.
                if let Ok(Some(firing)) = depot.fire(load.unwrap()) {
                    let taken = depot.taken_token(vans, token).unwrap();
                    let said = taken.nested().unwrap()[0].1.completed();
                    depot.cancel(firing.id()).unwrap();
                    loaded = Some((said, (most, removes)));
                }
            }
        }
        let nets = depot.nested(vans, token).unwrap();
        let net = nets[0].1;
        let marks = |on: usize| -> Vec<Marked> {
            let tokens = net.tokens(places[on].id());
            tokens
                .map(|(_, token)| *token.downcast_ref::<Marked>().unwrap())
                .collect()
        };
        let present = [marks(0), marks(1), marks(2)];
        let level = net.level(tank);
        let litres = level.amount + level.out;
        let expected = reckoned(&present, litres, &under_way, &goals, None);
        prop_assert_eq!(
            net.completed(),
            Some(expected),
            "{:?} {:?}",
            present,
            litres
        );
        let query = Query::from(Filter::equal("completed", true));
        prop_assert_eq!(depot.matches(&query, vans, token).unwrap(), expected);
        if let Some((said, reach)) = loaded {
            let expected = reckoned(&present, litres, &under_way, &goals, Some(reach));
            prop_assert_eq!(said, Some(expected), "loaded {:?} {:?}", reach, present);
        }
    }
    Ok(())
}

proptest! {
    #[test]
    fn the_key_completed_agrees_with_a_plain_reckoning(
        jobs in proptest::collection::vec(job(), 4),
        goals in proptest::collection::vec(goal(), 1..4),
        tokens in proptest::collection::vec((0..PLACES, any::<bool>()), 0..6),
        acts in proptest::collection::vec(act(), 1..14),
    ) {
        story(jobs, goals, tokens, acts)?;
    }
}

/// The stories reach what they are for: criteria met and unmet, with firings of both
/// ways under way.
#[test]
fn the_reckoning_is_not_always_one_answer() {
    let counted = Arc::new(Mutex::new([0_u32; 2]));
    let seen = Arc::clone(&counted);
    let config = ProptestConfig::with_cases(200);
    let strategy = (
        goal(),
        proptest::collection::vec((0..PLACES, any::<bool>()), 0..6),
    );
    proptest::test_runner::TestRunner::new(config)
        .run(&strategy, |(goal, tokens)| {
            let van = van(&[], &[goal], &tokens);
            seen.lock().unwrap()[usize::from(van.net.completed() == Some(true))] += 1;
            Ok(())
        })
        .unwrap();
    let [no, yes] = *counted.lock().unwrap();
    assert!(no > 20 && yes > 20, "{no} {yes}");
}
