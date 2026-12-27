//! The binding a transition fires with is the first in the order
//! `rules/enabling.md` 3 states: the arcs in declaration order, each arc's
//! tokens oldest first, going back to an earlier arc's next token where a
//! later arc or the guard finds nothing, or a limit that depends on the
//! tokens chosen refuses them.
//!
//! First one net, a carrier whose reach puts as many tokens as another arc
//! takes, looked at in every way a transition is told enabled. Then a
//! fixed set of small nets that vary what can tie two arcs together, each
//! compared with a [`Plan`] of it searched in the plainest way
//! ([`Plan::first`]): every choice of the arcs of a number in turn, whole,
//! and only then what follows from it judged. The tokens chosen are
//! compared by their ids, and the enabling degree with the same search made
//! again.

use std::time::{Duration, SystemTime};

use petritype::drivers::{self, Limits, Mode};
use petritype::{
    BindingFunction, Candidates, Clock, Event, Filter, Guard, InhibitorArc, Lent, Net, NetBuilder,
    NotEnabledReason, PlaceId, PlaceRef, Reach, ReadArc, ResetArc, Stepping, SurveyArc, TakeArc,
    Timing, TokenId, TransitionId,
};

// ----- a carrier whose room another arc's number follows --------------------

/// A net whose port `Bays` has room for `room` tokens: empty, or, for no
/// room, full with one.
fn bay(room: u32) -> Net {
    let mut b = NetBuilder::new();
    let bays = b.place::<u32>("Bays");
    b.port(bays);
    b.capacity(bays, room.max(1));
    b.seed(bays, (room == 0).then_some(0));
    b.build().expect("a bay")
}

/// The room at `Bays` in the net `carrier`.
fn room_of(carrier: &Net) -> u32 {
    let bays = carrier.place_named("Bays").expect("Bays");
    carrier.holding(bays).room.expect("a capacity")
}

/// Which arcs the guard of [`loading`] names; what it asks is the same.
#[derive(Debug, Clone, Copy)]
enum Names {
    XAndXs,
    All,
}

/// A net of `T` and `Low`, and the first binding of `T` by the rules, each
/// token with its arc.
struct Loading {
    net: Net,
    t: TransitionId,
    low: TransitionId,
    first: Vec<(usize, TokenId)>,
}

/// `T` takes `x` from `X`, a carrier from `Carriers`, of room 1 and then 2,
/// and all of `Xs`, 11 and 12, at least one, as many as the carrier's room
/// allows; its guard asks that `x` be how many it takes. `Low`, of a lower
/// priority, takes nothing.
fn loading(xs: &[u32], names: Names, timing: Option<Timing>) -> Loading {
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(SystemTime::UNIX_EPOCH));
    let x = b.place::<u32>("X");
    let carriers = b.place_nested::<Net>("Carriers");
    let goods = b.place::<u32>("Xs");
    b.stepping(carriers, Stepping::Passive);
    b.seed(x, xs.iter().copied());
    b.seed(carriers, [bay(1), bay(2)]);
    b.seed(goods, [11, 12]);
    let guard = match names {
        Names::XAndXs => Guard::function("fills", ("x", "xs"), |x: &u32, xs: &[&u32]| {
            *x as usize == xs.len()
        }),
        Names::All => Guard::function(
            "fills",
            ("x", "carrier", "xs"),
            |x: &u32, _: &Net, xs: &[&u32]| *x as usize == xs.len(),
        ),
    };
    let mut t = b.transition(
        "T",
        (
            TakeArc::new(x).named("x"),
            TakeArc::new(carriers)
                .reaching([Reach::new("Bays").at_most_as_many_as("xs")])
                .named("carrier"),
            ResetArc::new(goods).at_least(1).named("xs"),
        ),
        (),
        |_: Lent<u32>, _: Lent<Net>, _: Vec<Lent<u32>>| (),
    );
    t.guard(guard).priority(1.0).inline();
    if let Some(timing) = timing {
        t.timing(timing);
    }
    let t = t.id();
    let low = b.transition("Low", (), (), || ()).inline().id();
    let mut net = b.build().expect("the net builds");
    net.record_events(true);
    let ids = |place: PlaceId| net.tokens(place).map(|(id, _)| id).collect::<Vec<_>>();
    // `x` = 2, the second carrier, and both of `Xs`.
    let two = xs.iter().position(|&x| x == 2).expect("a 2 in X");
    let first = vec![
        (0, ids(x.id())[two]),
        (1, ids(carriers.id())[1]),
        (2, ids(goods.id())[0]),
        (2, ids(goods.id())[1]),
    ];
    Loading { net, t, low, first }
}

/// The four nets of [`loading`]: with an `x` that fits the first carrier
/// beside the 2, and without.
const LOADINGS: [(&[u32], Names); 4] = [
    (&[2, 1], Names::XAndXs),
    (&[2], Names::XAndXs),
    (&[2, 1], Names::All),
    (&[2], Names::All),
];

/// The tokens the first launch of `net` took, each with its arc.
fn taken(net: &mut Net) -> Vec<(usize, TokenId)> {
    let launched = net.drain_events().find_map(|event| match event {
        Event::Launched { tokens, .. } => tokens,
        _ => None,
    });
    let tokens = launched.expect("a launch, told with its tokens");
    tokens.iter().map(|token| (token.arc, token.id)).collect()
}

/// The search goes back to the second carrier for the first `x`, where the
/// room of the first gives `xs` too few for the guard, whichever arcs the
/// guard names.
#[test]
fn a_carrier_whose_room_leaves_too_little_is_passed_for_the_next() {
    for (xs, names) in LOADINGS {
        let context = format!("{xs:?}, {names:?}");
        let Loading {
            mut net, t, first, ..
        } = loading(xs, names, None);
        let status = net.transition_status(t).expect("T");
        assert!(status.enabled && status.firable, "{context}: {status:?}");
        assert_eq!(status.enabling_degree, 1, "{context}");
        assert_eq!(status.held_back, None, "{context}");
        net.fire(t).expect("not refused");
        assert_eq!(taken(&mut net), first, "{context}");
    }
}

