//! A net that a firing brings to where an observer hears of it is told as it stands
//! also where the same firing writes into it, or moves another into it, whoever else
//! heard of it before (`rules/from-outside.md` 8): all it holds where it was never told
//! of, that it is to be read again where it was. The write alone would say nothing of
//! the rest, and beside the whole it would be told twice.
//!
//! A world that nothing observes is around two towns, each with a road that is a port,
//! and has a yard.

use petritype::{
    Event, Inside, Lent, Net, NetBuilder, NetError, NetId, Observing, PlaceId, PlaceRef, Reach,
    Stepping, TakeArc, TransitionId,
};

use super::a_net_that_arrives_is_told_as_it_stands::{
    How, Kind, Log, Writes, around, cellar, contents_with, drained, inside, known, line, lines,
    observed, read_again, shelf, tap, tavern,
};
use crate::support::notebook::nets_inside;

// ----- the nets --------------------------------------------------------------------

const KINDS: [Kind; 2] = [Kind::Tokens, Kind::Amount];
const HOWS: [How; 2] = [How::Subnet, How::Carried];

/// What the firing changes in a net it took.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Does {
    Nothing,
    Takes,
    Puts,
    /// It cancels what is reserved there, at any depth: the one way a firing changes an
    /// amount in a net it took.
    Cancels,
}

impl Does {
    fn writes(self) -> Writes {
        match self {
            Does::Takes => Writes::RemovesOne,
            Does::Puts => Writes::PutsOne,
            Does::Nothing | Does::Cancels => Writes::Nothing,
        }
    }

    /// The arc that takes the net, `place` the one written there.
    fn arc(self, from: PlaceRef<Net>, place: &str) -> TakeArc<Net> {
        match self {
            Does::Nothing => TakeArc::new(from),
            Does::Cancels => TakeArc::new(from).cancels_reserved(),
            Does::Takes | Does::Puts => TakeArc::new(from).reaching([self.writes().reach(place)]),
        }
    }

    fn within(self, net: &Lent<Net>, place: &str) -> Result<(), NetError> {
        match self {
            Does::Nothing | Does::Cancels => Ok(()),
            Does::Takes | Does::Puts => self.writes().into(net, place),
        }
    }

    /// How the net it is done in tells it by itself, from its start; nothing is.
    fn written(self, net: &str, place: &str) -> String {
        match self {
            Does::Nothing => String::new(),
            Does::Takes => format!("{net}: removed {place}"),
            Does::Puts => format!("{net}: added {place}"),
            Does::Cancels => "cellar: Failed".to_owned(),
        }
    }

    /// How many a place of `held` holds after it.
    fn leaves(self, held: usize) -> usize {
        match self {
            Does::Nothing | Does::Cancels => held,
            Does::Takes => held - 1,
            Does::Puts => held + 1,
        }
    }
}

/// Reserves a firing of the cellar `net`, which holds one of what is there.
fn reserve(net: &mut Net) {
    let order = net.transition_named("Order").expect("a cellar has one");
    let reserved = net.fire(order).expect("it can be reserved");
    assert!(reserved.is_some_and(|firing| firing.is_reserved()));
}

// ----- the world ---------------------------------------------------------------------

/// The places of a world that hold taverns: the roads of its two towns, as it has them,
/// and its yard.
#[derive(Debug, Clone, Copy)]
struct Spots {
    road: PlaceRef<Net>,
    elsewhere: PlaceRef<Net>,
    yard: PlaceRef<Net>,
}

struct World {
    net: Net,
    town: PlaceId,
    spots: Spots,
    fires: TransitionId,
}

fn town() -> Net {
    let mut b = NetBuilder::new();
    b.exposed();
    let road = b.place_nested::<Net>("Road");
    b.stepping(road, Stepping::Passive);
    b.port(road);
    b.build().expect("a town")
}

fn world(
    [town, elsewhere]: [Net; 2],
    declare: impl FnOnce(&mut NetBuilder, Spots) -> TransitionId,
) -> World {
    let mut b = NetBuilder::new();
    b.exposed();
    let town = b.subnet_place("Town", town);
    let other = b.subnet_place("Elsewhere", elsewhere);
    let yard = b.place_nested::<Net>("Yard");
    b.stepping(yard, Stepping::Passive);
    let spots = Spots {
        road: b.port_of(town, "Road"),
        elsewhere: b.port_of(other, "Road"),
        yard,
    };
    let fires = declare(&mut b, spots);
    World {
        net: b.build().expect("a world"),
        town: town.id(),
        spots,
        fires,
    }
}

