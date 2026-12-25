//! A designer tests a binding function without a net, as in the Python
//! library: `Candidates::new(tokens, level)` and `Level::of` with the
//! figures of a level make what the engine would hand it. A level
//! whose figures contradict each other, which no place has, is refused,
//! naming what contradicts what.

use std::sync::{Arc, Mutex};

use petritype::{
    BindingFunction, Candidates, Lent, Level, LevelRefusal, LevelRefused, NetBuilder, ResetArc,
};

/// As many parcels as the van has room for, the heaviest first, leaving
/// the shelf's own minimum.
fn heaviest_that_fit<'a>(
    parcels: Candidates<'a, u32>,
    van: &Level<i64>,
) -> Option<(Vec<&'a u32>,)> {
    let most = parcels.level().available.min(van.room.unwrap_or(i64::MAX));
    let mut heaviest = parcels.to_vec();
    heaviest.sort_by(|a, b| b.cmp(a));
    heaviest.truncate(usize::try_from(most).expect("0 or more"));
    (!heaviest.is_empty()).then_some((heaviest,))
}

/// The function answers hand-built values as it answers what a net hands
/// it, and what the net handed is the level the steps make.
#[test]
fn a_binding_function_answers_hand_built_values_as_it_does_a_net() {
    let shelf = Level::of(4)
        .minimum(1)
        .build()
        .expect("a shelf that keeps 1");
    let van = Level::of(1)
        .capacity(3)
        .build()
        .expect("a van with room for 2");
    let tokens = [3, 9, 4, 8];
    let handed: Vec<&u32> = tokens.iter().collect();
    let parcels = Candidates::new(&handed, &shelf);
    assert_eq!((parcels.len(), *parcels.level()), (4, shelf));
    assert!(
        std::ptr::eq(parcels[1], &tokens[1]),
        "the tokens themselves"
    );
    assert_eq!(heaviest_that_fit(parcels, &van), Some((vec![&9, &8],)));
    let full = Level::of(3).capacity(3).build().expect("a full van");
    assert_eq!(heaviest_that_fit(parcels, &full), None);

    let seen = Arc::new(Mutex::new(Vec::new()));
    let sees = Arc::clone(&seen);
    fn deciding<F>(f: F) -> F
    where
        F: for<'a> Fn(Candidates<'a, u32>, &Level<i64>) -> Option<(Vec<&'a u32>,)>,
    {
        f
    }
    let mut b = NetBuilder::new();
    let on_shelf = b.place::<u32>("Shelf");
    let in_van = b.place::<u32>("Van");
    b.minimum(on_shelf, 1);
    b.capacity(in_van, 3);
    b.seed(on_shelf, tokens);
    b.seed(in_van, [1]);
    b.transition(
        "Load",
        (ResetArc::new(on_shelf).named("parcels"),),
        (in_van.named("van").passing_on("parcels"),),
        |parcels: Vec<Lent<u32>>| (parcels.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),),
    )
    .inline()
    .binding_function(BindingFunction::function(
        "heaviest_that_fit",
        ("parcels", "van"),
        ("parcels",),
        deciding(move |parcels, van| {
            sees.lock().unwrap().push((*parcels.level(), *van));
            heaviest_that_fit(parcels, van)
        }),
    ));
    let mut net = b.build().expect("a net");
    net.check_kept_answers(false);
    net.fire(None).expect("not refused").expect("Load fires");
    let loaded: Vec<u32> = net
        .tokens(in_van.id())
        .map(|(id, _)| *net.token::<u32>(in_van.id(), id).expect("a parcel"))
        .collect();
    assert_eq!(loaded, [1, 9, 8]);
    assert_eq!(seen.lock().unwrap()[0], (shelf, van));
}

/// A level of what is present, out and coming, its minimum and its capacity,
/// with what is available and the room as stated, `None` being left out.
fn level(
    (amount, out, coming, minimum, capacity, available, room): Figures,
) -> Result<Level<i64>, LevelRefused> {
    let mut level = Level::of(amount)
        .out(out)
        .coming(coming)
        .minimum(minimum)
        .available(available);
    if let Some(capacity) = capacity {
        level = level.capacity(capacity);
    }
    if let Some(room) = room {
        level = level.room(room);
    }
    level.build()
}

type Figures = (i64, i64, i64, i64, Option<i64>, i64, Option<i64>);

