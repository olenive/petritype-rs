//! A net that arrives inside an observed net is told as it stands, whichever
//! net of it changed out of sight: itself, a net inside it, or one of its own
//! by a firing around it (`rules/from-outside.md` 8). The first time all it
//! holds is told, at every depth; one told of before, taken out, changed and put
//! back says of itself that it is to be read again, and so does each net inside
//! it that is not known.
//!
//! The cellar stands in the tavern, as its subnet or carried by a token there,
//! and the tavern arrives on the road of an observed town. In each case the
//! lines told are compared whole, and an observer that knows only what it is
//! told ([`Notebook`]) knows what every net of the tavern holds.

use std::sync::{Arc, Mutex};

use petritype::{
    Event, Lent, Net, NetBuilder, NetError, ObserverId, PlaceId, PlaceRef, QuantityRef, Reach,
    Stepping, SubnetRef, TakeArc, TransitionId,
};

use crate::support::notebook::{Notebook, label, nets_inside};

// ----- the nets --------------------------------------------------------------------

/// What the cellar holds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Kind {
    Tokens,
    Amount,
}

/// How the cellar stands in the tavern.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum How {
    Subnet,
    Carried,
}

/// Who changes what the cellar holds, each by a firing that takes 1.
#[derive(Debug, Clone, Copy, PartialEq)]
enum By {
    /// The cellar's own `Tap`.
    Itself,
    /// The tavern's `Pour`.
    Around,
    /// `Tap`, then `Pour`.
    Both,
}

/// Each way a change is made, for each kind and standing it can be made in: a
/// transition function changes no amount in a net it took.
fn cases() -> Vec<(Kind, How, By)> {
    let mut cases = Vec::new();
    for kind in [Kind::Tokens, Kind::Amount] {
        for how in [How::Subnet, How::Carried] {
            for by in [By::Itself, By::Around, By::Both] {
                if (kind, how) != (Kind::Amount, How::Carried) || by == By::Itself {
                    cases.push((kind, how, by));
                }
            }
        }
    }
    cases
}

/// A cellar: nine `Jobs`, or 9 in a `Keg`, `Tap`, which takes 1, and `Order`, which
/// takes 1 and waits for its launch.
pub(super) fn cellar(kind: Kind) -> Net {
    let mut b = NetBuilder::new();
    b.exposed();
    match kind {
        Kind::Tokens => {
            let jobs = b.place::<u32>("Jobs");
            b.port(jobs);
            b.seed(jobs, 0..9);
            let job = (TakeArc::new(jobs).named("job"),);
            b.transition("Tap", job, (), |_: Lent<u32>| ()).inline();
            let job = (TakeArc::new(jobs).named("job"),);
            b.transition("Order", job, (), |_: Lent<u32>| ())
                .waits_for_launch();
        }
        Kind::Amount => {
            let keg = b.quantitative_place::<i64>("Keg");
            b.port(keg);
            b.seed_amount(keg, 9);
            b.transition("Tap", (), (), || ())
                .inline()
                .amount_arc(keg.take(1).named("beer"));
            b.transition("Order", (), (), || ())
                .waits_for_launch()
                .amount_arc(keg.take(1).named("beer"));
        }
    }
    b.build().expect("a cellar")
}

pub(super) fn tap(cellar: &mut Net) {
    let tap = cellar.transition_named("Tap").expect("a cellar has a tap");
    cellar.fire(tap).expect("it can launch");
}

/// The ways into a tavern, which hold wherever it stands.
#[derive(Debug, Clone, Copy)]
pub(super) struct Tavern {
    how: How,
    pub(super) till: PlaceRef<u32>,
    /// The subnet place, or the place of the token that carries the cellar.
    pub(super) cellar: PlaceId,
    pour: Option<TransitionId>,
}

/// A tavern: a coin in the `Till`, the cellar `inside`, and `Pour`, which takes
/// 1 of what the cellar holds: at the cellar's port, or in the net of the token
/// it takes, which goes back to its place.
pub(super) fn around(inside: Net, kind: Kind, how: How) -> (Net, Tavern) {
    let mut b = NetBuilder::new();
    b.exposed();
    let till = b.place::<u32>("Till");
    b.seed(till, [7]);
    let (cellar, pour) = match how {
        How::Subnet => {
            let cellar: SubnetRef = b.subnet_place("Cellar", inside);
            let pour = match kind {
                Kind::Tokens => {
                    let jobs = b.port_of::<u32>(cellar, "Jobs");
                    let job = (TakeArc::new(jobs).named("job"),);
                    b.transition("Pour", job, (), |_: Lent<u32>| ())
                        .inline()
                        .id()
                }
                Kind::Amount => {
                    let keg: QuantityRef<i64> = b.quantitative_port_of(cellar, "Keg");
                    b.transition("Pour", (), (), || ())
                        .inline()
                        .amount_arc(keg.take(1).named("beer"))
                        .id()
                }
            };
            (cellar.id(), Some(pour))
        }
        How::Carried => {
            let cellars = b.place_nested::<Net>("Cellar");
            b.stepping(cellars, Stepping::Passive);
            b.seed(cellars, [inside]);
            let pour = (kind == Kind::Tokens).then(|| {
                let taken = TakeArc::new(cellars)
                    .reaching([Reach::new("Jobs").removes(1)])
                    .named("cellar");
                let back = cellars.named("same").passing_on("cellar");
                b.transition("Pour", (taken,), (back,), |cellar: Lent<Net>| {
                    let jobs = cellar.place_ref::<u32>("Jobs").expect("a cellar has jobs");
                    let (oldest, _) = cellar.tokens(jobs.id()).next().expect("a job is left");
                    cellar.net().remove(jobs, oldest)?;
                    Ok::<_, NetError>((cellar.pass_on(),))
                })
                .inline()
                .id()
            });
            (cellars.id(), pour)
        }
    };
    let net = b.build().expect("a tavern");
    let tavern = Tavern {
        how,
        till,
        cellar,
        pour,
    };
    (net, tavern)
}