/// A transition with that binding is enabled in every sense (`places.md`
/// 13): it holds back a transition of lower priority, the net's own choice,
/// a step and a run launch it, and its delay runs.
#[test]
fn a_transition_with_that_binding_is_enabled_in_every_sense() {
    type Drive = fn(&mut Net);
    let drives: [(&str, Drive); 3] = [
        ("an unnamed fire", |net| {
            net.fire(None).expect("not refused").expect("T is firable");
        }),
        ("a step", |net| {
            net.step().expect("not refused");
        }),
        ("a run", |net| {
            let limits = Limits {
                stop_after_n_firings: Some(1),
                ..Limits::default()
            };
            drivers::run(net, Mode::Sequential, limits).expect("the run ends");
        }),
    ];
    for (xs, names) in LOADINGS {
        let context = format!("{xs:?}, {names:?}");
        let Loading { net, low, t, .. } = loading(xs, names, None);
        assert_eq!(net.enabled(), [t, low], "{context}");
        assert_eq!(net.firable().expect("ranked"), [t], "{context}");
        for (drive, act) in drives {
            let Loading { mut net, first, .. } = loading(xs, names, None);
            act(&mut net);
            assert_eq!(taken(&mut net), first, "{context}, {drive}");
        }
        let delay = Duration::from_secs(5);
        let Loading { net, t, .. } = loading(xs, names, Some(Timing::after(delay)));
        let status = net.transition_status(t).expect("T");
        let due = SystemTime::UNIX_EPOCH + delay;
        assert_eq!(status.due, Some(due), "{context}");
    }
}

// ----- a net as a plain search reads it --------------------------------------

/// How many tokens an arc takes or reads.
#[derive(Debug, Clone, Copy)]
enum Count {
    Number(usize),
    All { at_least: usize },
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Does {
    Take,
    Read,
    Inhibit,
}

/// The most an output arc carries, or a reach puts.
#[derive(Debug, Clone, Copy)]
enum Most {
    Number(usize),
    AsManyAs(usize),
}

/// The values a filter accepts.
type Accepts = fn(u32) -> bool;

/// What a guard answers, handed the values each arc it names chose.
type Asks = fn(&[Vec<u32>]) -> bool;

/// Which of its candidates, by their values, the arc a binding function
/// decides takes.
type Decide = fn(&[u32]) -> Option<usize>;

struct Arc {
    place: usize,
    does: Does,
    count: Count,
    accepts: Accepts,
    /// The most an arc of all takes of its own.
    at_most: Option<u32>,
    /// What its reach puts at most in the net of the token it takes, whose
    /// value is the room there.
    puts: Option<Most>,
}

/// An arc on the place at `place`, of no filter and no reach.
fn arc(place: usize, does: Does, count: Count) -> Arc {
    Arc {
        place,
        does,
        count,
        accepts: |_| true,
        at_most: None,
        puts: None,
    }
}

impl Arc {
    fn takes_all(&self) -> bool {
        self.does == Does::Take && matches!(self.count, Count::All { .. })
    }
}

/// A transition and its places as the plain search reads them.
#[derive(Default)]
struct Plan {
    /// Each place's minimum and capacity.
    limits: Vec<(usize, Option<usize>)>,
    arcs: Vec<Arc>,
    outputs: Vec<(usize, Most)>,
    /// Each guard, with the arcs it names.
    guards: Vec<(Vec<usize>, Asks)>,
    /// The arc its binding function decides.
    decides: Option<(usize, Decide)>,
}

/// A token as the plain search reads it: one set aside is as if taken by
/// an earlier firing, one in use as if read by one.
#[derive(Debug, Clone, Copy)]
struct Token {
    id: TokenId,
    value: u32,
    in_use: bool,
    aside: bool,
}

/// The tokens of each place, oldest first, and the room earlier firings
/// reserved in each.
#[derive(Debug, Clone)]
struct Marking {
    tokens: Vec<Vec<Token>>,
    reserved: Vec<usize>,
}

impl Marking {
    fn present(&self, place: usize) -> usize {
        let tokens = self.tokens[place].iter();
        tokens.filter(|token| !token.aside).count()
    }
}

/// The positions each arc chose.
type Binding = Vec<Vec<usize>>;

/// The sets of `n` of `positions`, in lexicographic order.
fn sets(positions: &[usize], n: usize) -> Vec<Vec<usize>> {
    if n == 0 {
        return vec![Vec::new()];
    }
    let mut all = Vec::new();
    for (at, &position) in positions.iter().enumerate() {
        for mut set in sets(&positions[at + 1..], n - 1) {
            set.insert(0, position);
            all.push(set);
        }
    }
    all
}

impl Plan {
    /// The first binding in the order rule 3 states: every choice of the
    /// arcs of a number the engine picks, in declaration order, each arc's
    /// tokens oldest first, and of each the binding that follows from it, if
    /// any ([`Plan::follows`]). Tokens in use count as any other with
    /// `in_use_too`.
    fn first(&self, marking: &Marking, in_use_too: bool) -> Option<Binding> {
        for (place, &(minimum, _)) in self.limits.iter().enumerate() {
            let fixed: usize = self
                .arcs
                .iter()
                .filter(|arc| arc.place == place && arc.does == Does::Take)
                .map(|arc| match arc.count {
                    Count::Number(n) => n,
                    Count::All { .. } => 0,
                })
                .sum();
            if fixed > 0 && marking.present(place) < minimum + fixed {
                return None;
            }
        }
        for arc in self.arcs.iter().filter(|arc| arc.does == Does::Inhibit) {
            let Count::Number(count) = arc.count else {
                panic!("an inhibitor arc of a number");
            };
            let found = marking.tokens[arc.place]
                .iter()
                .filter(|token| !token.aside && (arc.accepts)(token.value));
            if found.count() >= count {
                return None;
            }
        }
        let mut choices: Vec<Binding> = vec![vec![Vec::new(); self.arcs.len()]];
        for (at, arc) in self.arcs.iter().enumerate() {
            let Count::Number(number) = arc.count else {
                continue;
            };
            if arc.does == Does::Inhibit || self.decided(at) {
                continue;
            }
            let mut longer = Vec::new();
            for chosen in choices {
                let mut candidates = self.candidates(at, marking, &chosen);
                candidates.retain(|&position| {
                    let in_use = marking.tokens[arc.place][position].in_use;
                    in_use_too || arc.does == Does::Read || !in_use
                });
                for set in sets(&candidates, number) {
                    let mut chosen = chosen.clone();
                    chosen[at] = set;
                    longer.push(chosen);
                }
            }
            choices = longer;
        }
        choices
            .into_iter()
            .find_map(|chosen| self.follows(marking, chosen, in_use_too))
    }

    fn decided(&self, arc: usize) -> bool {
        self.decides.is_some_and(|(decided, _)| decided == arc)
    }