/// `Bring` takes a tavern from `from`, does `does` in it and passes it on to `to`.
fn brings(b: &mut NetBuilder, from: PlaceRef<Net>, to: PlaceRef<Net>, does: Does) -> TransitionId {
    let taken = (does.arc(from, "Till").named("brought"),);
    let on = (to.named("same").passing_on("brought"),);
    b.transition("Bring", taken, on, move |brought: Lent<Net>| {
        does.within(&brought, "Till")?;
        Ok::<_, NetError>((brought.pass_on(),))
    })
    .inline()
    .id()
}

impl World {
    fn town(&self) -> &Net {
        self.net.subnet(self.town).expect("the town")
    }

    /// Does `act` in the one net at `spot`.
    fn at(&mut self, spot: PlaceRef<Net>, act: impl FnOnce(&mut Net)) {
        let (token, _) = self.net.tokens(spot.id()).next().expect("one is there");
        self.net
            .nested_scope(spot.id(), token, |nets| act(nets[0].1))
            .expect("nothing holds it");
    }

    fn fire(&mut self) {
        let fired = self.net.fire(self.fires).expect("it does not fail");
        assert!(fired.is_some(), "it can launch");
    }
}

// ----- how the town hears --------------------------------------------------------------

/// The town's own way of hearing: an observer, or its record, read into the same notes.
#[derive(Debug, Clone, Copy, PartialEq)]
enum By {
    Observer,
    Record,
}

struct Ear {
    by: By,
    log: Log,
}

/// Has `town` hear by `by` from now on.
fn ear(town: &mut Net, by: By) -> Ear {
    let log = match by {
        By::Observer => observed(town).1,
        By::Record => {
            town.record_events(true);
            Log::default()
        }
    };
    Ear { by, log }
}

/// The net `id` in the tree of `net`.
fn found(net: &Net, id: NetId) -> Option<&Net> {
    if net.id() == id {
        return Some(net);
    }
    nets_inside(net).into_iter().find_map(|net| found(net, id))
}

/// Writes down what the record of `net` holds, each event by the net it is of, while
/// that is still in the tree.
fn read_record(net: &mut Net, log: &Log) {
    let events: Vec<Event> = net.drain_events().collect();
    let mut told = log.lock().unwrap();
    for event in &events {
        let (mut event, mut of) = (event, net.id());
        while let Event::Nested {
            nested_id,
            event: inner,
            ..
        }
        | Event::Subnet {
            nested_id,
            event: inner,
            ..
        } = event
        {
            (event, of) = (inner, *nested_id);
        }
        if let Some(of) = found(net, of) {
            told.lines.push(line(event, of));
            told.notes.write(event, of);
        }
    }
}

impl Ear {
    /// What it was told since it was last asked of the nets on the road, and not of the
    /// town itself.
    fn told(&self, world: &mut World) -> Vec<String> {
        if self.by == By::Record {
            let town = world
                .net
                .subnet_scope(world.town, |net| read_record(net, &self.log));
            town.expect("nothing holds the town");
        }
        let mut told = drained(&self.log);
        told.retain(|line| !line.starts_with("town:"));
        told
    }

    /// It knows what every net on the road holds, and there is `one`.
    fn knows_all(&self, world: &World) {
        let there = nets_inside(world.town());
        assert_eq!(there.len(), 1, "it is on the road");
        there.into_iter().for_each(|net| known(&self.log, net));
    }
}

/// Who else hears of the tavern, before it comes and as it does.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Hears {
    NoOne,
    ItsObserver,
    ItsRecord,
    /// The other town, which has an observer: the tavern is brought from its road.
    AnotherTown,
}

const HEARS: [Hears; 4] = [
    Hears::NoOne,
    Hears::ItsObserver,
    Hears::ItsRecord,
    Hears::AnotherTown,
];

// ----- a firing brings a net and writes into it ------------------------------------------