pub(super) fn tavern(kind: Kind, how: How) -> (Net, Tavern) {
    around(cellar(kind), kind, how)
}

/// What `act` does in the cellar of the tavern `net`.
pub(super) fn inside<R>(net: &mut Net, tavern: &Tavern, act: impl FnOnce(&mut Net) -> R) -> R {
    let went = match tavern.how {
        How::Subnet => net.subnet_scope(tavern.cellar, act),
        How::Carried => {
            let (token, _) = net.tokens(tavern.cellar).next().expect("a cellar");
            net.nested_scope(tavern.cellar, token, |nets| act(nets[0].1))
        }
    };
    went.expect("nothing holds the cellar")
}

fn change(net: &mut Net, tavern: &Tavern, by: By) {
    if by != By::Around {
        inside(net, tavern, tap);
    }
    if by != By::Itself {
        net.fire(tavern.pour).expect("it can launch");
    }
}

/// How the place that holds the cellar's token is told, where one does.
pub(super) fn shelf(how: How) -> usize {
    usize::from(how == How::Carried)
}

// ----- the town ----------------------------------------------------------------------

/// What an observer was told since it was last asked, a line for each event, by the
/// name of its net, and what it wrote down.
#[derive(Default)]
pub(super) struct Told {
    pub(super) lines: Vec<String>,
    pub(super) notes: Notebook,
}

pub(super) type Log = Arc<Mutex<Told>>;

/// `event` of `net` in words: its kind and, where it has one, its place, after the
/// net's name, which is that of its first place.
pub(super) fn line(event: &Event, net: &Net) -> String {
    let (_, first) = net.places().next().expect("a net here has a place");
    let named = match first.name {
        "Jobs" | "Keg" => "cellar",
        "Till" => "tavern",
        "Floor" => "inn",
        "Road" => "town",
        other => other,
    };
    let what = match event {
        Event::Added { place, .. } => format!("added {}", label(net, *place)),
        Event::Removed { place, .. } => format!("removed {}", label(net, *place)),
        Event::Mutated { place, .. } => format!("mutated {}", label(net, *place)),
        Event::AmountAdded { place, amount, .. } => {
            format!("amount added {} {amount}", label(net, *place))
        }
        Event::Launched { .. } => "launched".to_owned(),
        Event::Landed { .. } => "landed".to_owned(),
        Event::Resynced => "resynced".to_owned(),
        other => format!("{other:?}"),
    };
    format!("{named}: {what}")
}

pub(super) fn observed(net: &mut Net) -> (ObserverId, Log) {
    let log = Log::default();
    let kept = Arc::clone(&log);
    let id = net.observe(move |event, _, net| {
        let mut told = kept.lock().unwrap();
        told.lines.push(line(event, net));
        told.notes.write(event, net);
    });
    (id, log)
}

/// A town with a road, which an observer watches from the start.
struct Town {
    net: Net,
    road: PlaceRef<Net>,
    log: Log,
}

fn town() -> Town {
    let mut b = NetBuilder::new();
    b.exposed();
    let road = b.place_nested::<Net>("Road");
    b.stepping(road, Stepping::Passive);
    b.port(road);
    let mut net = b.build().expect("a town");
    let (_, log) = observed(&mut net);
    Town { net, road, log }
}

pub(super) fn drained(log: &Log) -> Vec<String> {
    std::mem::take(&mut log.lock().unwrap().lines)
}

/// The observer that wrote `log` knows what `net` and every net inside it holds.
pub(super) fn known(log: &Log, net: &Net) {
    let wrong = log.lock().unwrap().notes.wrong(net);
    assert!(wrong.is_empty(), "written down, and held: {wrong:?}");
    nets_inside(net)
        .into_iter()
        .for_each(|inner| known(log, inner));
}