    /// The positions the arc at `at` may take beside `chosen`, in use or
    /// not: those its filter accepts, no other arc chose, and whose net has
    /// the room its reach needs, where that follows an arc of all the room
    /// for its least.
    fn candidates(&self, at: usize, marking: &Marking, chosen: &Binding) -> Vec<usize> {
        let arc = &self.arcs[at];
        let needs = match arc.puts {
            None => 0,
            Some(Most::Number(most)) => most,
            Some(Most::AsManyAs(other)) => match self.arcs[other].count {
                Count::Number(number) => number,
                Count::All { at_least } => at_least,
            },
        };
        let tokens = &marking.tokens[arc.place];
        (0..tokens.len())
            .filter(|&position| !tokens[position].aside)
            .filter(|&position| (arc.accepts)(tokens[position].value))
            .filter(|&position| tokens[position].value as usize >= needs)
            .filter(|position| {
                let mut others = self.arcs.iter().zip(chosen);
                others.all(|(other, chosen)| other.place != arc.place || !chosen.contains(position))
            })
            .collect()
    }

    /// The binding that follows from `chosen`, a choice of the engine's
    /// arcs of a number: what the binding function answers; then what each
    /// arc of all it does not decide takes, as many as its places' limits
    /// and the room of the carrier chosen allow; then what each survey arc
    /// reads. `None` where a least, a limit or a guard refuses.
    fn follows(&self, marking: &Marking, mut chosen: Binding, in_use_too: bool) -> Option<Binding> {
        if let Some((at, decide)) = self.decides {
            let tokens = &marking.tokens[self.arcs[at].place];
            let mut free = self.candidates(at, marking, &chosen);
            free.retain(|&position| !tokens[position].in_use);
            if free.is_empty() {
                return None;
            }
            let values: Vec<u32> = free.iter().map(|&at| tokens[at].value).collect();
            chosen[at] = vec![free[decide(&values)?]];
        }
        // What the arcs whose take is known by now take from a place.
        let numbers = chosen.clone();
        let known = |place: usize| -> usize {
            let arcs = self.arcs.iter().zip(&numbers);
            arcs.filter(|(arc, _)| arc.place == place && arc.does == Does::Take)
                .map(|(_, chosen)| chosen.len())
                .sum()
        };
        for (at, arc) in self.arcs.iter().enumerate() {
            let (true, Count::All { at_least }) = (arc.takes_all(), arc.count) else {
                continue;
            };
            let (minimum, _) = self.limits[arc.place];
            let mut most = marking.present(arc.place);
            if minimum > 0 {
                most = most.saturating_sub(minimum + known(arc.place));
            }
            for place in (0..self.limits.len()).filter(|&place| place != arc.place) {
                let Some(room) = self.room(marking, place) else {
                    continue;
                };
                let (mut along, mut beside) = (0, 0);
                for (_, carries) in self.outputs.iter().filter(|(into, _)| *into == place) {
                    match *carries {
                        Most::AsManyAs(other) if other == at => along += 1,
                        Most::AsManyAs(other) => beside += numbers[other].len(),
                        Most::Number(number) => beside += number,
                    }
                }
                let shared = (room + known(place)).saturating_sub(beside);
                most = most.min(shared.checked_div(along).unwrap_or(usize::MAX));
            }
            for (carrier, reaching) in self.arcs.iter().enumerate() {
                if matches!(reaching.puts, Some(Most::AsManyAs(other)) if other == at) {
                    let room = marking.tokens[reaching.place][chosen[carrier][0]].value;
                    most = most.min(room as usize);
                }
            }
            if let Some(own) = arc.at_most {
                most = most.min(own as usize);
            }
            let mut takes = self.candidates(at, marking, &chosen);
            takes.truncate(most);
            let tokens = &marking.tokens[arc.place];
            let waits = takes.iter().any(|&position| tokens[position].in_use);
            if takes.len() < at_least || (waits && !in_use_too) {
                return None;
            }
            chosen[at] = takes;
        }
        for (at, arc) in self.arcs.iter().enumerate() {
            let (Does::Read, Count::All { at_least }) = (arc.does, arc.count) else {
                continue;
            };
            chosen[at] = self.candidates(at, marking, &chosen);
            if chosen[at].len() < at_least {
                return None;
            }
        }
        self.needs(marking, &chosen)?;
        let passes = self.guards.iter().all(|(named, asks)| {
            let handed: Vec<Vec<u32>> = named
                .iter()
                .map(|&at| {
                    let tokens = &marking.tokens[self.arcs[at].place];
                    chosen[at].iter().map(|&at| tokens[at].value).collect()
                })
                .collect();
            asks(&handed)
        });
        passes.then_some(chosen)
    }

    /// The room left in `place`, `None` for no capacity: a token set aside
    /// keeps its own.
    fn room(&self, marking: &Marking, place: usize) -> Option<usize> {
        let (_, capacity) = self.limits[place];
        let held = marking.tokens[place].len() + marking.reserved[place];
        capacity.map(|capacity| capacity.saturating_sub(held))
    }

    /// The room a firing with this binding needs in each place beyond what
    /// it takes there; `None` where a place has less, or would be left
    /// below its minimum.
    fn needs(&self, marking: &Marking, chosen: &Binding) -> Option<Vec<usize>> {
        let mut all = Vec::new();
        for (place, &(minimum, _)) in self.limits.iter().enumerate() {
            let arcs = self.arcs.iter().zip(chosen);
            let takes: usize = arcs
                .filter(|(arc, _)| arc.place == place && arc.does == Does::Take)
                .map(|(_, chosen)| chosen.len())
                .sum();
            if takes > 0 && marking.present(place) < minimum + takes {
                return None;
            }
            let into = self.outputs.iter().filter(|(into, _)| *into == place);
            let carries: usize = into
                .map(|(_, most)| match *most {
                    Most::Number(number) => number,
                    Most::AsManyAs(arc) => chosen[arc].len(),
                })
                .sum();
            let needs = carries.saturating_sub(takes);
            match self.room(marking, place) {
                None => all.push(0),
                Some(room) if needs <= room => all.push(needs),
                Some(_) => return None,
            }
        }
        Some(all)
    }

    /// The enabling degree with an auto-concurrency of `most`: the search
    /// made again with what each firing found would take set aside, the room
    /// it needs reserved and what it would read in use.
    fn degree(&self, marking: &Marking, most: u32) -> u32 {
        let mut marking = marking.clone();
        for degree in 0..most {
            let Some(binding) = self.first(&marking, false) else {
                return degree;
            };
            let needs = self.needs(&marking, &binding).expect("a binding fits");
            for (reserved, needs) in marking.reserved.iter_mut().zip(needs) {
                *reserved += needs;
            }
            for (arc, chosen) in self.arcs.iter().zip(binding) {
                for position in chosen {
                    let token = &mut marking.tokens[arc.place][position];
                    match arc.does {
                        Does::Take => token.aside = true,
                        _ => token.in_use = true,
                    }
                }
            }
        }
        most
    }
}

// ----- the nets compared -------------------------------------------------------

/// The most firings of `T` that may be under way in the nets compared.
const AUTO_CONCURRENCY: u32 = 3;

/// A net being declared for the comparison: `T` by its case, its places,
/// holding numbers or bays, here, each with its values, oldest first, and
/// the value, which no other token there has, of the token a firing under
/// way reads, if one does.
struct Compared {
    b: NetBuilder,
    places: Vec<(PlaceId, Vec<u32>, Option<u32>)>,
    /// What reads the tokens in use.
    looks: Vec<TransitionId>,
}

impl Compared {
    fn new() -> Compared {
        Compared {
            b: NetBuilder::new(),
            places: Vec::new(),
            looks: Vec::new(),
        }
    }

