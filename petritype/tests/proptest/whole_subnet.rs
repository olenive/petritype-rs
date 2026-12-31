//! A subnet that read arcs read whole (`rules/nets-inside-nets.md` 5 and 21) after any
//! story of a harbour, its ship's hold and a box in the hold: which transitions can
//! launch, which wait and for which firings, who may change the hold, and which nets are
//! held still, equal a plain reckoning. The reckoning goes by the arcs that each job
//! declares and by the firings that the story has under way.
//!
//! A firing stays reserved, in flight or between tries until the story ends it. Those in
//! flight can also run out of their real-time limit, which the story moves on, while their
//! functions wait on at a gate: such an abandoned function keeps what it was handed until
//! the story lets it return.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use petritype::{
    Clock, Filter, Firing, InputToken, Lent, ManualTime, Net, NetBuilder, NetError, PlaceRef,
    ReadArc, TakeArc, Timing, TokenId, TransitionBuilder, TransitionId,
};
use proptest::prelude::*;

use super::common::{config, start_time};
use super::support::gate::{Gate, Returns};

const MINUTE: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    Reserved,
    InFlight,
    BetweenTries,
}

/// What the arcs of a job of the harbour do with the hold: whether it reads it whole, and
/// only while it is quiescent, whether it takes from `Quay`, puts into `Hatch`, or only
/// reads at `Quay`.
#[derive(Debug, Clone, Copy)]
struct Job {
    name: &'static str,
    reads: bool,
    quiescent: bool,
    takes: bool,
    puts: bool,
    looks: bool,
}

const fn job(name: &'static str, [reads, quiescent, takes, puts, looks]: [bool; 5]) -> Job {
    Job {
        name,
        reads,
        quiescent,
        takes,
        puts,
        looks,
    }
}

const JOBS: [Job; 7] = [
    job("Sail", [true, false, false, false, false]),
    job("Leave", [true, true, false, false, false]),
    job("Load", [false, false, false, true, false]),
    job("Lift", [false, false, true, false, false]),
    job("Unload", [true, false, true, true, false]),
    job("Look", [false, false, false, false, true]),
    job("Wave", [false; 5]),
];

impl Job {
    fn changes(self) -> bool {
        self.takes || self.puts
    }

    fn holds(self) -> bool {
        self.reads || self.changes() || self.looks
    }
}

/// The nets of the story: the harbour, the hold and the box.
const NETS: [usize; 3] = [0, 1, 2];
const STOW: usize = 7;
const PACK: usize = 8;

#[derive(Debug, Clone)]
enum Op {
    Fire(usize),
    FireInside(bool),
    Step,
    End(usize, usize),
    TheLimitsPass,
    /// A job that reads the hold on and on begins, where one can, and runs out of its
    /// limit.
    AReaderRunsOut,
    AFunctionReturns(usize),
    Write(usize, bool),
    Drive(bool),
}

fn arb_op() -> impl Strategy<Value = Op> {
    prop_oneof![
        6 => (0..JOBS.len()).prop_map(Op::Fire),
        3 => any::<bool>().prop_map(Op::FireInside),
        2 => Just(Op::Step),
        4 => (0..3_usize, 0..7_usize).prop_map(|(net, which)| Op::End(net, which)),
        1 => Just(Op::TheLimitsPass),
        2 => Just(Op::AReaderRunsOut),
        3 => (0..3_usize).prop_map(Op::AFunctionReturns),
        3 => (0..3_usize, any::<bool>()).prop_map(|(place, puts)| Op::Write(place, puts)),
        1 => any::<bool>().prop_map(Op::Drive),
    ]
}

/// A firing under way, or one that has ended whose function still runs.
struct UnderWay {
    job: usize,
    firing: Firing,
    gate: Gate,
    /// The crate on the quay that it took or reads, or, of one inside, what it took.
    one: Option<TokenId>,
}

/// The gate that the next firing of each job passes, and whether its first try is to fail.
type Gates = Arc<Mutex<Vec<(Gate, bool)>>>;

struct Story {
    net: Net,
    gates: Gates,
    returns: Returns,
    time: ManualTime,
    ways: [Way; 9],
    driven: bool,
    /// Whether the hold is held still for a transition that waits, as the last step left
    /// it.
    still: bool,
    under_way: [Vec<UnderWay>; 3],
    abandoned: [Vec<UnderWay>; 3],
    /// The crates on the quay, as the reckoning has them.
    quay: Vec<TokenId>,
}