/// The tavern's cellar changed out of the town's hearing, and the firing that brings
/// the tavern writes into it.
fn brought(by: By, hears: Hears, told_before: bool, does: Does, kind: Kind, how: How) {
    let case = format!("{by:?} {hears:?} told: {told_before} {does:?} {kind:?} {how:?}");
    let (mut here, mut there) = (town(), town());
    let ear = ear(&mut here, by);
    if hears == Hears::AnotherTown {
        observed(&mut there);
    }
    let source = |spots: Spots| match hears {
        Hears::AnotherTown => spots.elsewhere,
        _ => spots.yard,
    };
    let mut world = world([here, there], |b, spots| {
        brings(b, source(spots), spots.road, does)
    });
    let (from, road) = (source(world.spots), world.spots.road);
    let (mut net, ways) = tavern(kind, how);
    if told_before {
        inside(&mut net, &ways, tap);
        world.net.put(road, net);
        let all = contents_with(1, kind, how, 8);
        assert_eq!(ear.told(&mut world), all, "{case}, the first time");
        net = world.net.take(road, 1).pop().expect("on the road");
    }
    let own = match hears {
        Hears::ItsObserver => Some(observed(&mut net).1),
        Hears::ItsRecord => {
            net.record_events(true);
            None
        }
        _ => None,
    };
    inside(&mut net, &ways, tap);
    net.drain_events().for_each(drop);
    world.net.put(from, net);
    if does == Does::Cancels {
        world.at(from, |net| inside(net, &ways, reserve));
        world.at(from, |net| net.drain_events().for_each(drop));
    }
    own.iter().for_each(|own| drop(drained(own)));
    assert!(ear.told(&mut world).is_empty(), "{case}: out of hearing");
    world.fire();
    let told = ear.told(&mut world);
    if (hears, does, told_before) == (Hears::AnotherTown, Does::Cancels, false) {
        // A cancel is heard where the net was taken from, so the other town was told of
        // all of the tavern up to its arrival here, and such a net tells nothing: see
        // `one_told_to_another_observer_and_unchanged_since_tells_nothing`.
        assert!(told.is_empty(), "{case}: {told:?}");
        return;
    }
    if told_before || hears == Hears::AnotherTown {
        assert_eq!(told, read_again(), "{case}");
    } else {
        let left = contents_with(does.leaves(1), kind, how, 8);
        assert_eq!(told, left, "{case}");
    }
    ear.knows_all(&world);
    let written = does.written("tavern", "Till");
    if let Some(own) = own {
        let heard = drained(&own);
        assert!(heard[0].starts_with(&written), "{case}: {heard:?}");
    }
    if hears == Hears::ItsRecord {
        let log = Log::default();
        world.at(road, |net| read_record(net, &log));
        let heard = drained(&log);
        assert!(heard[0].starts_with(&written), "{case}: {heard:?}");
    }
}

fn each_brought(by: By) {
    for hears in HEARS {
        for told_before in [false, true] {
            for does in [Does::Takes, Does::Puts, Does::Cancels] {
                for kind in KINDS {
                    for how in HOWS {
                        brought(by, hears, told_before, does, kind, how);
                    }
                }
            }
        }
    }
}

#[test]
fn one_a_firing_brings_and_writes_into_is_told_whole_whoever_else_hears_of_it() {
    each_brought(By::Observer);
}

#[test]
fn the_town_s_record_holds_what_its_observer_would_be_told() {
    each_brought(By::Record);
}

/// A net no one changed before: the firing's own write is what makes it news.
#[test]
fn one_unchanged_since_it_was_built_is_told_whole_as_the_firing_changes_it() {
    for by in [By::Observer, By::Record] {
        for (hears, firings_alone) in [(false, false), (true, false), (true, true)] {
            for (kind, how) in KINDS.into_iter().zip(HOWS) {
                let mut here = town();
                let ear = ear(&mut here, by);
                let mut world = world([here, town()], |b, spots| {
                    brings(b, spots.yard, spots.road, Does::Puts)
                });
                let (mut net, _) = tavern(kind, how);
                if hears {
                    observed(&mut net);
                }
                if firings_alone {
                    let how = Observing::from(Inside::No);
                    world.net.observe_with(|_, _, _| {}, how);
                }
                world.net.put(world.spots.yard, net);
                world.fire();
                let all = contents_with(2, kind, how, 9);
                let case = format!("{by:?} {kind:?} own: {hears} world: {firings_alone}");
                assert_eq!(ear.told(&mut world), all, "{case}");
                ear.knows_all(&world);
            }
        }
    }
}