    /// A place holding `values`, each with its remainder by 3 as a key.
    fn numbers(&mut self, values: &[u32], in_use: Option<u32>) -> PlaceRef<u32> {
        let at = self.places.len();
        let place = self.b.place::<u32>(format!("P{at}"));
        self.b.key(place, "third", |value: &u32| value % 3);
        self.b.seed(place, values.iter().copied());
        if let Some(value) = in_use {
            let looked = Filter::function(format!("looked at {at}"), move |x: &u32| *x == value);
            let read = ReadArc::new(place).filter(looked).named("looked");
            let mut look = self
                .b
                .transition(format!("Look {at}"), (read,), (), |_: &u32| ());
            self.looks.push(look.waits_for_launch().id());
        }
        self.places.push((place.id(), values.to_vec(), in_use));
        place
    }

    /// A place holding a bay for each of `rooms`.
    fn bays(&mut self, rooms: &[u32], in_use: Option<u32>) -> PlaceRef<Net> {
        let at = self.places.len();
        let place = self.b.place_nested::<Net>(format!("P{at}"));
        self.b.stepping(place, Stepping::Passive);
        self.b.seed(place, rooms.iter().map(|&room| bay(room)));
        if let Some(room) = in_use {
            let looked =
                Filter::function(format!("looked at {at}"), move |x: &Net| room_of(x) == room);
            let read = ReadArc::new(place).filter(looked).named("looked");
            let mut look = self
                .b
                .transition(format!("Look {at}"), (read,), (), |_: &Net| ());
            self.looks.push(look.waits_for_launch().id());
        }
        self.places.push((place.id(), rooms.to_vec(), in_use));
        place
    }