#[derive(Debug)]
struct NobodyThere;

impl std::fmt::Display for NobodyThere {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("nobody is there")
    }
}

impl std::error::Error for NobodyThere {}

/// What the function of the job at `at` does before it gives anything.
fn passes(gates: &Gates, at: usize, way: Way) -> impl Fn() -> Result<(), NobodyThere> + use<> {
    let gates = Arc::clone(gates);
    move || {
        let gate = {
            let mut gates = gates.lock().unwrap();
            let (gate, fails) = &mut gates[at];
            if way == Way::BetweenTries && std::mem::take(fails) {
                return Err(NobodyThere);
            }
            gate.clone()
        };
        if way == Way::InFlight {
            gate.pass();
        }
        Ok(())
    }
}

fn declare(mut transition: TransitionBuilder<'_>, way: Way) {
    match way {
        Way::Reserved => {
            transition.inline().waits_for_launch();
        }
        Way::InFlight => {
            transition.real_time_limit(MINUTE);
        }
        Way::BetweenTries => {
            transition
                .inline()
                .tries(2)
                .wait_between_tries(Timing::after(MINUTE));
        }
    }
}

/// A net inside with `name`, which moves from its first place to its second.
fn inner(
    b: &mut NetBuilder,
    name: &str,
    places: [PlaceRef<u32>; 2],
    gates: &Gates,
    at: usize,
    way: Way,
) {
    let passes = passes(gates, at, way);
    let moves = b.transition(
        name,
        (TakeArc::new(places[0]).named("x"),),
        (places[1].named("y"),),
        move |_: Lent<u32>| {
            passes()?;
            Ok::<_, NobodyThere>((1_u32,))
        },
    );
    declare(moves, way);
}

impl Story {
    fn new(ways: [Way; 9], quay: u32, hatch: u32, driven: bool, checks: bool) -> Story {
        let gates: Gates = Arc::new(Mutex::new(vec![(Gate::new(), true); 9]));
        let time = ManualTime::new(start_time());
        let exposed = || {
            let mut b = NetBuilder::new();
            b.exposed();
            b.clock(
                Clock::simulated(start_time())
                    .rate(0.0)
                    .source(time.clone()),
            );
            b
        };
        let mut b = exposed();
        let loose = b.place::<u32>("Loose");
        let packed = b.place::<u32>("Packed");
        inner(&mut b, "Pack", [loose, packed], &gates, PACK, ways[PACK]);
        let pack = b.build().unwrap();
        let mut b = exposed();
        let at_hatch = b.place::<u32>("Hatch");
        let at_quay = b.place::<u32>("Quay");
        let crates = b.place::<u32>("Crates");
        let boxes = b.place_nested::<Net>("Boxes");
        b.port(at_hatch);
        b.port(at_quay);
        b.seed(at_hatch, vec![1; hatch as usize]);
        b.seed(at_quay, vec![1; quay as usize]);
        b.seed(boxes, [pack]);
        inner(&mut b, "Stow", [at_hatch, crates], &gates, STOW, ways[STOW]);
        let hold = b.build().unwrap();
        let mut b = exposed();
        let hold = b.subnet_place("Hold", hold);
        b.autonomous(hold, !driven);
        let at_hatch = b.port_of::<u32>(hold, "Hatch");
        let at_quay = b.port_of::<u32>(hold, "Quay");
        let orders = b.place::<u32>("Orders");
        let done = b.place::<u32>("Done");
        b.seed(orders, vec![1; 60]);
        for (at, job) in JOBS.iter().enumerate() {
            let passes = passes(&gates, at, ways[at]);
            let from = if job.takes { at_quay } else { orders };
            let into = if job.puts { at_hatch } else { done };
            let output = (into.named("y"),);
            let gives = move || -> Result<(u32,), NobodyThere> {
                passes()?;
                Ok((1,))
            };
            let whole = || {
                let arc = ReadArc::new(hold);
                match job.quiescent {
                    true => arc.filter(Filter::equal("quiescent", true)),
                    false => arc,
                }
                .named("hold")
            };
            let transition = match (job.reads, job.looks) {
                (true, _) => b.transition(
                    job.name,
                    (TakeArc::new(from).named("x"), whole()),
                    output,
                    move |_: Lent<u32>, _: &Net| gives(),
                ),
                (_, true) => b.transition(
                    job.name,
                    (ReadArc::new(at_quay).named("x"),),
                    output,
                    move |_: &u32| gives(),
                ),
                _ => b.transition(
                    job.name,
                    (TakeArc::new(from).named("x"),),
                    output,
                    move |_: Lent<u32>| gives(),
                ),
            };
            declare(transition, ways[at]);
        }
        let mut net = b.build().unwrap();
        net.check_kept_answers(checks);
        let returns = Returns::of(&mut net);
        let mut story = Story {
            net,
            gates,
            returns,
            time,
            ways,
            driven,
            still: false,
            under_way: Default::default(),
            abandoned: Default::default(),
            quay: Vec::new(),
        };
        story.quay = story.tokens("Quay");
        story
    }