/// Each contradiction, by what it names, and in words.
#[test]
fn a_level_whose_figures_contradict_each_other_is_refused() {
    use LevelRefusal as R;
    let below = |figure, value| R::BelowZero { figure, value };
    let cases: [(Figures, LevelRefusal, &str); 15] = [
        (
            (3, 0, 1, 5, Some(5), -2, Some(1)),
            below("available", -2),
            "a level says that what is available is -2: only what is present, the minimum and the \
             capacity may be below 0",
        ),
        ((3, -1, 1, 0, Some(5), 3, Some(1)), below("out", -1), ""),
        ((3, 0, -1, 0, Some(5), 3, Some(2)), below("coming", -1), ""),
        ((3, 0, 3, 0, Some(5), 3, Some(-1)), below("room", -1), ""),
        (
            (1, 0, 0, 4, Some(3), 0, Some(2)),
            R::InvalidCapacity {
                capacity: 3,
                minimum: 4,
            },
            "a level of capacity 3 and minimum 4: no minimum is above the capacity",
        ),
        (
            (4, 2, 0, 0, Some(5), 4, Some(0)),
            R::OverCapacity {
                amount: 4,
                out: 2,
                capacity: 5,
            },
            "a level of 4 present and 2 out is over its capacity of 5: a place holds both within it",
        ),
        (
            (6, 0, 0, 0, Some(5), 6, Some(0)),
            R::PresentOverCapacity {
                amount: 6,
                capacity: 5,
            },
            "a level of 6 present is over its capacity of 5",
        ),
        (
            (3, 0, 1, 0, None, 3, None),
            R::ComingWithoutCapacity { coming: 1 },
            "a level without a capacity has 1 coming: room is reserved under a capacity alone",
        ),
        (
            (3, 0, 1, 1, Some(5), 3, Some(1)),
            R::AvailableDiffers {
                available: 3,
                amount: 3,
                minimum: 1,
                reading: None,
                expected: 2,
            },
            "a level of 3 present and minimum 1 has 2 available, what is present above its \
             minimum, not 3",
        ),
        (
            (1, 0, 0, 2, None, 1, None),
            R::AvailableDiffers {
                available: 1,
                amount: 1,
                minimum: 2,
                reading: None,
                expected: 0,
            },
            "",
        ),
        (
            (3, 0, 1, 0, Some(5), 3, Some(2)),
            R::RoomDiffers {
                room: Some(2),
                expected: Some(1),
            },
            "a level has a room of 1, its capacity less what is present, out and coming, not 2",
        ),
        (
            (3, 1, 0, 0, Some(5), 3, Some(2)),
            R::RoomDiffers {
                room: Some(2),
                expected: Some(1),
            },
            "",
        ),
        (
            (3, 0, 4, 0, Some(5), 3, Some(1)),
            R::RoomDiffers {
                room: Some(1),
                expected: Some(0),
            },
            "",
        ),
        (
            (3, 0, 0, 0, None, 3, Some(2)),
            R::RoomDiffers {
                room: Some(2),
                expected: None,
            },
            "a level without a capacity has a room of 2: room is under a capacity alone",
        ),
        (
            (3, 0, 0, 0, None, 3, Some(0)),
            R::RoomDiffers {
                room: Some(0),
                expected: None,
            },
            "",
        ),
    ];
    for (figures, expected, words) in cases {
        let refused = level(figures).expect_err("contradicts itself");
        assert_eq!(refused.reasons, [expected], "{figures:?}");
        if !words.is_empty() {
            assert_eq!(refused.to_string(), words);
        }
    }
}

/// Of a place's own figures, each lawful set makes one level: with what is
/// present above the minimum available, and the room its capacity leaves,
/// stated or left out.
#[test]
fn a_place_s_figures_make_one_level() {
    let few = || 0..=4_i64;
    let maybe = || std::iter::once(None).chain((0..=4).map(Some));
    for (amount, out) in few().flat_map(|amount| few().map(move |out| (amount, out))) {
        for (coming, minimum) in few().flat_map(|coming| few().map(move |least| (coming, least))) {
            for capacity in maybe() {
                let mut made: Vec<(i64, Option<i64>)> = few()
                    .flat_map(|available| maybe().map(move |room| (available, room)))
                    .filter_map(|(available, room)| {
                        level((amount, out, coming, minimum, capacity, available, room)).ok()
                    })
                    .map(|level| (level.available, level.room))
                    .collect();
                // The room its capacity leaves is made twice: left out and stated.
                assert!(capacity.is_none() || made.is_empty() || made.len() == 2);
                made.dedup();
                let lawful = capacity.map_or(coming == 0, |capacity| {
                    capacity >= minimum && capacity >= amount + out
                });
                let room = capacity.map(|capacity| (capacity - amount - out - coming).max(0));
                let expected = lawful.then_some(((amount - minimum).max(0), room));
                assert_eq!(
                    made,
                    expected.into_iter().collect::<Vec<_>>(),
                    "{amount} present, {out} out, {coming} coming, minimum {minimum}, {capacity:?}"
                );
            }
        }
    }
}