    /// Builds the net and compares `T` with `plan`: whether it is enabled,
    /// whether it waits for a free token, its enabling degree, and the
    /// tokens a fire takes, by arc and id. False, comparing nothing, where
    /// the build refuses `T` as never enabled.
    fn agrees(self, t: TransitionId, mut plan: Plan, context: &str) -> bool {
        let Compared { b, places, looks } = self;
        plan.limits.resize(places.len(), (0, None));
        let mut net = match b.build() {
            Ok(net) => net,
            Err(refused) if refused.to_string().contains("could never be enabled") => return false,
            Err(refused) => panic!("{context}: {refused}"),
        };
        for look in looks {
            net.fire(look).expect("a token to look at");
        }
        let marking = Marking {
            tokens: places
                .iter()
                .map(|(place, values, in_use)| {
                    let tokens = net.tokens(*place).zip(values);
                    let token = |((id, _), &value)| Token {
                        id,
                        value,
                        in_use: *in_use == Some(value),
                        aside: false,
                    };
                    tokens.map(token).collect()
                })
                .collect(),
            reserved: vec![0; places.len()],
        };
        let launch = plan.first(&marking, false);
        let enabled = launch.is_some() || plan.first(&marking, true).is_some();
        let status = net.transition_status(t).expect("T");
        assert_eq!(status.enabled, enabled, "enabled, {context}");
        assert_eq!(
            status.waiting_for_free_token,
            enabled && launch.is_none(),
            "waits for a free token, {context}"
        );
        assert_eq!(
            status.enabling_degree,
            plan.degree(&marking, AUTO_CONCURRENCY),
            "the enabling degree, {context}"
        );
        let Some(first) = launch else {
            assert!(net.fire(t).is_err(), "{context}");
            return true;
        };
        net.fire(t).expect("not refused");
        let reserved = net.firings_reserved();
        let firing = reserved.iter().find(|firing| firing.transition == t);
        let mut chose: Vec<Vec<TokenId>> = vec![Vec::new(); plan.arcs.len()];
        for token in &firing.expect("T is reserved").tokens {
            chose[token.arc].push(token.id);
        }
        let expected: Vec<Vec<TokenId>> = first
            .iter()
            .zip(&plan.arcs)
            .map(|(chosen, arc)| {
                let tokens = &marking.tokens[arc.place];
                chosen.iter().map(|&at| tokens[at].id).collect()
            })
            .collect();
        assert_eq!(chose, expected, "the binding, {context}");
        true
    }
}

const ONE: Count = Count::Number(1);

fn even(value: u32) -> bool {
    value.is_multiple_of(2)
}

/// A designer's filter of numbers that asks `accepts`.
fn filter(name: &'static str, accepts: Accepts) -> Filter {
    Filter::function(name, move |value: &u32| accepts(*value))
}

fn value(value: &u32) -> Vec<u32> {
    vec![*value]
}

fn values(values: &[&u32]) -> Vec<u32> {
    values.iter().copied().copied().collect()
}

/// A reach entry that follows an arc of all: `x`, a carrier and `xs`, all
/// of a place, as many as the carrier's room, in three orders of
/// declaration, under guards that name every subset of them that matters,
/// the older carrier in use or not.
#[test]
fn an_arc_of_all_that_a_reach_follows_is_chosen_with_its_carrier() {
    const GUARDS: [Option<(&[&str], Asks)>; 5] = [
        None,
        Some((&["x", "xs"], |v| v[0][0] as usize == v[1].len())),
        Some((&["x", "carrier", "xs"], |v| {
            v[0][0] as usize == v[2].len() && v[1][0] < 3
        })),
        Some((&["carrier"], |v| even(v[0][0]))),
        Some((&["xs"], |v| v[0].len() == 2)),
    ];
    const ORDERS: [[&str; 3]; 3] = [
        ["x", "carrier", "xs"],
        ["carrier", "x", "xs"],
        ["xs", "x", "carrier"],
    ];
    for (which, guard) in GUARDS.iter().enumerate() {
        for order in ORDERS {
            for xv in [&[2, 1][..], &[2], &[1, 2], &[3, 1, 2]] {
                for rooms in [&[1, 2][..], &[2, 1], &[1, 3, 2], &[0, 2, 2]] {
                    for (goods, at_least, at_most) in [
                        (2, 0, None),
                        (2, 1, None),
                        (3, 1, None),
                        (3, 2, None),
                        (1, 1, None),
                        (3, 1, Some(2)),
                        (3, 0, Some(1)),
                    ] {
                        for in_use in [None, Some(rooms[0])] {
                            let context = format!(
                                "guard {which}, {order:?}, X {xv:?}, rooms {rooms:?}, {goods} \
                                 goods, at least {at_least}, at most {at_most:?}, in use \
                                 {in_use:?}"
                            );
                            carrier_case(
                                guard,
                                order,
                                xv,
                                rooms,
                                goods,
                                (at_least, at_most),
                                in_use,
                                &context,
                            );
                        }
                    }
                }
            }
        }
    }
}

/// `arc` with the most `at_most`, where given.
fn within(arc: ResetArc<u32>, at_most: Option<u32>) -> ResetArc<u32> {
    match at_most {
        Some(most) => arc.at_most(most),
        None => arc,
    }
}

#[allow(clippy::too_many_arguments)]
fn carrier_case(
    guard: &Option<(&[&str], Asks)>,
    order: [&str; 3],
    xv: &[u32],
    rooms: &[u32],
    goods: u32,
    (at_least, at_most): (u32, Option<u32>),
    in_use: Option<u32>,
    context: &str,
) {
    let mut c = Compared::new();
    let x = c.numbers(xv, None);
    let carriers = c.bays(rooms, in_use);
    let goods: Vec<u32> = (11..11 + goods).collect();
    let xs = c.numbers(&goods, None);
    let x = TakeArc::new(x).named("x");
    let carrier = TakeArc::new(carriers)
        .reaching([Reach::new("Bays").at_most_as_many_as("xs")])
        .named("carrier");
    let xs = within(ResetArc::new(xs).at_least(at_least), at_most).named("xs");
    let mut t = match order {
        ["x", "carrier", "xs"] => c.b.transition(
            "T",
            (x, carrier, xs),
            (),
            |_: Lent<u32>, _: Lent<Net>, _: Vec<Lent<u32>>| (),
        ),
        ["carrier", "x", "xs"] => c.b.transition(
            "T",
            (carrier, x, xs),
            (),
            |_: Lent<Net>, _: Lent<u32>, _: Vec<Lent<u32>>| (),
        ),
        _ => c.b.transition(
            "T",
            (xs, x, carrier),
            (),
            |_: Vec<Lent<u32>>, _: Lent<u32>, _: Lent<Net>| (),
        ),
    };
    t.waits_for_launch().auto_concurrency(AUTO_CONCURRENCY);
    let at = |name: &str| order.iter().position(|arc| *arc == name).expect("an arc");
    let mut plan = Plan::default();
    for name in order {
        plan.arcs.push(match name {
            "x" => arc(0, Does::Take, ONE),
            "carrier" => Arc {
                puts: Some(Most::AsManyAs(at("xs"))),
                ..arc(1, Does::Take, ONE)
            },
            _ => {
                let at_least = at_least as usize;
                Arc {
                    at_most,
                    ..arc(2, Does::Take, Count::All { at_least })
                }
            }
        });
    }
    if let Some((names, asks)) = *guard {
        plan.guards
            .push((names.iter().map(|name| at(name)).collect(), asks));
        t.guard(match *names {
            ["x", "xs"] => Guard::function("asks", ("x", "xs"), move |x: &u32, xs: &[&u32]| {
                asks(&[value(x), values(xs)])
            }),
            ["x", "carrier", "xs"] => Guard::function(
                "asks",
                ("x", "carrier", "xs"),
                move |x: &u32, carrier: &Net, xs: &[&u32]| {
                    asks(&[value(x), vec![room_of(carrier)], values(xs)])
                },
            ),
            ["carrier"] => Guard::function("asks", ("carrier",), move |carrier: &Net| {
                asks(&[vec![room_of(carrier)]])
            }),
            _ => Guard::function("asks", ("xs",), move |xs: &[&u32]| asks(&[values(xs)])),
        });
    }
    let t = t.id();
    assert!(c.agrees(t, plan, context), "{context}: the net builds");
}

/// Two carriers, from two places, whose reaches follow one arc of all.
#[test]
fn an_arc_of_all_that_two_reaches_follow_is_chosen_with_both_carriers() {
    for left in [&[1, 2][..], &[3, 1], &[1, 1, 3]] {
        for right in [&[1, 3][..], &[2], &[0, 1, 2]] {
            for (which, at_least) in [(0, 1), (0, 2), (1, 0), (1, 1), (2, 1)] {
                for in_use in [None, Some(right[0])] {
                    let context = format!(
                        "left {left:?}, right {right:?}, guard {which}, at least {at_least}, in \
                         use {in_use:?}"
                    );
                    let mut c = Compared::new();
                    let (l, r) = (c.bays(left, None), c.bays(right, in_use));
                    let goods = c.numbers(&[11, 12, 13], None);
                    let carrier = |place: PlaceRef<Net>, name: &str| {
                        TakeArc::new(place)
                            .reaching([Reach::new("Bays").at_most_as_many_as("xs")])
                            .named(name)
                    };
                    let mut t = c.b.transition(
                        "T",
                        (
                            carrier(l, "l"),
                            ResetArc::new(goods).at_least(at_least).named("xs"),
                            carrier(r, "r"),
                        ),
                        (),
                        |_: Lent<Net>, _: Vec<Lent<u32>>, _: Lent<Net>| (),
                    );
                    t.waits_for_launch().auto_concurrency(AUTO_CONCURRENCY);
                    let taking = Arc {
                        puts: Some(Most::AsManyAs(1)),
                        ..arc(0, Does::Take, ONE)
                    };
                    let mut plan = Plan {
                        arcs: vec![
                            taking,
                            arc(
                                2,
                                Does::Take,
                                Count::All {
                                    at_least: at_least as usize,
                                },
                            ),
                            Arc {
                                puts: Some(Most::AsManyAs(1)),
                                ..arc(1, Does::Take, ONE)
                            },
                        ],
                        ..Plan::default()
                    };
                    match which {
                        0 => {}
                        1 => {
                            let asks = |v: &[Vec<u32>]| v[0].len() == 1;
                            plan.guards.push((vec![1], asks));
                            t.guard(Guard::function("asks", ("xs",), move |xs: &[&u32]| {
                                asks(&[values(xs)])
                            }));
                        }
                        _ => {
                            let asks = |v: &[Vec<u32>]| v[0][0] > v[1][0];
                            plan.guards.push((vec![0, 2], asks));
                            t.guard(Guard::function(
                                "asks",
                                ("l", "r"),
                                move |l: &Net, r: &Net| asks(&[vec![room_of(l)], vec![room_of(r)]]),
                            ));
                        }
                    }
                    let t = t.id();
                    assert!(c.agrees(t, plan, &context), "{context}: the net builds");
                }
            }
        }
    }
}

/// Arcs that share a place: `a` takes one token, `rest`, declared second,
/// the odd ones that are left, and `b` two or an even one, with a guard of
/// some of them, a token in use and a minimum.
#[test]
fn arcs_that_share_a_place_go_back_for_each_other() {
    const GUARDS: [Option<(&[usize], Asks)>; 5] = [
        None,
        Some((&[0, 2], |v| v[0][0] + v[1][0] == 5)),
        Some((&[2], |v| v[0][0] > 2)),
        Some((&[0, 1], |v| v[0][0] as usize > v[1].len())),
        Some((&[1], |v| v[0].first() == Some(&3))),
    ];
    for guard in GUARDS {
        for held in [
            &[1, 2, 3, 4][..],
            &[4, 3, 2, 1],
            &[2, 1, 4],
            &[3, 2],
            &[5, 2, 3, 1, 4],
        ] {
            for number in [1, 2] {
                for (at_least, at_most, minimum) in [
                    (0, None, 0),
                    (1, None, 0),
                    (2, None, 0),
                    (0, None, 1),
                    (1, None, 1),
                    (0, Some(1), 0),
                    (1, Some(1), 1),
                    (2, Some(2), 0),
                ] {
                    for in_use in [None, Some(held[0]), Some(held[1])] {
                        let context = format!(
                            "guard {:?}, {held:?}, b takes {number}, at least {at_least}, \
                             at most {at_most:?}, minimum {minimum}, in use {in_use:?}",
                            guard.map(|(arcs, _)| arcs)
                        );
                        let mut c = Compared::new();
                        let p = c.numbers(held, in_use);
                        c.b.minimum(p, minimum);
                        let b_accepts: Accepts = if number == 1 { even } else { |_| true };
                        let mut t = c.b.transition(
                            "T",
                            (
                                TakeArc::new(p).named("a"),
                                within(ResetArc::new(p), at_most)
                                    .filter(filter("odd", |x| !even(x)))
                                    .at_least(at_least)
                                    .named("rest"),
                                TakeArc::new(p)
                                    .filter(filter("wanted", b_accepts))
                                    .list_of(number)
                                    .named("b"),
                            ),
                            (),
                            |_: Lent<u32>, _: Vec<Lent<u32>>, _: Vec<Lent<u32>>| (),
                        );
                        t.waits_for_launch().auto_concurrency(AUTO_CONCURRENCY);
                        let mut plan = Plan {
                            limits: vec![(minimum as usize, None)],
                            arcs: vec![
                                arc(0, Does::Take, ONE),
                                Arc {
                                    accepts: |x| !even(x),
                                    at_most,
                                    ..arc(
                                        0,
                                        Does::Take,
                                        Count::All {
                                            at_least: at_least as usize,
                                        },
                                    )
                                },
                                Arc {
                                    accepts: b_accepts,
                                    ..arc(0, Does::Take, Count::Number(number as usize))
                                },
                            ],
                            ..Plan::default()
                        };
                        if let Some((arcs, asks)) = guard {
                            plan.guards.push((arcs.to_vec(), asks));
                            t.guard(match arcs {
                                [0, 2] => Guard::function(
                                    "asks",
                                    ("a", "b"),
                                    move |a: &u32, b: &[&u32]| asks(&[value(a), values(b)]),
                                ),
                                [0, 1] => Guard::function(
                                    "asks",
                                    ("a", "rest"),
                                    move |a: &u32, rest: &[&u32]| asks(&[value(a), values(rest)]),
                                ),
                                [2] => Guard::function("asks", ("b",), move |b: &[&u32]| {
                                    asks(&[values(b)])
                                }),
                                _ => Guard::function("asks", ("rest",), move |rest: &[&u32]| {
                                    asks(&[values(rest)])
                                }),
                            });
                        }
                        let t = t.id();
                        assert!(c.agrees(t, plan, &context), "{context}: the net builds");
                    }
                }
            }
        }
    }
}

/// "Same key" pairs `a` with `b`; a designer's guard ties `c` to `a` or to
/// `b`, or names neither.
#[test]
fn arcs_paired_by_a_key_go_back_for_an_arc_a_guard_ties_to_one() {
    for (named, on) in [(vec![2, 0], "a"), (vec![2, 1], "b"), (vec![2], "")] {
        for a in [&[1, 2, 3][..], &[3, 5], &[2, 4, 6]] {
            for b in [&[4, 8, 12][..], &[6, 3, 5], &[7, 10]] {
                for cs in [&[2, 1][..], &[3], &[1, 5, 6]] {
                    for in_use in [None, Some(b[0])] {
                        let context =
                            format!("c with {on:?}, a {a:?}, b {b:?}, c {cs:?}, in use {in_use:?}");
                        let mut c = Compared::new();
                        let from_a = c.numbers(a, None);
                        let from_b = c.numbers(b, in_use);
                        let from_c = c.numbers(cs, None);
                        let mut t = c.b.transition(
                            "T",
                            (
                                TakeArc::new(from_a).named("a"),
                                TakeArc::new(from_b).named("b"),
                                TakeArc::new(from_c).named("c"),
                            ),
                            (),
                            |_: Lent<u32>, _: Lent<u32>, _: Lent<u32>| (),
                        );
                        t.waits_for_launch().auto_concurrency(AUTO_CONCURRENCY);
                        let below = |v: &[Vec<u32>]| v[0][0] < v[1][0];
                        let above_one = |v: &[Vec<u32>]| v[0][0] > 1;
                        let asks: Asks = if on.is_empty() { above_one } else { below };
                        let guard = if on.is_empty() {
                            Guard::function("asks", ("c",), move |c: &u32| asks(&[value(c)]))
                        } else {
                            Guard::function("asks", ("c", on), move |c: &u32, other: &u32| {
                                asks(&[value(c), value(other)])
                            })
                        };
                        t.guard(Guard::all_of([
                            Guard::same_key(("a", "third"), ("b", "third")),
                            guard,
                        ]));
                        let t = t.id();
                        let plan = Plan {
                            arcs: (0..3).map(|place| arc(place, Does::Take, ONE)).collect(),
                            guards: vec![
                                (vec![0, 1], |v| v[0][0] % 3 == v[1][0] % 3),
                                (named.clone(), asks),
                            ],
                            ..Plan::default()
                        };
                        assert!(c.agrees(t, plan, &context), "{context}: the net builds");
                    }
                }
            }
        }
    }
}

/// A limit that depends on the tokens chosen: `a` takes one token of `P`
/// and `evens` the even ones left, so that how many leave `P` depends on
/// which `a` takes, and output arcs come back into `P`, whose capacity
/// leaves little room.
#[test]
fn a_room_that_depends_on_the_tokens_chosen_sends_the_search_back() {
    let mut compared = 0;
    for held in [
        &[2, 3][..],
        &[2, 4, 3],
        &[3, 2, 4],
        &[2, 4, 6, 1],
        &[1, 3, 2],
    ] {
        for spare in [0, 1, 2] {
            for minimum in [0, 1] {
                for guarded in [false, true] {
                    for in_use in [None, Some(held[1])] {
                        for new in [1, 2, 3, 4] {
                            compared +=
                                room_case(held, spare, minimum, guarded, in_use, Back::New(new));
                        }
                        for back in [Back::Twice, Back::Elsewhere(1), Back::Elsewhere(3)] {
                            compared += room_case(held, spare, minimum, guarded, in_use, back);
                        }
                    }
                }
            }
        }
    }
    assert!(compared > 500, "{compared} nets were compared");
}

/// Where no choice would find room, the first refusal is the last: the
/// guard is asked of one token of a full place, not of each.
#[test]
fn a_room_that_no_choice_finds_is_refused_once() {
    let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut b = NetBuilder::new();
    let p = b.place::<u32>("P");
    b.capacity(p, 100);
    b.seed(p, (0..100).map(|n| 2 * n + 1));
    let calls = std::sync::Arc::clone(&asked);
    let t = b
        .transition(
            "T",
            (
                TakeArc::new(p).named("a"),
                ResetArc::new(p).filter(filter("even", even)).named("evens"),
            ),
            (p.named("new").at_most(2),),
            |_: Lent<u32>, _: Vec<Lent<u32>>| (Vec::<u32>::new(),),
        )
        .guard(Guard::function("any", ("a",), move |a: &u32| {
            calls.lock().expect("no panic").push(*a);
            true
        }))
        .id();
    let mut net = b.build().expect("the net builds");
    net.check_kept_answers(false);
    asked.lock().expect("no panic").clear();
    let status = net.transition_status(t).expect("T");
    assert!(!status.enabled);
    assert!(
        matches!(status.held_back, Some(NotEnabledReason::NoRoom { .. })),
        "{status:?}"
    );
    assert_eq!(*asked.lock().expect("no panic"), [1]);
}

/// What the output arcs of [`room_case`] carry.
#[derive(Debug, Clone, Copy)]
enum Back {
    /// This many new tokens into `P`.
    New(u32),
    /// The even tokens passed on into `P`, and as many new ones there.
    Twice,
    /// As many as the even tokens into another place, with this much room.
    Elsewhere(u32),
}

/// How many nets were compared: one, or none where no firing could fit.
fn room_case(
    held: &[u32],
    spare: u32,
    minimum: u32,
    guarded: bool,
    in_use: Option<u32>,
    back: Back,
) -> usize {
    let context = format!(
        "{held:?}, {spare} spare, minimum {minimum}, guarded {guarded}, in use {in_use:?}, {back:?}"
    );
    let capacity = u32::try_from(held.len()).expect("few") + spare;
    let mut c = Compared::new();
    let p = c.numbers(held, in_use);
    c.b.minimum(p, minimum);
    c.b.capacity(p, capacity);
    let arcs = (
        TakeArc::new(p).named("a"),
        ResetArc::new(p).filter(filter("even", even)).named("evens"),
    );
    let mut plan = Plan {
        limits: vec![(minimum as usize, Some(capacity as usize))],
        arcs: vec![
            arc(0, Does::Take, ONE),
            Arc {
                accepts: even,
                ..arc(0, Does::Take, Count::All { at_least: 0 })
            },
        ],
        ..Plan::default()
    };
    let mut t = match back {
        Back::New(new) => {
            plan.outputs = vec![(0, Most::Number(new as usize))];
            c.b.transition(
                "T",
                arcs,
                (p.named("new").at_most(new),),
                |_: Lent<u32>, _: Vec<Lent<u32>>| (Vec::<u32>::new(),),
            )
        }
        Back::Twice => {
            plan.outputs = vec![(0, Most::AsManyAs(1)), (0, Most::AsManyAs(1))];
            c.b.transition(
                "T",
                arcs,
                (
                    p.named("same").passing_on("evens"),
                    p.named("new").at_most_as_many_as("evens"),
                ),
                |_: Lent<u32>, evens: Vec<Lent<u32>>| {
                    let same: Vec<_> = evens.into_iter().map(Lent::pass_on).collect();
                    (same, Vec::<u32>::new())
                },
            )
        }
        Back::Elsewhere(room) => {
            let other = c.numbers(&[], None);
            c.b.capacity(other, room);
            plan.limits.push((0, Some(room as usize)));
            plan.outputs = vec![(1, Most::AsManyAs(1))];
            c.b.transition(
                "T",
                arcs,
                (other.named("other").at_most_as_many_as("evens"),),
                |_: Lent<u32>, _: Vec<Lent<u32>>| (Vec::<u32>::new(),),
            )
        }
    };
    t.waits_for_launch().auto_concurrency(AUTO_CONCURRENCY);
    if guarded {
        plan.guards.push((vec![0], |v| v[0][0] != 3));
        t.guard(Guard::function("not three", ("a",), |a: &u32| *a != 3));
    }
    let t = t.id();
    usize::from(c.agrees(t, plan, &context))
}

/// A closure as a binding function that decides one carrier alone.
fn deciding<F>(f: F) -> F
where
    F: for<'a> Fn(Candidates<'a, Net>) -> Option<(Vec<&'a Net>,)>,
{
    f
}

/// A binding function decides the carrier, the last it is handed, the one
/// of most room or one only among several; `x` and the guard send the
/// search back.
#[test]
fn a_carrier_a_binding_function_decides_bounds_the_arc_that_follows_it() {
    const DECIDES: [(&str, Decide); 3] = [
        ("the last", |rooms| rooms.len().checked_sub(1)),
        ("the most room", |rooms| {
            (0..rooms.len()).max_by_key(|&at| (rooms[at], std::cmp::Reverse(at)))
        }),
        ("the last of several", |rooms| {
            (rooms.len() > 1).then(|| rooms.len() - 1)
        }),
    ];
    for (name, decide) in DECIDES {
        for xv in [&[2, 1][..], &[1, 2], &[3]] {
            for rooms in [&[1, 2][..], &[2, 1], &[0, 3, 1], &[2]] {
                for guarded in [false, true] {
                    for in_use in [None, Some(rooms[0])] {
                        let context = format!(
                            "{name}, X {xv:?}, rooms {rooms:?}, guarded {guarded}, in use \
                             {in_use:?}"
                        );
                        let mut c = Compared::new();
                        let x = c.numbers(xv, None);
                        let carriers = c.bays(rooms, in_use);
                        let goods = c.numbers(&[11, 12, 13], None);
                        let mut t = c.b.transition(
                            "T",
                            (
                                TakeArc::new(x).named("x"),
                                TakeArc::new(carriers)
                                    .reaching([Reach::new("Bays").at_most_as_many_as("xs")])
                                    .named("carrier"),
                                ResetArc::new(goods).at_least(1).named("xs"),
                            ),
                            (),
                            |_: Lent<u32>, _: Lent<Net>, _: Vec<Lent<u32>>| (),
                        );
                        t.waits_for_launch()
                            .auto_concurrency(AUTO_CONCURRENCY)
                            .binding_function(BindingFunction::function(
                                "decides",
                                ("carrier",),
                                ("carrier",),
                                deciding(move |carriers: Candidates<'_, Net>| {
                                    let rooms: Vec<u32> =
                                        carriers.iter().map(|carrier| room_of(carrier)).collect();
                                    Some((vec![carriers[decide(&rooms)?]],))
                                }),
                            ));
                        let mut plan = Plan {
                            arcs: vec![
                                arc(0, Does::Take, ONE),
                                Arc {
                                    puts: Some(Most::AsManyAs(2)),
                                    ..arc(1, Does::Take, ONE)
                                },
                                arc(2, Does::Take, Count::All { at_least: 1 }),
                            ],
                            decides: Some((1, decide)),
                            ..Plan::default()
                        };
                        if guarded {
                            let asks = |v: &[Vec<u32>]| v[0][0] as usize == v[1].len();
                            plan.guards.push((vec![0, 2], asks));
                            t.guard(Guard::function(
                                "asks",
                                ("x", "xs"),
                                move |x: &u32, xs: &[&u32]| asks(&[value(x), values(xs)]),
                            ));
                        }
                        let t = t.id();
                        assert!(c.agrees(t, plan, &context), "{context}: the net builds");
                    }
                }
            }
        }
    }
}