    // ----- the nets, to read and to call --------------------------------------------

    fn hold(&self) -> &Net {
        self.net
            .subnet(self.net.place_named("Hold").unwrap())
            .unwrap()
    }

    fn the_box(&self) -> &Net {
        let hold = self.hold();
        let boxes = hold.place_named("Boxes").unwrap();
        let (token, _) = hold.tokens(boxes).next().unwrap();
        hold.nested(boxes, token).unwrap()[0].1
    }

    fn tokens(&self, place: &str) -> Vec<TokenId> {
        let net = if place == "Loose" {
            self.the_box()
        } else {
            self.hold()
        };
        let place = net.place_named(place).unwrap();
        net.tokens(place).map(|(token, _)| token).collect()
    }

    /// `f` of the net `at` of [`NETS`], or the refusal of the scope that leads there.
    fn within<R>(&mut self, at: usize, f: impl FnOnce(&mut Net) -> R) -> Result<R, NetError> {
        if at == 0 {
            return Ok(f(&mut self.net));
        }
        let hold = self.net.place_named("Hold").unwrap();
        self.net.subnet_scope(hold, |hold| {
            if at == 1 {
                return Ok(f(hold));
            }
            let boxes = hold.place_named("Boxes").unwrap();
            let (token, _) = hold.tokens(boxes).next().unwrap();
            hold.nested_scope(boxes, token, |nets| f(nets[0].1))
        })?
    }

    // ----- the plain reckoning ------------------------------------------------------

    fn jobs(&self, of: &[Vec<UnderWay>; 3]) -> Vec<Job> {
        of[0].iter().map(|each| JOBS[each.job]).collect()
    }

    fn in_flight_inside(&self) -> bool {
        let inside = self.under_way[1].iter().chain(&self.under_way[2]);
        inside
            .into_iter()
            .any(|each| self.ways[each.job] == Way::InFlight)
    }

    fn is_held(&self) -> bool {
        self.jobs(&self.under_way).into_iter().any(Job::holds)
    }

    /// Whether an abandoned function still reads the hold.
    fn is_kept(&self) -> bool {
        self.jobs(&self.abandoned).iter().any(|job| job.reads)
    }

    fn any_abandoned(&self) -> bool {
        self.abandoned.iter().any(|of| !of.is_empty())
    }

    fn is_quiescent(&self) -> bool {
        let busy =
            [&self.under_way, &self.abandoned].map(|of| !of[1].is_empty() || !of[2].is_empty());
        !busy[0]
            && !busy[1]
            && (self.driven || self.tokens("Hatch").is_empty() && self.tokens("Loose").is_empty())
    }

    /// The crates on the quay that a firing reads, or that an abandoned function was
    /// handed.
    fn in_use(&self) -> Vec<TokenId> {
        let reads = self.under_way[0].iter().filter(|each| JOBS[each.job].looks);
        let all = reads.chain(&self.abandoned[0]);
        all.filter_map(|each| each.one).collect()
    }