impl Town {
    /// Puts `net` on the road: what is told beside its own token.
    fn arrives(&mut self, net: Net) -> Vec<String> {
        drained(&self.log);
        self.net.put(self.road, net);
        let mut told = drained(&self.log);
        assert_eq!(told.remove(0), "town: added Road");
        told
    }

    /// [`arrives`](Town::arrives), the observer knowing then what every net of the
    /// tree holds.
    fn is_told_all(&mut self, net: Net) -> Vec<String> {
        let told = self.arrives(net);
        self.knows_all();
        told
    }

    fn knows_all(&self) {
        nets_inside(&self.net)
            .into_iter()
            .for_each(|net| known(&self.log, net));
    }

    fn leaves(&mut self) -> Net {
        let net = self.net.take(self.road, 1).pop().expect("on the road");
        drained(&self.log);
        net
    }

    /// The observer is told all of the tavern `net`, changed out of sight, which
    /// leaves again.
    fn told_of_once(&mut self, mut net: Net, tavern: &Tavern) -> Net {
        net.put(tavern.till, 8);
        let told = self.is_told_all(net);
        assert!(!told.is_empty() && told.iter().all(|line| !line.contains("resynced")));
        self.leaves()
    }
}

pub(super) fn lines(of: &[(&str, usize)]) -> Vec<String> {
    let each = of.iter();
    each.flat_map(|(line, times)| std::iter::repeat_n((*line).to_owned(), *times))
        .collect()
}

/// All a tavern of one coin and its cellar hold, `left` of the nine there.
fn contents(kind: Kind, how: How, left: usize) -> Vec<String> {
    let mut told = lines(&[
        ("tavern: added Till", 1),
        ("tavern: added Cellar", shelf(how)),
    ]);
    match kind {
        Kind::Tokens => told.extend(lines(&[("cellar: added Jobs", left)])),
        Kind::Amount => told.push(format!("cellar: amount added Keg {left}")),
    }
    told
}

fn left(by: By) -> usize {
    if by == By::Both { 7 } else { 8 }
}

pub(super) fn read_again() -> Vec<String> {
    lines(&[("tavern: resynced", 1), ("cellar: resynced", 1)])
}

// ----- the first time ------------------------------------------------------------------

#[test]
fn a_net_changed_out_of_sight_tells_all_it_and_the_nets_inside_it_hold() {
    for (kind, how, by) in cases() {
        let (mut net, tavern) = tavern(kind, how);
        change(&mut net, &tavern, by);
        let told = town().is_told_all(net);
        assert_eq!(
            told,
            contents(kind, how, left(by)),
            "{kind:?} {how:?} {by:?}"
        );
    }
}

#[test]
fn one_that_takes_another_s_place_is_told_as_one_put_there() {
    for (kind, how, by) in cases() {
        let (mut net, ways) = tavern(kind, how);
        change(&mut net, &ways, by);
        let mut town = town();
        let there = town.net.put(town.road, tavern(kind, how).0);
        drained(&town.log);
        town.net
            .replace(town.road, there, net)
            .expect("it is there");
        let mut told = drained(&town.log);
        assert_eq!(told.remove(0), "town: mutated Road");
        assert_eq!(
            told,
            contents(kind, how, left(by)),
            "{kind:?} {how:?} {by:?}"
        );
        town.knows_all();
    }
}

#[test]
fn one_a_firing_puts_out_is_told_as_one_put_there() {
    for (kind, how, by) in cases() {
        let (mut net, ways) = tavern(kind, how);
        change(&mut net, &ways, by);
        let built = Mutex::new(Some(net));
        let mut b = NetBuilder::new();
        b.exposed();
        let road = b.place_nested::<Net>("Road");
        b.stepping(road, Stepping::Passive);
        let orders = b.place::<String>("Orders");
        b.seed(orders, ["a tavern".to_owned()]);
        let order = (TakeArc::new(orders).named("order"),);
        let build = b
            .transition("Build", order, (road.named("tavern"),), {
                move |_: Lent<String>| (built.lock().unwrap().take().expect("one order"),)
            })
            .inline()
            .id();
        let mut net = b.build().expect("a town");
        let (_, log) = observed(&mut net);
        net.fire(build).expect("it can launch");
        let mut told = drained(&log);
        assert_eq!(told.remove(0), "town: launched");
        // The nets of a token a firing makes are told before its landing.
        let landed = told.iter().position(|line| line == "town: landed");
        told.remove(landed.expect("it landed"));
        assert_eq!(
            told,
            contents(kind, how, left(by)),
            "{kind:?} {how:?} {by:?}"
        );
        for on_the_road in nets_inside(&net) {
            known(&log, on_the_road);
        }
    }
}