/// Taken from the town's road and passed back to it: the world's observer hears the
/// write alone. The town's own is told no write that a firing around it makes in a net it
/// took, and so is told that the tavern is to be read again; a cancel it hears.
#[test]
fn one_that_stays_in_hearing_is_told_once_of_what_the_firing_writes() {
    for (by, world_hears) in [
        (By::Observer, true),
        (By::Observer, false),
        (By::Record, false),
    ] {
        for does in [Does::Takes, Does::Puts, Does::Cancels] {
            for kind in KINDS {
                for how in HOWS {
                    let case = format!("{by:?} world: {world_hears} {does:?} {kind:?} {how:?}");
                    let mut here = town();
                    let mut ear = ear(&mut here, by);
                    let mut world = world([here, town()], |b, spots| {
                        brings(b, spots.road, spots.road, does)
                    });
                    if world_hears {
                        ear.log = observed(&mut world.net).1;
                    }
                    let (mut net, ways) = tavern(kind, how);
                    inside(&mut net, &ways, tap);
                    let road = world.spots.road;
                    world.net.put(road, net);
                    if does == Does::Cancels {
                        world.at(road, |net| inside(net, &ways, reserve));
                    }
                    ear.told(&mut world);
                    world.fire();
                    let mut told = ear.told(&mut world);
                    // Less the world's own launch and landing.
                    told.retain(|line| !line.starts_with("Town:"));
                    if does == Does::Cancels {
                        assert_eq!(told.len(), 1, "{case}: {told:?}");
                        assert!(told[0].starts_with("cellar: Failed"), "{case}: {told:?}");
                    } else if world_hears {
                        assert_eq!(told, [does.written("tavern", "Till")], "{case}");
                    } else {
                        // A cellar in a token is known; a subnet is read with its net.
                        let again = read_again().into_iter().take(2 - shelf(how));
                        assert_eq!(told, again.collect::<Vec<_>>(), "{case}");
                    }
                    ear.knows_all(&world);
                }
            }
        }
    }
}

/// The program changes a tavern on the town's road from the world: the town's record
/// holds it as its observer hears it, and so does the world's, each once.
#[test]
fn a_record_holds_what_happens_in_a_net_at_a_port_as_it_is_reached_from_around() {
    for by in [By::Observer, By::Record] {
        for world_records in [false, true] {
            for (kind, how) in KINDS.into_iter().zip(HOWS) {
                let mut here = town();
                let ear = ear(&mut here, by);
                let mut world = world([here, town()], |b, spots| {
                    brings(b, spots.yard, spots.road, Does::Nothing)
                });
                world.net.record_events(world_records);
                let (net, ways) = tavern(kind, how);
                let road = world.spots.road;
                world.net.put(road, net);
                let around = Log::default();
                read_record(&mut world.net, &around);
                drained(&around);
                ear.told(&mut world);
                world.at(road, |net| inside(net, &ways, tap));
                let heard = ["cellar: launched", "cellar: landed"];
                let case = format!("{by:?} {kind:?}, the world records: {world_records}");
                assert_eq!(ear.told(&mut world), heard, "{case}");
                read_record(&mut world.net, &around);
                let expected: &[&str] = if world_records { &heard } else { &[] };
                assert_eq!(drained(&around), expected, "{case}");
            }
        }
    }
}

// ----- a function moves a net into one that is watched --------------------------------------

/// `Stock` takes a cellar from the yard, or from the road of the other town, and a
/// tavern with none from `from`, moves the cellar into it and passes it on to `to`.
fn stocks(
    b: &mut NetBuilder,
    cellars: PlaceRef<Net>,
    [from, to]: [PlaceRef<Net>; 2],
    does: Does,
) -> TransitionId {
    let taken = (
        does.arc(cellars, "Jobs").named("moved"),
        TakeArc::new(from)
            .reaching([Reach::new("Cellar").passing_on("moved")])
            .named("tavern"),
    );
    let on = (to.named("same").passing_on("tavern"),);
    b.transition(
        "Stock",
        taken,
        on,
        move |moved: Lent<Net>, tavern: Lent<Net>| {
            does.within(&moved, "Jobs")?;
            let shelf = tavern.place_ref::<Net>("Cellar").expect("the shelf");
            tavern.net().put_lent(shelf, moved)?;
            Ok::<_, NetError>((tavern.pass_on(),))
        },
    )
    .inline()
    .id()
}

/// A tavern of one coin whose place for a cellar is empty.
fn empty(kind: Kind) -> (Net, PlaceRef<Net>) {
    let (mut net, _) = around(cellar(kind), kind, How::Carried);
    let shelf = net.place_ref::<Net>("Cellar").expect("the shelf");
    net.take(shelf, 1);
    (net, shelf)
}

/// Where the tavern is that the cellar is moved into.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Into {
    /// In the yard, where its own observer alone hears of it.
    ItsObserver,
    OnTheRoad,
    Both,
    /// It comes from the yard to the road with this firing, heard by no one before.
    Brought,
    BroughtWithItsObserver,
}