    /// The jobs of the harbour under way, and those of abandoned functions, that `job` waits
    /// for.
    fn waited_for(&self, job: Job) -> Vec<&'static str> {
        let under_way = self
            .jobs(&self.under_way)
            .into_iter()
            .filter(|other| job.reads && other.changes() || job.changes() && other.reads);
        let kept = self.jobs(&self.abandoned).into_iter();
        let kept = kept.filter(|other| job.changes() && other.reads);
        under_way.chain(kept).map(|other| other.name).collect()
    }

    /// Whether `job` has the tokens it needs, whoever uses them, and no firing of its own.
    fn enabled(&self, at: usize) -> bool {
        let job = JOBS[at];
        !self.under_way[0].iter().any(|each| each.job == at)
            && !((job.takes || job.looks) && self.quay.is_empty())
            && !(job.quiescent && !self.is_quiescent())
    }

    fn waits(&self, at: usize) -> bool {
        let job = JOBS[at];
        let used = self.in_use();
        !self.waited_for(job).is_empty()
            || job.reads && self.in_flight_inside()
            || job.takes && self.quay.iter().all(|one| used.contains(one))
    }

    // ----- the story ------------------------------------------------------------------

    fn transition(&self, name: &str) -> TransitionId {
        self.net.transition_named(name).unwrap()
    }

    /// A firing of the job at `at` is about to begin, whose function waits at a gate of its
    /// own.
    fn about_to_begin(&self, at: usize) {
        self.gates.lock().unwrap()[at] = (Gate::new(), true);
    }

    /// `firing`, of the job at `at` of the net `net`, is under way.
    fn began(&mut self, net: usize, at: usize, firing: Firing) {
        assert!(firing.outcome().is_none(), "job {at} is under way");
        let gate = self.gates.lock().unwrap()[at].0.clone();
        if self.ways[at] == Way::InFlight {
            gate.arrivals(1);
        }
        let mut one = None;
        if net == 0 && (JOBS[at].takes || JOBS[at].looks) {
            let place = self
                .net
                .port_ref::<u32>(self.net.place_named("Hold").unwrap(), "Quay");
            let place = place.unwrap().id();
            let id = firing.id();
            let named = |tokens: &[InputToken]| {
                let there = tokens.iter().find(|token| token.place == place);
                there.map(|token| token.id)
            };
            let net = &self.net;
            let flying = net
                .firings_in_flight()
                .into_iter()
                .map(|each| (each.firing, each.tokens));
            let kept = net
                .firings_reserved()
                .into_iter()
                .map(|each| (each.firing, each.tokens));
            let between = net.firings_between_tries().into_iter();
            let between = between.map(|each| (each.firing, each.tokens));
            let mut all = flying.chain(kept).chain(between);
            let (_, tokens) = all.find(|(firing, _)| *firing == id).expect("it is listed");
            one = named(&tokens);
            assert!(one.is_some(), "it took or reads a crate");
        }
        if net == 0 && JOBS[at].takes {
            self.quay.retain(|each| Some(*each) != one);
        }
        self.under_way[net].push(UnderWay {
            job: at,
            firing,
            gate,
            one,
        });
    }

    fn fire(&mut self, at: usize) {
        if !self.enabled(at) {
            return;
        }
        self.about_to_begin(at);
        let job = JOBS[at];
        let transition = self.transition(job.name);
        let fired = self.net.fire(transition);
        if self.any_abandoned() {
            assert!(
                matches!(fired, Err(NetError::FunctionStillRunning(_))),
                "{fired:?}"
            );
            return;
        }
        if !self.waits(at) {
            let firing = fired.unwrap().expect("a named fire");
            self.began(0, at, firing);
            return;
        }
        let waited_for = self.waited_for(job);
        let refused = fired.unwrap_err();
        // A token in use is told first.
        if waited_for.is_empty() || job.takes && !self.in_use().is_empty() {
            return;
        }
        let NetError::SubnetInUse(refused) = refused else {
            panic!("{refused}")
        };
        let inside = self.under_way[1].iter().chain(&self.under_way[2]);
        let inside: Vec<_> = inside
            .filter(|each| self.ways[each.job] == Way::InFlight)
            .map(|each| if each.job == STOW { "Stow" } else { "Pack" })
            .collect();
        let of = if job.reads && !inside.is_empty() {
            inside
        } else {
            waited_for
        };
        assert!(of.contains(&&*refused.holder.name), "{refused}: {of:?}");
    }

    fn fire_inside(&mut self, stow: bool) {
        let (net, at, place, name) = match stow {
            true => (1, STOW, "Hatch", "Stow"),
            false => (2, PACK, "Loose", "Pack"),
        };
        if self.tokens(place).is_empty() || !self.under_way[net].is_empty() {
            return;
        }
        self.about_to_begin(at);
        let oldest = self.tokens(place)[0];
        let fired = self.within(net, |net| net.fire(net.transition_named(name).unwrap()));
        if self.is_held() || self.is_kept() {
            assert!(
                matches!(fired, Err(NetError::SubnetHeld { .. })),
                "{fired:?}"
            );
            return;
        }
        let fired = fired.unwrap();
        if self.any_abandoned() {
            assert!(
                matches!(fired, Err(NetError::FunctionStillRunning(_))),
                "{fired:?}"
            );
        } else if self.still {
            assert!(matches!(fired, Err(NetError::NetHeld(_))), "{fired:?}");
        } else {
            self.began(net, at, fired.unwrap().expect("a named fire"));
            let began = self.under_way[net].last_mut().unwrap();
            began.one = Some(oldest);
        }
    }

    /// A step of the harbour launches what can launch, and finds which nets are held still.
    fn step(&mut self) {
        for at in 0..JOBS.len() {
            if !self.under_way[0].iter().any(|each| each.job == at) {
                self.about_to_begin(at);
            }
        }
        let could: Vec<usize> = (0..JOBS.len())
            .filter(|&at| self.enabled(at) && !self.waits(at))
            .collect();
        let stepped = self.net.step();
        if self.any_abandoned() {
            assert!(
                matches!(stepped, Err(NetError::FunctionStillRunning(_))),
                "{stepped:?}"
            );
            return;
        }
        let launched = stepped.unwrap();
        assert_eq!(launched.is_empty(), could.is_empty());
        for firing in launched {
            let at = firing.transition().index() as usize;
            assert!(could.contains(&at), "{} launched", JOBS[at].name);
            self.began(0, at, firing);
        }
        for &at in &could {
            assert!(
                !self.enabled(at) || self.waits(at),
                "a step leaves out only what the launches before keep waiting: {}",
                JOBS[at].name
            );
        }
        self.still =
            self.in_flight_inside() && (0..JOBS.len()).any(|at| JOBS[at].reads && self.enabled(at));
    }

    fn end(&mut self, net: usize, which: usize) {
        if self.under_way[net].is_empty() {
            return;
        }
        let which = which % self.under_way[net].len();
        let each = &self.under_way[net][which];
        let (firing, way) = (each.firing.clone(), self.ways[each.job]);
        if way == Way::InFlight {
            each.gate.open();
            self.returns.next();
            self.net.catch_up_deep().unwrap();
        } else {
            let id = firing.id();
            let cancelled = self.within(net, |net| net.cancel(id).unwrap());
            if net != 0 && (self.is_held() || self.is_kept()) {
                assert!(matches!(cancelled, Err(NetError::SubnetHeld { .. })));
                return;
            }
            cancelled.unwrap();
        }
        assert!(firing.outcome().is_some(), "{firing:?}");
        let ended = self.under_way[net].remove(which);
        // A cancel puts back what was taken; a landing used it up.
        if net == 0 && way != Way::InFlight && JOBS[ended.job].takes {
            self.back_on_the_quay(&ended);
        }
    }

    fn back_on_the_quay(&mut self, ended: &UnderWay) {
        self.quay.extend(ended.one);
        self.quay.sort_unstable();
    }

    /// Every firing in flight runs out of its real-time limit, and its function goes on.
    fn the_limits_pass(&mut self) {
        self.time.move_on(MINUTE);
        self.net.catch_up_deep().unwrap();
        for net in NETS {
            let flights = std::mem::take(&mut self.under_way[net]);
            for each in flights {
                if self.ways[each.job] != Way::InFlight {
                    self.under_way[net].push(each);
                    continue;
                }
                assert!(each.firing.outcome().is_some());
                // What a function that reads the hold on took goes back as it returns.
                if net == 0 && JOBS[each.job].takes && !JOBS[each.job].reads {
                    self.back_on_the_quay(&each);
                }
                self.abandoned[net].push(each);
            }
        }
    }

    fn a_reader_runs_out(&mut self) {
        let reads = (0..JOBS.len()).find(|&at| {
            JOBS[at].reads && self.ways[at] == Way::InFlight && self.enabled(at) && !self.waits(at)
        });
        let Some(at) = reads.filter(|_| !self.any_abandoned()) else {
            return;
        };
        self.fire(at);
        self.the_limits_pass();
        assert!(self.is_kept());
    }

    /// The oldest abandoned function of a net returns, and the harbour is told so.
    fn a_function_returns(&mut self, net: usize) {
        if self.abandoned[net].is_empty() {
            return;
        }
        let each = self.abandoned[net].remove(0);
        each.gate.open();
        self.returns.next();
        self.net.catch_up_deep().unwrap();
        if net == 0 && JOBS[each.job].takes && JOBS[each.job].reads {
            self.back_on_the_quay(&each);
        }
    }

    fn write(&mut self, place: usize, puts: bool) {
        let (net, name) = [(1, "Hatch"), (1, "Quay"), (2, "Loose")][place];
        let before = self.tokens(name);
        let first = before.first().copied();
        if first.is_none() && !puts {
            return;
        }
        let written = self.within(net, |net| {
            let place = net.place_ref::<u32>(name).unwrap();
            match puts {
                true => net.try_put(place, 1).map(|_| ()),
                false => net.remove(place.id(), first.unwrap()).map(|_| ()),
            }
        });
        if self.is_held() || self.is_kept() {
            assert!(
                matches!(written, Err(NetError::SubnetHeld { .. })),
                "{written:?}"
            );
            assert_eq!(self.tokens(name), before);
            return;
        }
        let written = written.unwrap();
        let kept = match name {
            "Quay" => self.in_use(),
            _ => self.abandoned[net]
                .iter()
                .filter_map(|each| each.one)
                .collect(),
        };
        if !puts && kept.contains(&first.unwrap()) {
            assert!(
                matches!(written, Err(NetError::BeingRead { .. })),
                "{written:?}"
            );
            return;
        }
        written.unwrap();
        if name == "Quay" {
            let now = self.tokens("Quay");
            self.quay = now;
        }
    }

    fn drive(&mut self, driven: bool) {
        let hold = self.net.place_named("Hold").unwrap();
        self.net.set_autonomous(hold, !driven).unwrap();
        self.driven = driven;
    }

    fn check(&self) {
        let mut quay = self.tokens("Quay");
        quay.sort_unstable();
        assert_eq!(quay, self.quay, "the crates on the quay");
        let statuses = self.net.transition_statuses();
        for (at, job) in JOBS.iter().enumerate() {
            let status = &statuses[self.transition(job.name).index() as usize];
            assert_eq!(status.enabled, self.enabled(at), "{} is enabled", job.name);
            if status.enabled {
                let waits = status.waiting_for_free_token;
                assert_eq!(waits, self.waits(at), "{} waits", job.name);
            }
        }
        let hold = self.net.place_named("Hold").unwrap();
        let held = self.net.subnet_held_by(hold).is_some();
        assert_eq!(held, self.is_held() || self.is_kept(), "the hold is held");
    }
}