#[test]
fn a_change_two_nets_down_is_told_the_first_time_and_as_it_comes_back() {
    for how in [How::Subnet, How::Carried] {
        let (inner, ways) = tavern(Kind::Tokens, how);
        let mut b = NetBuilder::new();
        b.exposed();
        let floor = b.place::<u32>("Floor");
        b.seed(floor, [1]);
        let taverns = match how {
            How::Subnet => b.subnet_place("Tavern", inner).id(),
            How::Carried => {
                let taverns = b.place_nested::<Net>("Tavern");
                b.stepping(taverns, Stepping::Passive);
                b.seed(taverns, [inner]);
                taverns.id()
            }
        };
        let mut inn = b.build().expect("an inn");
        let deep = |inn: &mut Net| match how {
            How::Subnet => inn
                .subnet_scope(taverns, |net| inside(net, &ways, tap))
                .expect("nothing holds it"),
            How::Carried => {
                let (token, _) = inn.tokens(taverns).next().expect("a tavern");
                inn.nested_scope(taverns, token, |nets| inside(nets[0].1, &ways, tap))
                    .expect("nothing holds it")
            }
        };
        deep(&mut inn);
        let mut town = town();
        let mut all = lines(&[("inn: added Floor", 1), ("inn: added Tavern", shelf(how))]);
        all.extend(contents(Kind::Tokens, how, 8));
        assert_eq!(town.is_told_all(inn), all, "{how:?}");
        let mut inn = town.leaves();
        deep(&mut inn);
        let mut again = lines(&[("inn: resynced", 1)]);
        again.extend(read_again());
        assert_eq!(town.is_told_all(inn), again, "{how:?}");
        let inn = town.leaves();
        assert!(town.is_told_all(inn).is_empty(), "{how:?}: told up to here");
    }
}

// ----- as it comes back ------------------------------------------------------------------

#[test]
fn one_told_of_before_and_changed_out_of_sight_says_so_of_each_net_of_its_tree() {
    for (kind, how, by) in cases() {
        let ((net, ways), mut town) = (tavern(kind, how), town());
        let mut net = town.told_of_once(net, &ways);
        change(&mut net, &ways, by);
        let told = town.is_told_all(net);
        assert_eq!(told, read_again(), "{kind:?} {how:?} {by:?}");
        let net = town.leaves();
        assert!(town.is_told_all(net).is_empty(), "told up to here");
    }
}

#[test]
fn one_that_did_not_change_tells_nothing() {
    for (kind, how, _) in cases() {
        let ((net, ways), mut town) = (tavern(kind, how), town());
        assert!(town.arrives(net).is_empty(), "as it was built");
        let net = town.leaves();
        let net = town.told_of_once(net, &ways);
        assert!(town.is_told_all(net).is_empty(), "as it was told");
    }
}

#[test]
fn what_was_told_as_it_happened_is_not_told_again() {
    for (kind, how, by) in cases() {
        let ((net, ways), mut town) = (tavern(kind, how), town());
        let net = town.told_of_once(net, &ways);
        town.arrives(net);
        let (token, _) = town.net.tokens(town.road.id()).next().expect("on the road");
        town.net
            .nested_scope(town.road.id(), token, |nets| change(nets[0].1, &ways, by))
            .expect("nothing holds it");
        assert!(!drained(&town.log).is_empty());
        town.knows_all();
        let net = town.leaves();
        assert!(town.is_told_all(net).is_empty(), "{kind:?} {how:?} {by:?}");
    }
}

#[test]
fn a_net_in_a_token_that_is_known_tells_nothing_as_the_one_around_it_comes_back() {
    let ((net, ways), mut town) = (tavern(Kind::Tokens, How::Carried), town());
    let mut net = town.told_of_once(net, &ways);
    net.put(ways.till, 9);
    assert_eq!(town.is_told_all(net), ["tavern: resynced"]);
}

#[test]
fn a_net_put_in_out_of_sight_is_to_be_read_as_the_one_around_it_comes_back() {
    let ((net, ways), mut town) = (tavern(Kind::Tokens, How::Carried), town());
    let mut net = town.told_of_once(net, &ways);
    let shelf = net.place_ref::<Net>("Cellar").expect("the shelf");
    net.put(shelf, cellar(Kind::Tokens));
    // The cellar put in; the one there before is known.
    assert_eq!(town.is_told_all(net), read_again());
}

#[test]
fn one_that_was_empty_as_it_came_is_to_be_read_again_once_it_holds_something() {
    let mut b = NetBuilder::new();
    b.exposed();
    let till = b.place::<u32>("Till");
    b.seed(till, [7]);
    let mut net = b.build().expect("a till");
    net.take(till, 1);
    let mut town = town();
    assert!(town.is_told_all(net).is_empty(), "it holds nothing to tell");
    let mut net = town.leaves();
    net.put(till, 8);
    assert_eq!(town.is_told_all(net), ["tavern: resynced"]);
}

// ----- a net told of that arrives inside another ----------------------------------------------