/// An arc of all that takes carriers, each with the room for what its
/// reach puts, alone on its place or beside an arc of one: a carrier that
/// lacks the room is passed over, in use or not (`nets-inside-nets.md` 18),
/// so it holds nothing back.
#[test]
fn a_carrier_in_use_that_lacks_the_room_holds_nothing_back() {
    for rooms in [&[1, 2][..], &[2, 1, 3], &[0, 1], &[3, 2]] {
        for beside in [false, true] {
            for at_least in [0, 1, 2] {
                for in_use in [None, Some(rooms[0]), Some(rooms[1])] {
                    let context = format!(
                        "rooms {rooms:?}, beside another {beside}, at least {at_least}, in use \
                         {in_use:?}"
                    );
                    let mut c = Compared::new();
                    let place = c.bays(rooms, in_use);
                    let all = ResetArc::new(place)
                        .reaching([Reach::new("Bays").at_most(2)])
                        .at_least(at_least)
                        .named("all");
                    let at_least = at_least as usize;
                    let mut plan = Plan {
                        arcs: vec![Arc {
                            puts: Some(Most::Number(2)),
                            ..arc(0, Does::Take, Count::All { at_least })
                        }],
                        ..Plan::default()
                    };
                    let mut t = if beside {
                        plan.arcs.push(arc(0, Does::Take, ONE));
                        c.b.transition(
                            "T",
                            (all, TakeArc::new(place).named("one")),
                            (),
                            |_: Vec<Lent<Net>>, _: Lent<Net>| (),
                        )
                    } else {
                        c.b.transition("T", (all,), (), |_: Vec<Lent<Net>>| ())
                    };
                    t.waits_for_launch().auto_concurrency(AUTO_CONCURRENCY);
                    let t = t.id();
                    assert!(c.agrees(t, plan, &context), "{context}: the net builds");
                }
            }
        }
    }
}