impl Drop for Story {
    /// Every function returns, so that no thread waits on.
    fn drop(&mut self) {
        for each in self.under_way.iter().chain(&self.abandoned).flatten() {
            each.gate.open();
        }
    }
}

fn arb_way() -> impl Strategy<Value = Way> {
    prop_oneof![
        Just(Way::Reserved),
        Just(Way::InFlight),
        Just(Way::BetweenTries)
    ]
}

proptest! {
    #![proptest_config(config(96))]

    #[test]
    fn each_job_stands_as_a_plain_reckoning_has_it(
        ways in prop::array::uniform9(arb_way()),
        (quay, hatch) in (0..4_u32, 0..3_u32),
        (driven, checks) in any::<(bool, bool)>(),
        ops in prop::collection::vec(arb_op(), 1..40),
    ) {
        let mut story = Story::new(ways, quay, hatch, driven, checks);
        story.check();
        for op in ops {
            match op {
                Op::Fire(at) => story.fire(at),
                Op::FireInside(stow) => story.fire_inside(stow),
                Op::Step => story.step(),
                Op::End(net, which) => story.end(net, which),
                Op::TheLimitsPass => story.the_limits_pass(),
                Op::AReaderRunsOut => story.a_reader_runs_out(),
                Op::AFunctionReturns(net) => story.a_function_returns(net),
                Op::Write(place, puts) => story.write(place, puts),
                Op::Drive(driven) => story.drive(driven),
            }
            story.check();
        }
    }
}