/// The cellar, told of with nine jobs, is empty as it arrives in a tavern never told
/// of: with no job to tell, only this says so.
#[test]
fn a_net_told_of_before_that_arrives_in_another_is_to_be_read_again() {
    for by_the_road in [false, true] {
        let ((first, ways), mut town) = (tavern(Kind::Tokens, How::Carried), town());
        let mut first = town.told_of_once(first, &ways);
        let shelf = first.place_ref::<Net>("Cellar").expect("the shelf");
        let mut moved = first.take(shelf, 1).pop().expect("a cellar");
        let jobs = moved.place_ref::<u32>("Jobs").expect("its jobs");
        moved.take(jobs, 9);
        if by_the_road {
            assert_eq!(town.is_told_all(moved), ["cellar: resynced"]);
            continue;
        }
        let (mut second, _) = tavern(Kind::Tokens, How::Carried);
        let shelf = second.place_ref::<Net>("Cellar").expect("the shelf");
        second.take(shelf, 1);
        second.put(shelf, moved);
        assert_eq!(
            town.is_told_all(second),
            [
                "tavern: added Till",
                "tavern: added Cellar",
                "cellar: resynced"
            ]
        );
    }
}

/// The cellar was told of on its own, and is then the subnet of a tavern.
#[test]
fn a_net_told_of_before_that_became_a_subnet_is_to_be_read_again() {
    let mut town = town();
    let mut alone = cellar(Kind::Tokens);
    tap(&mut alone);
    assert_eq!(town.is_told_all(alone).len(), 8);
    let mut alone = town.leaves();
    let jobs = alone.place_ref::<u32>("Jobs").expect("its jobs");
    alone.take(jobs, 8);
    let (mut net, ways) = around(alone, Kind::Tokens, How::Subnet);
    net.put(ways.till, 8);
    assert_eq!(
        town.is_told_all(net),
        [
            "tavern: added Till",
            "tavern: added Till",
            "cellar: resynced"
        ]
    );
}

/// A cellar changed before it was seeded into a tavern is taken out and arrives
/// alone.
#[test]
fn a_net_changed_before_it_was_seeded_is_told_as_it_arrives_alone() {
    let mut inside = cellar(Kind::Tokens);
    tap(&mut inside);
    let (mut net, _) = around(inside, Kind::Tokens, How::Carried);
    let shelf = net.place_ref::<Net>("Cellar").expect("the shelf");
    let alone = net.take(shelf, 1).pop().expect("the cellar");
    assert_eq!(
        town().is_told_all(alone),
        lines(&[("cellar: added Jobs", 8)])
    );
}

// ----- an observer, or a record, of the net's own ------------------------------------------------

/// What the tavern's own observer or record heard off the road was not told to the
/// town.
#[test]
fn what_the_tavern_s_own_observer_or_record_heard_was_not_told_to_the_town() {
    for a_record in [false, true] {
        for (kind, how, by) in cases() {
            let ((net, ways), mut town) = (tavern(kind, how), town());
            let mut net = town.told_of_once(net, &ways);
            if a_record {
                net.record_events(true);
            } else {
                observed(&mut net);
            }
            change(&mut net, &ways, by);
            assert_eq!(
                town.is_told_all(net),
                read_again(),
                "{kind:?} {how:?} {by:?}, a record: {a_record}"
            );
        }
    }
}

/// Never told to the town, though its own observer or record heard all of it.
#[test]
fn one_heard_only_by_its_own_observer_or_record_is_told_whole() {
    for a_record in [false, true] {
        for (kind, how, by) in cases() {
            let (mut net, ways) = tavern(kind, how);
            if a_record {
                net.record_events(true);
            } else {
                observed(&mut net);
            }
            change(&mut net, &ways, by);
            assert_eq!(
                town().is_told_all(net),
                contents(kind, how, left(by)),
                "{kind:?} {how:?} {by:?}, a record: {a_record}"
            );
        }
    }
}

/// The tavern has an observer of its own, and no one watches the road at first.
#[test]
fn one_on_a_road_no_one_watched_is_told_whole_once_someone_does() {
    for (kind, how, by) in cases() {
        let ((mut net, ways), mut town) = (tavern(kind, how), town());
        observed(&mut net);
        let mut quiet = NetBuilder::new();
        quiet.exposed();
        let lane = quiet.place_nested::<Net>("Lane");
        quiet.stepping(lane, Stepping::Passive);
        let mut quiet = quiet.build().expect("a quiet town");
        let there = quiet.put(lane, net);
        quiet
            .nested_scope(lane.id(), there, |nets| change(nets[0].1, &ways, by))
            .expect("nothing holds it");
        let net = quiet.take(lane, 1).pop().expect("the tavern");
        assert_eq!(
            town.is_told_all(net),
            contents(kind, how, left(by)),
            "{kind:?} {how:?} {by:?}"
        );
    }
}