impl Into {
    fn spots(self, spots: Spots) -> [PlaceRef<Net>; 2] {
        match self {
            Into::ItsObserver => [spots.yard, spots.yard],
            Into::OnTheRoad | Into::Both => [spots.road, spots.road],
            Into::Brought | Into::BroughtWithItsObserver => [spots.yard, spots.road],
        }
    }

    fn has_its_observer(self) -> bool {
        !matches!(self, Into::OnTheRoad | Into::Brought)
    }
}

const INTO: [Into; 5] = [
    Into::ItsObserver,
    Into::OnTheRoad,
    Into::Both,
    Into::Brought,
    Into::BroughtWithItsObserver,
];

/// A cellar that changed out of hearing is moved into a tavern, written into before it
/// moves or not at all: a function's loan of a net is spent as it moves it. `cellar_hears`:
/// it has an observer of its own, which hears that write and says nothing of it to others.
fn moved(by: By, into: Into, told_before: bool, cellar_hears: bool, does: Does, kind: Kind) {
    let case = format!(
        "{by:?} {into:?} told: {told_before} the cellar's own: {cellar_hears} {does:?} {kind:?}"
    );
    let mut here = town();
    let ear = ear(&mut here, by);
    let mut world = world([here, town()], |b, spots| {
        stocks(b, spots.elsewhere, into.spots(spots), does)
    });
    // It hears of its own firings alone.
    let alone = Observing::from(Inside::No);
    world.net.observe_with(|_, _, _| {}, alone);
    let Spots {
        road, elsewhere, ..
    } = world.spots;
    let [from, to] = into.spots(world.spots);
    let mut moved = cellar(kind);
    tap(&mut moved);
    let (mut net, shelf) = empty(kind);
    let own = into.has_its_observer().then(|| {
        let log = observed(&mut net).1;
        log.lock().unwrap().notes.read(&net);
        log
    });
    if told_before {
        if into == Into::ItsObserver {
            net.put(shelf, moved);
            moved = net.take(shelf, 1).pop().expect("the cellar");
        } else {
            world.net.put(road, moved);
            moved = world.net.take(road, 1).pop().expect("the cellar");
        }
        tap(&mut moved);
    }
    world.net.put(from, net);
    let its = cellar_hears.then(|| observed(&mut moved).1);
    world.net.put(elsewhere, moved);
    if does == Does::Cancels {
        world.at(elsewhere, reserve);
    }
    ear.told(&mut world);
    own.iter().chain(&its).for_each(|log| drop(drained(log)));
    world.fire();

    let left = does.leaves(if told_before { 7 } else { 8 });
    let mut whole = contents_with(1, kind, How::Carried, left);
    let mut of_the_cellar = whole.split_off(2);
    if told_before {
        of_the_cellar = lines(&[("cellar: resynced", 1)]);
    }
    let told = ear.told(&mut world);
    match into {
        Into::ItsObserver => assert!(told.is_empty(), "{case}: {told:?}"),
        Into::OnTheRoad | Into::Both => assert_eq!(told, read_again(), "{case}"),
        Into::Brought | Into::BroughtWithItsObserver => {
            whole.extend(of_the_cellar.clone());
            assert_eq!(told, whole, "{case}");
        }
    }
    if into != Into::ItsObserver {
        ear.knows_all(&world);
    }
    if let Some(own) = own {
        let heard = drained(&own);
        assert_eq!(heard[0], "tavern: added Cellar", "{case}");
        let after = &heard[1..=of_the_cellar.len()];
        assert_eq!(after, of_the_cellar, "{case}");
        // As the tavern arrives where the town hears, its own observer is told what the
        // town is.
        assert_eq!(heard[1 + of_the_cellar.len()..], told, "{case}");
        world.at(to, |net| known(&own, net));
    }
    if let Some(its) = its {
        let heard = drained(&its);
        let written = does.written("cellar", "Jobs");
        assert!(heard[0].starts_with(&written), "{case}: {heard:?}");
    }
}

#[test]
fn one_moved_into_a_net_that_is_watched_or_comes_to_be_is_told_whole_and_once() {
    for by in [By::Observer, By::Record] {
        for into in INTO {
            for told_before in [false, true] {
                for cellar_hears in [false, true] {
                    for does in [Does::Nothing, Does::Takes, Does::Puts, Does::Cancels] {
                        moved(by, into, told_before, cellar_hears, does, Kind::Tokens);
                    }
                    // A function writes no amount in a net it took.
                    for does in [Does::Nothing, Does::Cancels] {
                        moved(by, into, told_before, cellar_hears, does, Kind::Amount);
                    }
                }
            }
        }
    }
}