/// `a` takes, `survey` reads the odd tokens it leaves, `read` one token of
/// another place, on which an inhibitor arc counts the large ones; the
/// guard asks of what is taken and read together.
#[test]
fn an_arc_that_reads_and_one_that_inhibits_beside_one_that_takes() {
    for p in [&[1, 2, 3][..], &[2, 3, 1], &[3, 1], &[4]] {
        for q in [&[1, 2][..], &[5, 1], &[2, 9], &[9, 8, 1]] {
            for at_least in [0, 1, 2] {
                for which in [0, 1, 2] {
                    for in_use in [None, Some(p[0])] {
                        let context = format!(
                            "P {p:?}, Q {q:?}, at least {at_least}, guard {which}, in use \
                             {in_use:?}"
                        );
                        let mut c = Compared::new();
                        let (from, other) = (c.numbers(p, in_use), c.numbers(q, None));
                        let mut t = c.b.transition(
                            "T",
                            (
                                SurveyArc::new(from)
                                    .filter(filter("odd", |x| !even(x)))
                                    .at_least(at_least)
                                    .named("survey"),
                                TakeArc::new(from).named("a"),
                                ReadArc::new(other).named("read"),
                            ),
                            (),
                            |_: Vec<&u32>, _: Lent<u32>, _: &u32| (),
                        );
                        t.waits_for_launch().auto_concurrency(AUTO_CONCURRENCY);
                        t.inhibitor(
                            InhibitorArc::new(other)
                                .filter(filter("large", |x| x > 7))
                                .count(2)
                                .named("few"),
                        );
                        let mut plan = Plan {
                            arcs: vec![
                                Arc {
                                    accepts: |x| !even(x),
                                    ..arc(
                                        0,
                                        Does::Read,
                                        Count::All {
                                            at_least: at_least as usize,
                                        },
                                    )
                                },
                                arc(0, Does::Take, ONE),
                                arc(1, Does::Read, ONE),
                                Arc {
                                    accepts: |x| x > 7,
                                    ..arc(1, Does::Inhibit, Count::Number(2))
                                },
                            ],
                            ..Plan::default()
                        };
                        match which {
                            0 => {}
                            1 => {
                                let asks = |v: &[Vec<u32>]| v[0].len() == v[1][0] as usize;
                                plan.guards.push((vec![0, 1], asks));
                                t.guard(Guard::function(
                                    "asks",
                                    ("survey", "a"),
                                    move |survey: &[&u32], a: &u32| {
                                        asks(&[values(survey), value(a)])
                                    },
                                ));
                            }
                            _ => {
                                let asks = |v: &[Vec<u32>]| v[0][0] == v[1][0];
                                plan.guards.push((vec![1, 2], asks));
                                t.guard(Guard::function(
                                    "asks",
                                    ("a", "read"),
                                    move |a: &u32, read: &u32| asks(&[value(a), value(read)]),
                                ));
                            }
                        }
                        let t = t.id();
                        assert!(c.agrees(t, plan, &context), "{context}: the net builds");
                    }
                }
            }
        }
    }
}