/// The town was told of the cellar, which then changed where only the tavern's own
/// observer heard it, and comes back alone.
#[test]
fn one_changed_since_where_another_observer_heard_it_is_to_be_read_again() {
    let mut town = town();
    let mut alone = cellar(Kind::Tokens);
    tap(&mut alone);
    assert_eq!(town.is_told_all(alone).len(), 8);
    let (mut net, _) = around(town.leaves(), Kind::Tokens, How::Carried);
    let (_, log) = observed(&mut net);
    let shelf = net.place_ref::<Net>("Cellar").expect("the shelf");
    let (token, _) = net.tokens(shelf.id()).next().expect("a cellar");
    net.nested_scope(shelf.id(), token, |nets| tap(nets[0].1))
        .expect("nothing holds it");
    assert_eq!(drained(&log), ["cellar: launched", "cellar: landed"]);
    let alone = net.take(shelf, 1).pop().expect("the cellar");
    assert_eq!(town.is_told_all(alone), ["cellar: resynced"]);
}

// ----- a firing that takes it out ----------------------------------------------------------------

/// A world around the town, whose firings take a tavern from the town's road, a
/// port, out of what the town's observer hears, and put it back.
#[test]
fn one_a_firing_took_out_of_the_observed_net_is_told_as_one_taken_out() {
    for told_before in [false, true] {
        for (kind, how, by) in cases() {
            let (mut net, ways) = tavern(kind, how);
            if told_before {
                net.put(ways.till, 8);
            }
            let Town {
                net: mut inner,
                road,
                log,
            } = town();
            inner.put(road, net);
            let mut b = NetBuilder::new();
            b.exposed();
            let place = b.subnet_place("Town", inner);
            let port = b.port_of::<Net>(place, "Road");
            let yard = b.place_nested::<Net>("Yard");
            b.stepping(yard, Stepping::Passive);
            let out = (TakeArc::new(port).named("tavern"),);
            let on = (yard.named("same").passing_on("tavern"),);
            let leave = b
                .transition("Leave", out, on, |tavern: Lent<Net>| (tavern.pass_on(),))
                .inline()
                .id();
            let back = (TakeArc::new(yard).named("tavern"),);
            let on = (port.named("same").passing_on("tavern"),);
            let come = b
                .transition("Come", back, on, |tavern: Lent<Net>| (tavern.pass_on(),))
                .inline()
                .id();
            let mut world = b.build().expect("a world");
            world.fire(leave).expect("it can launch");
            drained(&log);
            let (token, _) = world.tokens(yard.id()).next().expect("in the yard");
            world
                .nested_scope(yard.id(), token, |nets| change(nets[0].1, &ways, by))
                .expect("nothing holds it");
            assert!(drained(&log).is_empty(), "out of its hearing");
            world.fire(come).expect("it can launch");
            let case = format!("{kind:?} {how:?} {by:?}, told before: {told_before}");
            let told = drained(&log);
            if told_before {
                assert_eq!(told, read_again(), "{case}");
            } else {
                assert_eq!(told, contents(kind, how, left(by)), "{case}");
            }
            let inner = world.subnet(place.id()).expect("the town");
            for net in nets_inside(inner) {
                known(&log, net);
            }
            world.fire(leave).expect("it can launch");
            drained(&log);
            world.fire(come).expect("it can launch");
            assert!(drained(&log).is_empty(), "{case}: told up to here");
        }
    }
}

// ----- a firing that writes into the net it brings ------------------------------------------------

/// What a transition function does in a net it brings, at one place.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Writes {
    Nothing,
    PutsOne,
    RemovesOne,
}

impl Writes {
    pub(super) fn reach(self, place: &str) -> Reach {
        match self {
            Writes::RemovesOne => Reach::new(place).removes(1),
            Writes::Nothing | Writes::PutsOne => Reach::new(place),
        }
    }

    pub(super) fn into(self, net: &Lent<Net>, place: &str) -> Result<(), NetError> {
        let place = net.place_ref::<u32>(place).expect("a place of numbers");
        match self {
            Writes::Nothing => {}
            Writes::PutsOne => drop(net.net().put(place, 10)?),
            Writes::RemovesOne => {
                let (oldest, _) = net.tokens(place.id()).next().expect("one is there");
                net.net().remove(place, oldest)?;
            }
        }
        Ok(())
    }

    /// How many a place of `held` tokens holds after it.
    fn leaves(self, held: usize) -> usize {
        match self {
            Writes::Nothing => held,
            Writes::PutsOne => held + 1,
            Writes::RemovesOne => held - 1,
        }
    }
}

/// [`contents`] of a tavern with `coins` in its `Till`.
pub(super) fn contents_with(coins: usize, kind: Kind, how: How, left: usize) -> Vec<String> {
    let mut told = lines(&[("tavern: added Till", coins)]);
    told.extend(contents(kind, how, left).split_off(1));
    told
}

/// A world that nothing observes around a town whose observer writes `log`: `Come`
/// takes a net from the `Yard` and puts it on the town's road, a port.
struct World {
    net: Net,
    town: PlaceId,
    road: PlaceRef<Net>,
    yard: PlaceRef<Net>,
    come: TransitionId,
    log: Log,
}

