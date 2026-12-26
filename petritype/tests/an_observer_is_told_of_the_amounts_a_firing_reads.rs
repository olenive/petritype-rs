//! An event of a firing that reads an amount tells it beside what the firing
//! takes and puts, with the place's level as the event left it; a survey, which
//! holds nothing, is not told.

use petritype::{
    AmountDoes, AnyAmount, AnyLevel, Event, FiringAmount, Level, LevelBuilder, Net, NetBuilder,
    PlaceId, TransitionId,
};

struct Pouring {
    net: Net,
    /// `Vat`, `Keg` and `Tank`.
    places: [PlaceId; 3],
    pour: TransitionId,
}

/// `Pour` reads 3 of the 4 in `Keg`, surveys `Vat` (9), takes 2 and reads 5
/// there, is inhibited by `Tank` (0 of 9), and puts 2 into it.
fn pouring(fails: bool, waits: bool) -> Pouring {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    b.seed_amount(vat, 9);
    let keg = b.quantitative_place::<i64>("Keg");
    b.seed_amount(keg, 4);
    let tank = b.quantitative_place::<i64>("Tank");
    b.capacity(tank, 9);
    let mut pour = b.transition("Pour", (), (), move || {
        if fails {
            return Err(std::io::Error::other("the gauge is broken"));
        }
        Ok(())
    });
    pour.amount_arc(keg.read(3).named("low"))
        .amount_arc(vat.survey().named("rest"))
        .amount_arc(vat.take(2).named("syrup"))
        .amount_arc(vat.read(5).named("gauge"))
        .amount_arc(tank.inhibit_from(9).named("full"))
        .amount_arc(tank.put(2).named("mix"))
        .inline();
    if waits {
        pour.waits_for_launch();
    }
    let pour = pour.id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    Pouring {
        net,
        places: [vat.id(), keg.id(), tank.id()],
        pour,
    }
}

impl Pouring {
    /// What it takes, what it reads and what it puts, each in the order
    /// declared, with the levels of `Vat`, `Keg` and `Tank`.
    fn told(&self, levels: [LevelBuilder<i64>; 3]) -> Vec<FiringAmount> {
        let of = |arc: &str, at: usize, does, amount| FiringAmount {
            arc: arc.to_owned(),
            place: self.places[at],
            does,
            amount: AnyAmount::Whole(amount),
            level: AnyLevel::Whole(levels[at].build().unwrap()),
        };
        vec![
            of("syrup", 0, AmountDoes::Take, 2),
            of("low", 1, AmountDoes::Read, 3),
            of("gauge", 0, AmountDoes::Read, 5),
            of("mix", 2, AmountDoes::Put, 2),
        ]
    }

    fn held(&self) -> Vec<FiringAmount> {
        self.told([
            Level::of(7).out(2).reading(5),
            Level::of(4).reading(3),
            Level::of(0).coming(2).capacity(9),
        ])
    }

    fn fire(&mut self) -> Vec<Event> {
        self.net.fire(self.pour).unwrap();
        self.net.drain_events().collect()
    }
}

#[test]
fn a_launch_and_a_landing_tell_what_the_firing_reads() {
    let mut pouring = pouring(false, false);
    let told = pouring.fire();
    let [
        Event::Launched {
            amounts: launched, ..
        },
        Event::Landed {
            amounts: landed, ..
        },
    ] = &told[..]
    else {
        panic!("other events: {told:?}")
    };
    assert_eq!(*launched, pouring.held());
    let after = [Level::of(7), Level::of(4), Level::of(2).capacity(9)];
    assert_eq!(*landed, pouring.told(after));
}

#[test]
fn a_failure_tells_the_level_with_the_read_gone() {
    let mut pouring = pouring(true, false);
    let told = pouring.fire();
    let failed: Vec<_> = told
        .iter()
        .filter_map(|event| match event {
            Event::Failed { amounts, .. } => Some(amounts.clone()),
            _ => None,
        })
        .collect();
    let after = [Level::of(9), Level::of(4), Level::of(0).capacity(9)];
    assert_eq!(failed, [pouring.told(after)]);
}

#[test]
fn a_reservation_tells_what_the_firing_reads_from_then_on() {
    let mut pouring = pouring(false, true);
    let told = pouring.fire();
    let [Event::Reserved { amounts, .. }] = &told[..] else {
        panic!("other events: {told:?}")
    };
    assert_eq!(*amounts, pouring.held());
}

#[test]
fn a_firing_that_only_surveys_moves_and_holds_nothing_and_tells_none() {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    b.seed_amount(vat, 9);
    let look = b
        .transition("Look", (), (), || ())
        .amount_arc(vat.survey().named("rest"))
        .amount_arc(vat.inhibit_from(9).named("full"))
        .inline()
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    let refused = net.fire(look);
    assert!(refused.is_err(), "9 is not less than 9");

    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    b.seed_amount(vat, 9);
    let look = b
        .transition("Look", (), (), || ())
        .amount_arc(vat.survey().named("rest"))
        .amount_arc(vat.inhibit_from(10).named("full"))
        .inline()
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    net.fire(look).unwrap();
    let told: Vec<_> = net.drain_events().collect();
    assert_eq!(told.len(), 2);
    for event in told {
        match event {
            Event::Launched { amounts, .. } | Event::Landed { amounts, .. } => {
                assert_eq!(amounts, []);
            }
            other => panic!("another event: {other:?}"),
        }
    }
}