/// `Come` takes the net by the arc `taken` makes of the yard, and does `act` in it.
fn world(
    town: Town,
    taken: impl FnOnce(PlaceRef<Net>) -> TakeArc<Net>,
    act: impl Fn(&Lent<Net>) -> Result<(), NetError> + Send + Sync + 'static,
) -> World {
    let mut b = NetBuilder::new();
    b.exposed();
    let place = b.subnet_place("Town", town.net);
    let port = b.port_of::<Net>(place, "Road");
    let yard = b.place_nested::<Net>("Yard");
    b.stepping(yard, Stepping::Passive);
    let on = (port.named("same").passing_on("brought"),);
    let come = b
        .transition("Come", (taken(yard).named("brought"),), on, {
            move |brought: Lent<Net>| {
                act(&brought)?;
                Ok::<_, NetError>((brought.pass_on(),))
            }
        })
        .inline()
        .id();
    World {
        net: b.build().expect("a world"),
        town: place.id(),
        road: town.road,
        yard,
        come,
        log: town.log,
    }
}

impl World {
    /// What the town's observer is told as `Come` brings `net` from the yard, knowing
    /// then what every net on the road holds, and that it was told up to there.
    fn brings(&mut self, net: Net) -> Vec<String> {
        self.net.put(self.yard, net);
        self.comes()
    }

    /// [`brings`](World::brings), with the net in the yard already.
    fn comes(&mut self) -> Vec<String> {
        drained(&self.log);
        self.net.fire(self.come).expect("it can launch");
        let told = drained(&self.log);
        let town = self.net.subnet(self.town).expect("the town");
        assert_eq!(nets_inside(town).len(), 1, "it is on the road");
        for net in nets_inside(town) {
            known(&self.log, net);
        }
        let road = self.road;
        self.net
            .subnet_scope(self.town, |town| {
                let net = town.take(road, 1).pop().expect("on the road");
                town.put(road, net);
            })
            .expect("nothing holds it");
        let again = drained(&self.log);
        assert_eq!(again, ["town: removed Road", "town: added Road"]);
        told
    }
}

/// The tavern changed out of hearing, and the firing that brings it takes a coin
/// from its till, or puts one in: all it holds is told, and that write not by itself.
#[test]
fn one_a_firing_wrote_into_as_it_brought_it_is_told_as_it_stands() {
    for writes in [Writes::PutsOne, Writes::RemovesOne] {
        for told_before in [false, true] {
            for (kind, how, by) in cases() {
                let ((mut net, ways), mut town) = (tavern(kind, how), town());
                if told_before {
                    net = town.told_of_once(net, &ways);
                }
                change(&mut net, &ways, by);
                let mut world = world(
                    town,
                    |yard| TakeArc::new(yard).reaching([writes.reach("Till")]),
                    move |tavern| writes.into(tavern, "Till"),
                );
                let told = world.brings(net);
                let whole = if told_before {
                    read_again()
                } else {
                    contents_with(writes.leaves(1), kind, how, left(by))
                };
                let case = format!("{writes:?} {kind:?} {how:?} {by:?}, told: {told_before}");
                assert_eq!(told, whole, "{case}");
            }
        }
    }
}

/// The same where the firing changes the very place that changed out of hearing: a
/// job put in or removed, or a firing reserved there cancelled, which is how a firing
/// changes an amount in a net it brings, since its function writes none there.
#[test]
fn one_whose_own_jobs_or_keg_the_firing_changed_is_told_as_it_stands() {
    let written = [Writes::PutsOne, Writes::RemovesOne].map(|writes| (Kind::Tokens, writes));
    let cancelled = [Kind::Tokens, Kind::Amount].map(|kind| (kind, Writes::Nothing));
    for (kind, writes) in written.into_iter().chain(cancelled) {
        for told_before in [false, true] {
            let (mut net, mut town) = (cellar(kind), town());
            if told_before {
                tap(&mut net);
                town.is_told_all(net);
                net = town.leaves();
            }
            tap(&mut net);
            let cancels = writes == Writes::Nothing;
            let mut world = world(
                town,
                |yard| {
                    if cancels {
                        TakeArc::new(yard).cancels_reserved()
                    } else {
                        TakeArc::new(yard).reaching([writes.reach("Jobs")])
                    }
                },
                move |cellar| match writes {
                    Writes::Nothing => Ok(()),
                    _ => writes.into(cellar, "Jobs"),
                },
            );
            let there = world.net.put(world.yard, net);
            if cancels {
                let reserved = world
                    .net
                    .nested_scope(world.yard.id(), there, |nets| {
                        let order = nets[0].1.transition_named("Order").expect("it has one");
                        nets[0].1.fire(order).expect("it can be reserved")
                    })
                    .expect("nothing holds it");
                assert!(reserved.is_some_and(|firing| firing.is_reserved()));
            }
            let told = world.comes();
            let whole = match kind {
                _ if told_before => lines(&[("cellar: resynced", 1)]),
                Kind::Tokens => lines(&[("cellar: added Jobs", writes.leaves(8))]),
                Kind::Amount => lines(&[("cellar: amount added Keg 8", 1)]),
            };
            assert_eq!(told, whole, "{kind:?} {writes:?}, told: {told_before}");
        }
    }
}

// ----- a function that moves it into a net it took ------------------------------------------------

/// A transition function moves a tavern that changed into a town the world carries,
/// which has an observer of its own; the function may write into the tavern first. The
/// tavern comes from the world's own yard: a function takes no token out of a net it
/// took.
#[test]
fn one_a_function_moves_into_a_carried_net_is_told_as_it_stands() {
    for writes in [Writes::Nothing, Writes::PutsOne, Writes::RemovesOne] {
        for told_before in [false, true] {
            for (kind, how, by) in cases() {
                let ((mut net, ways), mut town) = (tavern(kind, how), town());
                if told_before {
                    net = town.told_of_once(net, &ways);
                }
                change(&mut net, &ways, by);
                let Town {
                    net: carried,
                    road,
                    log,
                } = town;
                let mut b = NetBuilder::new();
                b.exposed();
                let yard = b.place_nested::<Net>("Yard");
                let towns = b.place_nested::<Net>("Towns");
                b.stepping(yard, Stepping::Passive);
                b.stepping(towns, Stepping::Passive);
                b.seed(yard, [net]);
                b.seed(towns, [carried]);
                let taken = (
                    TakeArc::new(yard)
                        .reaching([writes.reach("Till")])
                        .named("tavern"),
                    TakeArc::new(towns)
                        .reaching([Reach::new("Road").passing_on("tavern")])
                        .named("town"),
                );
                let back = (towns.named("same").passing_on("town"),);
                let moves = b
                    .transition("Move", taken, back, {
                        move |tavern: Lent<Net>, town: Lent<Net>| {
                            writes.into(&tavern, "Till")?;
                            town.net().put_lent(road, tavern)?;
                            Ok::<_, NetError>((town.pass_on(),))
                        }
                    })
                    .inline()
                    .id();
                let mut world = b.build().expect("a world");
                drained(&log);
                world.fire(moves).expect("it can launch");
                let case = format!("{writes:?} {kind:?} {how:?} {by:?}, told: {told_before}");
                let mut told = drained(&log);
                assert_eq!(told.remove(0), "town: added Road", "{case}");
                let whole = if told_before {
                    read_again()
                } else {
                    contents_with(writes.leaves(1), kind, how, left(by))
                };
                assert_eq!(told, whole, "{case}");
                let carried = nets_inside(&world).pop().expect("the town");
                assert_eq!(nets_inside(carried).len(), 1, "it is on the road");
                known(&log, carried);
            }
        }
    }
}

// ----- a record -----------------------------------------------------------------------------------

/// The events a town's record holds beside those of its own, in the words of
/// [`line`], but for the net's name: each with how deep its net is.
fn recorded(net: &mut Net) -> Vec<(usize, &'static str)> {
    fn deep(event: Event, depth: usize) -> (usize, &'static str) {
        match event {
            Event::Nested { event, .. } | Event::Subnet { event, .. } => deep(*event, depth + 1),
            Event::Added { .. } => (depth, "added"),
            Event::AmountAdded { .. } => (depth, "amount added"),
            Event::Resynced => (depth, "resynced"),
            other => panic!("not told here: {other:?}"),
        }
    }
    let events: Vec<Event> = net.drain_events().collect();
    let told = events.into_iter().map(|event| deep(event, 0));
    told.filter(|(depth, _)| *depth > 0).collect()
}

#[test]
fn a_record_holds_what_an_observer_would_be_told() {
    for (kind, how, by) in cases() {
        let (mut net, ways) = tavern(kind, how);
        change(&mut net, &ways, by);
        let mut b = NetBuilder::new();
        b.exposed();
        let road = b.place_nested::<Net>("Road");
        b.stepping(road, Stepping::Passive);
        let mut town = b.build().expect("a town");
        town.record_events(true);
        town.put(road, net);
        let mut all = vec![(1, "added"); 1 + shelf(how)];
        match kind {
            Kind::Tokens => all.extend(vec![(2, "added"); left(by)]),
            Kind::Amount => all.push((2, "amount added")),
        }
        assert_eq!(recorded(&mut town), all, "{kind:?} {how:?} {by:?}");
        let mut net = town.take(road, 1).pop().expect("the tavern");
        town.drain_events().for_each(drop);
        change(&mut net, &ways, by);
        town.put(road, net);
        let again = [(1, "resynced"), (2, "resynced")];
        assert_eq!(recorded(&mut town), again, "{kind:?} {how:?} {by:?}");
    }
}

// ----- told to another ------------------------------------------------------------------

/// A net told to one observer, taken out unchanged and put under another tells
/// nothing there.
#[test]
fn one_told_to_another_observer_and_unchanged_since_tells_nothing() {
    for (kind, how, _) in cases() {
        let ((net, ways), mut first) = (tavern(kind, how), town());
        let net = first.told_of_once(net, &ways);
        assert!(town().arrives(net).is_empty(), "{kind:?} {how:?}");
    }
}
